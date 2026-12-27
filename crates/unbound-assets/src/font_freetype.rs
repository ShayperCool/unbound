//! A font face opened in the bundled FreeType library, shared by the two rasterizers built on it:
//! legacy dynamic fonts (`font_legacy`) and TextCore's font engine (`font_textcore`). Each face
//! owns its library, so faces can be used from different threads; callers serialize access to
//! one face (`FontFace` keeps it behind a mutex) and set the size and transform per request.
use freetype_sys as ft;
use std::sync::Arc;

unsafe extern "C" {
    pub(crate) fn FT_Bitmap_Embolden(
        library: ft::FT_Library,
        bitmap: *mut ft::FT_Bitmap,
        x_strength: ft::FT_Pos,
        y_strength: ft::FT_Pos,
    ) -> ft::FT_Error;
    fn FT_Bitmap_Init(bitmap: *mut ft::FT_Bitmap);
    fn FT_Bitmap_Convert(
        library: ft::FT_Library,
        source: *const ft::FT_Bitmap,
        target: *mut ft::FT_Bitmap,
        alignment: ft::FT_Int,
    ) -> ft::FT_Error;
    fn FT_Bitmap_Done(library: ft::FT_Library, bitmap: *mut ft::FT_Bitmap) -> ft::FT_Error;
}

/// Rows of converted bitmaps are aligned to 4 bytes, as FreeType's conversion is asked to.
const CONVERT_ALIGNMENT: ft::FT_Int = 4;

/// The last size and transform configured on a [`FreeTypeFace`], so repeated glyph loads at the
/// same size and shear skip redundant `FT_Set_Transform` and `FT_Set_Pixel_Sizes`/`FT_Set_Char_Size`
/// calls while switching between legacy and TextCore paths always resets both.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveSizeState {
    None,
    Legacy {
        size_26_6: ft::FT_F26Dot6,
        shear: ft::FT_Fixed,
    },
    TextCore {
        pixels: i32,
    },
}

pub(crate) struct FreeTypeFace {
    pub(crate) face: ft::FT_Face,
    pub(crate) library: ft::FT_Library,
    pub(crate) native_colr_hinting: bool,
    pub(crate) active_size: ActiveSizeState,
    pub(crate) sdf_scratch: crate::font_textcore::SdfScratch,
    _data: Arc<[u8]>,
}

// Each instance owns its library and face and is only accessed through FontFace's mutex.
unsafe impl Send for FreeTypeFace {}

impl Drop for FreeTypeFace {
    fn drop(&mut self) {
        unsafe {
            ft::FT_Done_Face(self.face);
            ft::FT_Done_FreeType(self.library);
        }
    }
}

impl FreeTypeFace {
    pub(crate) fn new(
        data: Arc<[u8]>,
        index: u32,
        native_colr_hinting: bool,
    ) -> anyhow::Result<Self> {
        let data_length = data.len().try_into()?;
        unsafe {
            let mut library = std::ptr::null_mut();
            anyhow::ensure!(
                ft::FT_Init_FreeType(&mut library) == 0,
                "initializing font rendering"
            );
            let mut face = std::ptr::null_mut();
            let result = ft::FT_New_Memory_Face(
                library,
                data.as_ptr(),
                data_length,
                // FT_Long: 32 bits on Windows.
                index.try_into()?,
                &mut face,
            );
            if result != 0 {
                ft::FT_Done_FreeType(library);
                anyhow::bail!("opening font for rendering: FreeType error {result}");
            }
            Ok(Self {
                face,
                library,
                native_colr_hinting,
                active_size: ActiveSizeState::None,
                sdf_scratch: crate::font_textcore::SdfScratch::default(),
                _data: data,
            })
        }
    }

    /// Whether the face has colour glyphs (FreeType's colour face flag: colour bitmaps or layers).
    pub(crate) fn has_color(&self) -> bool {
        unsafe { (*self.face).face_flags & ft::FT_FACE_FLAG_COLOR as ft::FT_Long != 0 }
    }

    /// The face's own style as a Unity `FontStyle`: 1 bold, 2 italic.
    pub(crate) fn style(&self) -> i32 {
        let flags = unsafe { (*self.face).style_flags };
        i32::from(flags & ft::FT_STYLE_FLAG_BOLD != 0)
            | (i32::from(flags & ft::FT_STYLE_FLAG_ITALIC != 0) << 1)
    }
}

/// A rendered bitmap as 8-bit coverage, top row first. An 8-bit gray bitmap is taken as it is;
/// other layouts (monochrome, 2/4-bit gray, colour) go through FreeType's conversion, and fewer
/// than 256 levels are then stretched to 0..255 as `level * (1 / (levels - 1)) * 255`, truncated
/// (a monochrome bitmap becomes 0 and 255).
/// Unmeasured: synthetic bold on an embedded 2/4-bit strike leaves an 8-bit bitmap with its few
/// levels, which is taken unstretched (no probe font has such strikes).
pub(crate) unsafe fn coverage(library: ft::FT_Library, bitmap: &ft::FT_Bitmap) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    unsafe { coverage_into(library, bitmap, &mut out)? };
    Some(out)
}

/// Writes an 8-bit coverage bitmap into `out` (reusing its allocation when possible).
pub(crate) unsafe fn coverage_into(
    library: ft::FT_Library,
    bitmap: &ft::FT_Bitmap,
    out: &mut Vec<u8>,
) -> Option<()> {
    if bitmap.pixel_mode as u32 == ft::FT_PIXEL_MODE_GRAY {
        return unsafe { copy_rows_into(bitmap, 1.0, out) };
    }
    unsafe {
        let mut converted = std::mem::zeroed::<ft::FT_Bitmap>();
        FT_Bitmap_Init(&mut converted);
        let result = if FT_Bitmap_Convert(library, bitmap, &mut converted, CONVERT_ALIGNMENT) == 0 {
            let levels = converted.num_grays as f32;
            let scale = if converted.num_grays == 256 || levels < 2.0 {
                1.0
            } else {
                (1.0 / (levels - 1.0)) * 255.0
            };
            copy_rows_into(&converted, scale, out)
        } else {
            None
        };
        FT_Bitmap_Done(library, &mut converted);
        result
    }
}

/// A colour (BGRA) bitmap as RGBA bytes, top row first, its colours premultiplied by alpha as
/// FreeType gives them (`None` for other layouts).
pub(crate) unsafe fn color_rgba(bitmap: &ft::FT_Bitmap) -> Option<Vec<u8>> {
    if bitmap.pixel_mode as u32 != ft::FT_PIXEL_MODE_BGRA {
        return None;
    }
    let width = usize::try_from(bitmap.width).ok()?;
    let height = usize::try_from(bitmap.rows).ok()?;
    let total = width.checked_mul(height)?.checked_mul(4)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(total).ok()?;
    if total == 0 {
        return Some(rgba);
    }
    if bitmap.buffer.is_null() {
        return None;
    }
    let stride = bitmap.pitch.unsigned_abs() as usize;
    let row_bytes = width * 4;
    if stride < row_bytes {
        return None;
    }
    rgba.resize(total, 0);
    for y in 0..height {
        let row = if bitmap.pitch >= 0 { y } else { height - 1 - y };
        let source =
            unsafe { std::slice::from_raw_parts(bitmap.buffer.add(row * stride), row_bytes) };
        let dst = &mut rgba[y * row_bytes..(y + 1) * row_bytes];
        for (bgra, out) in source.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            out[0] = bgra[2];
            out[1] = bgra[1];
            out[2] = bgra[0];
            out[3] = bgra[3];
        }
    }
    Some(rgba)
}

/// The rows of an 8-bit bitmap, each value multiplied by `scale` (1 keeps it), written into `out`.
unsafe fn copy_rows_into(bitmap: &ft::FT_Bitmap, scale: f32, out: &mut Vec<u8>) -> Option<()> {
    let width = usize::try_from(bitmap.width).ok()?;
    let height = usize::try_from(bitmap.rows).ok()?;
    let length = width.checked_mul(height)?;
    out.clear();
    if out.capacity() < length {
        out.try_reserve_exact(length).ok()?;
    }
    if length == 0 {
        return Some(());
    }
    if bitmap.buffer.is_null() {
        return None;
    }
    let stride = bitmap.pitch.unsigned_abs() as usize;
    if stride < width {
        return None;
    }
    if scale == 1.0 && bitmap.pitch >= 0 && stride == width {
        let source = unsafe { std::slice::from_raw_parts(bitmap.buffer, length) };
        out.extend_from_slice(source);
        return Some(());
    }
    for y in 0..height {
        let row = if bitmap.pitch >= 0 { y } else { height - 1 - y };
        let source = unsafe { std::slice::from_raw_parts(bitmap.buffer.add(row * stride), width) };
        if scale == 1.0 {
            out.extend_from_slice(source);
        } else {
            out.extend(source.iter().map(|&v| (v as f32 * scale) as i32 as u8));
        }
    }
    Some(())
}
