//! The faces behind the managed engine's `Font` objects, by handle: project font files, Unity's
//! built-in `LegacyRuntime.ttf` and OS fonts. The managed side lays text out and keeps the glyph
//! atlas; it asks here for face metrics (`font-open`) and rasterized glyphs (`font_glyph`,
//! TextCore's `font_render_glyph`).
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, RwLock},
};
use unbound_assets::{
    AssetCache,
    font::{
        BuiltinFontImporter, FontFace, FontSettings, GlyphBitmap, LEGACY_RUNTIME_PATH_ID,
        TextCoreTile,
    },
};
use unbound_yaml::Guid;

static FACES: RwLock<Vec<Arc<FontFace>>> = RwLock::new(Vec::new());
/// Handles of the faces loaded from files, by (file, face index): a file is read once.
static OPENED: Mutex<Vec<((PathBuf, u32), u64)>> = Mutex::new(Vec::new());

fn register(face: FontFace) -> u64 {
    let mut faces = FACES.write().unwrap();
    faces.push(Arc::new(face));
    faces.len() as u64
}

/// The face of a font file (a collection's `index`th), loaded once.
fn load(key: (PathBuf, u32), data: impl FnOnce() -> Result<Vec<u8>>) -> Result<u64> {
    let mut opened = OPENED.lock().unwrap();
    if let Some((_, handle)) = opened.iter().find(|(k, _)| *k == key) {
        return Ok(*handle);
    }
    let face = FontFace::from_bytes_with_native_colr_hinting(
        data()?,
        key.1,
        crate::state::state().font_colr_native_hinting,
    )?;
    let handle = register(face);
    opened.push((key, handle));
    Ok(handle)
}

fn load_file(path: &Path, index: u32) -> Result<u64> {
    load((path.to_path_buf(), index), || {
        std::fs::read(path).with_context(|| format!("reading {}", path.display()))
    })
}

fn face(handle: u64) -> Option<Arc<FontFace>> {
    let faces = FACES.read().unwrap();
    faces.get((handle as usize).checked_sub(1)?).cloned()
}

/// TextCore: glyph `glyph` of a face at `pixels` per em. With a render mode (a
/// `GlyphRenderMode`) it is rendered for an atlas, with `padding` around distance fields; with
/// render mode 0 only its metrics are loaded, with FreeType load `flags`.
pub fn textcore_glyph(
    handle: u64,
    glyph: u32,
    pixels: i32,
    flags: i32,
    render_mode: i32,
    padding: i32,
) -> Option<TextCoreTile> {
    let face = face(handle)?;
    if render_mode == 0 {
        let glyph = face.textcore_glyph(glyph, pixels, flags)?;
        return Some(TextCoreTile {
            glyph,
            padding: 0,
            pixels: Vec::new(),
        });
    }
    face.textcore_render(glyph, pixels, render_mode, padding)
}

/// TextCore: the strike a bitmap-only face uses for `pixels` per em, `{pointSize, ascender,
/// descender, lineHeight}` in pixels; null for a scalable face.
pub fn strike(handle: u64, pixels: i32) -> Result<Json> {
    let face = face(handle).context("no such face")?;
    Ok(match face.textcore_strike(pixels) {
        Some(s) => json!({
            "pointSize": s.ppem,
            "ascender": s.ascender,
            "descender": s.descender,
            "lineHeight": s.height,
        }),
        None => Json::Null,
    })
}

/// The glyph index of a code point in a face (0 when the face lacks it).
pub fn glyph_index(handle: u64, codepoint: u32) -> u32 {
    match (face(handle), char::from_u32(codepoint)) {
        (Some(face), Some(c)) => u32::from(face.glyph_index(c)),
        _ => 0,
    }
}

/// What TextCore's FaceInfo needs of a face, in font units.
pub fn describe(handle: u64) -> Result<Json> {
    let face = face(handle).context("no such face")?;
    let m = face.metrics();
    let d = face.details();
    Ok(json!({
        "unitsPerEm": m.units_per_em,
        "ascender": m.ascender,
        "descender": m.descender,
        "lineGap": m.line_gap,
        "family": m.family,
        "style": m.style,
        "underline": [d.underline.0, d.underline.1],
        "strikeout": [d.strikeout.0, d.strikeout.1],
        "superscript": [d.superscript.0, d.superscript.1],
        "subscript": [d.subscript.0, d.subscript.1],
        "glyphCount": face.glyph_count(),
        "faceCount": face.face_count(),
        "color": face.has_color(),
    }))
}

/// Kerning pairs from `firsts` to `seconds` (`None`: every glyph): `[[first, second, x advance in
/// font units], ...]`.
pub fn kerning(handle: u64, firsts: Option<&[u16]>, seconds: Option<&[u16]>) -> Result<Json> {
    let face = face(handle).context("no such face")?;
    let pairs = face.kerning(firsts, seconds);
    Ok(json!(
        pairs
            .iter()
            .map(|(a, b, v)| json!([a, b, v]))
            .collect::<Vec<_>>()
    ))
}

pub fn pair_adjustments(
    handle: u64,
    glyphs: Option<&[u32]>,
    lookup: Option<i32>,
    second: Option<u32>,
) -> Result<Json> {
    let face = face(handle).context("no such face")?;
    Ok(serde_json::to_value(
        face.pair_adjustments_to(glyphs, lookup, second),
    )?)
}

pub fn legacy_kerning(handle: u64, pixels: i32, unscaled: bool) -> Result<Json> {
    let face = face(handle).context("no such face")?;
    Ok(json!(if unscaled {
        face.legacy_kerning_units(pixels)
    } else {
        face.legacy_kerning(pixels)
    }))
}

/// A legacy dynamic-font glyph of a face at `size` pixels per em. `style` holds Unity's
/// `FontStyle` (1 bold, 2 italic) and, from bit 8, the requesting font's `FontRenderingMode`.
///
/// A styled request first looks for the installed face of the same family with that style (a
/// face that has the style itself is not synthesized again); without one, or when that face
/// lacks the character, the requested face is rendered with synthetic bold/italic.
pub fn glyph(handle: u64, codepoint: u32, size: f32, style: i32) -> Option<GlyphBitmap> {
    let c = char::from_u32(codepoint)?;
    let requested = face(handle)?;
    let font_style = style & 3;
    let (bold, italic, mode) = (style & 1 != 0, style & 2 != 0, (style >> 8) & 3);
    if font_style != 0
        && let Some(styled) = styled_face(handle, &requested, font_style)
        && let Some(glyph) =
            face(styled).and_then(|styled| styled.render_legacy(c, size, bold, italic, mode))
    {
        return Some(glyph);
    }
    requested.render_legacy(c, size, bold, italic, mode)
}

/// The face a styled request of `handle` renders from, when it is another face: an installed face
/// of the family with that style. Looked up once per face and style.
fn styled_face(handle: u64, requested: &FontFace, style: i32) -> Option<u64> {
    static STYLED: OnceLock<Mutex<HashMap<(u64, i32), Option<u64>>>> = OnceLock::new();
    let mut styled = STYLED.get_or_init(Default::default).lock().unwrap();
    *styled.entry((handle, style)).or_insert_with(|| {
        if requested.legacy_style() == style {
            return None;
        }
        let (path, index) = find_styled_os_font(&requested.metrics().family, style)?;
        load_file(&path, index)
            .map_err(|e| tracing::debug!("styled face {}: {e:#}", path.display()))
            .ok()
            .filter(|&found| found != handle)
    })
}

/// The installed face of `family` whose style name says `style` (1 bold, 2 italic): bold when a
/// word of it is "Bold", italic when one is "Italic" or "Oblique", as the faces' style flags
/// read for ordinary families. Among several (widths such as "Condensed Bold"), the shortest
/// style name.
fn find_styled_os_font(family: &str, style: i32) -> Option<(PathBuf, u32)> {
    pick_styled(os_fonts(), family, style).map(|font| (font.path.clone(), font.index))
}

fn pick_styled<'a>(fonts: &'a [OsFont], family: &str, style: i32) -> Option<&'a OsFont> {
    fonts
        .iter()
        .filter(|font| font.family.eq_ignore_ascii_case(family) && style_of(&font.style) == style)
        .min_by_key(|font| font.style.split_whitespace().count())
}

fn style_of(name: &str) -> i32 {
    let words = || name.split(|c: char| c.is_whitespace() || c == '-');
    let bold = words().any(|w| w.eq_ignore_ascii_case("bold"));
    let italic =
        words().any(|w| w.eq_ignore_ascii_case("italic") || w.eq_ignore_ascii_case("oblique"));
    i32::from(bold) | (i32::from(italic) << 1)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    /// A project font asset.
    pub guid: Option<String>,
    /// A font file.
    pub file: Option<String>,
    /// A built-in font: `LegacyRuntime`.
    pub builtin: Option<String>,
    /// OS font family names, in order of preference.
    #[serde(default)]
    pub names: Vec<String>,
    /// A font file's bytes, base64 (FontEngine.LoadFontFace(byte[])).
    pub data: Option<String>,
    /// A font of the Editor's resources (`unity editor resources`), by path id.
    pub editor_resource: Option<i64>,
    /// The face of a collection.
    #[serde(default)]
    pub face_index: u32,
}

/// Loads a face and describes it: `{handle, unitsPerEm, ascender, ..., settings}`.
pub fn open(request: &OpenRequest, unity_data: &Path) -> Result<Json> {
    let s = crate::state::state();
    let mut settings = None;
    // An OS font request that found none of its names gets the built-in font instead.
    let mut found = true;
    let (handle, source) = if let Some(guid) = &request.guid {
        let guid = Guid::parse(guid).context("bad guid")?;
        let db = s.db();
        let asset = db.by_guid(guid).context("no such asset")?;
        let meta = std::fs::read_to_string(format!("{}.meta", asset.file.display()))
            .ok()
            .and_then(|text| unbound_yaml::parse_meta_value(&text).ok())
            .unwrap_or(unbound_yaml::Value::Null);
        settings = Some(FontSettings::read(&meta));
        (
            load_file(&asset.file, request.face_index)?,
            asset.file.clone(),
        )
    } else if let Some(file) = &request.file {
        (
            load_file(Path::new(file), request.face_index)?,
            PathBuf::from(file),
        )
    } else if let Some(data) = &request.data {
        let bytes = decode_base64(data).context("font data is not base64")?;
        let key = PathBuf::from(format!("memory:{}", blake3::hash(&bytes).to_hex()));
        (load((key.clone(), request.face_index), || Ok(bytes))?, key)
    } else if let Some(path_id) = request.editor_resource {
        let key = PathBuf::from(format!("editor-resource:{path_id}"));
        let data = crate::editor_resources::font_data(unity_data, path_id)?;
        (load((key.clone(), request.face_index), || Ok(data))?, key)
    } else if let Some(name) = &request.builtin {
        if name != "LegacyRuntime" {
            bail!("unknown built-in font {name}");
        }
        builtin_face(unity_data)?
    } else if let Some((path, index)) = find_os_font(&request.names) {
        (load_file(&path, index)?, path)
    } else {
        found = false;
        builtin_face(unity_data)?
    };
    let m = face(handle).context("no such face")?.metrics().clone();
    tracing::debug!(
        "font {handle}: {} {} from {}",
        m.family,
        m.style,
        source.display()
    );
    let mut info = json!({
        "handle": handle,
        "unitsPerEm": m.units_per_em,
        "ascender": m.ascender,
        "descender": m.descender,
        "lineGap": m.line_gap,
        "yMax": m.y_max,
        "yMin": m.y_min,
        "family": m.family,
        "style": m.style,
        "path": source,
        "found": found,
    });
    if let Some(settings) = settings {
        info["settings"] = json!({
            "fontSize": settings.font_size,
            "textureCase": settings.texture_case,
            "characterSpacing": settings.character_spacing,
            "characterPadding": settings.character_padding,
            "fontNames": settings.font_names,
            "fallbackFonts": settings.fallback_fonts.iter().map(|g| g.to_string()).collect::<Vec<_>>(),
            "renderingMode": settings.rendering_mode,
            "ascentCalculationMode": settings.ascent_calculation_mode,
            "shouldRoundAdvanceValue": settings.should_round_advance_value,
        });
    }
    Ok(info)
}

pub fn has_char(handle: u64, codepoint: u32) -> bool {
    match (face(handle), char::from_u32(codepoint)) {
        (Some(face), Some(c)) => face.has_char(c),
        _ => false,
    }
}

/// `LegacyRuntime.ttf`: the Editor's own resources do not hold its data, an installed player's do.
/// The extracted font is cached globally, keyed by the content of the resource file.
fn builtin_face(unity_data: &Path) -> Result<(u64, PathBuf)> {
    static BUILTIN: OnceLock<Result<(Vec<u8>, PathBuf), String>> = OnceLock::new();
    let found = BUILTIN.get_or_init(|| {
        let cache = AssetCache::new(unbound_project::cache_root().join("builtin"));
        let importer = BuiltinFontImporter {
            path_id: LEGACY_RUNTIME_PATH_ID,
        };
        let mut errors = Vec::new();
        for file in default_resource_files(unity_data) {
            let meta = file.with_file_name("unity default resources.meta");
            match cache.get_or_import(&importer, &file, &meta) {
                Ok(font) => {
                    if let Err(e) = cache.save() {
                        tracing::debug!("saving the built-in cache index: {e:#}");
                    }
                    return Ok((font.data.clone(), file));
                }
                Err(e) => errors.push(format!("{}: {e:#}", file.display())),
            }
        }
        Err(errors.join("; "))
    });
    match found {
        Ok((data, file)) => {
            let key = (PathBuf::from("builtin:LegacyRuntime"), 0);
            Ok((load(key, || Ok(data.clone()))?, file.clone()))
        }
        Err(errors) => {
            // No player module installed: an OS font with the same metrics, if there is one.
            let names = ["Liberation Sans", "Arial", "Arimo", "DejaVu Sans"].map(String::from);
            if let Some((found, index)) = find_os_font(&names) {
                static WARNED: OnceLock<()> = OnceLock::new();
                WARNED.get_or_init(|| {
                    tracing::warn!(
                        "LegacyRuntime.ttf is in no installed player's resources ({errors}); using {}",
                        found.display()
                    )
                });
                return Ok((load_file(&found, index)?, found));
            }
            bail!(
                "LegacyRuntime.ttf is not available: no installed Unity player module holds it ({errors})"
            )
        }
    }
}

/// The `unity default resources` files of an install: players first (they hold font data).
fn default_resource_files(unity_data: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = unbound_project::install::playback_engines(unity_data)
        .into_iter()
        .flat_map(|dir| walkdir::WalkDir::new(dir).max_depth(8))
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && e.file_name() == "unity default resources")
        .map(|e| e.into_path())
        .collect();
    files.sort();
    files.push(unity_data.join("Resources/unity default resources"));
    files
}

/// An installed font: family, style, file and face index in the file.
pub struct OsFont {
    pub family: String,
    pub style: String,
    pub path: PathBuf,
    pub index: u32,
}

/// The OS's fonts, listed once: on macOS every face in its font directories, named as FreeType
/// names them, as the macOS Editor lists them (a fontconfig a package manager installed there
/// would add other directories and localized names); elsewhere fontconfig when available, else
/// the font directories.
pub fn os_fonts() -> &'static [OsFont] {
    static FONTS: OnceLock<Vec<OsFont>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut fonts = if cfg!(target_os = "macos") {
            scan_font_dirs()
        } else {
            fontconfig_list().unwrap_or_else(scan_font_dirs)
        };
        fonts.sort_by(|a, b| a.family.cmp(&b.family).then(a.path.cmp(&b.path)));
        fonts
    })
}

fn find_os_font(names: &[String]) -> Option<(PathBuf, u32)> {
    let fonts = os_fonts();
    let regular = |s: &str| {
        let s = s.to_ascii_lowercase();
        s == "regular" || s == "book" || s == "normal" || s == "roman"
    };
    for name in names {
        let candidates: Vec<&OsFont> = fonts
            .iter()
            .filter(|f| f.family.eq_ignore_ascii_case(name))
            .collect();
        if let Some(f) = candidates
            .iter()
            .find(|f| regular(&f.style))
            .or(candidates.first())
        {
            return Some((f.path.clone(), f.index));
        }
    }
    None
}

fn fontconfig_list() -> Option<Vec<OsFont>> {
    let output = std::process::Command::new("fc-list")
        .args(["--format", "%{family[0]}\t%{style[0]}\t%{index}\t%{file}\n"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let fonts: Vec<OsFont> = text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let family = parts.next()?.to_string();
            let style = parts.next()?.to_string();
            let index = parts.next()?.parse().unwrap_or(0);
            let path = PathBuf::from(parts.next()?);
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            matches!(ext.as_str(), "ttf" | "otf" | "ttc").then_some(OsFont {
                family,
                style,
                path,
                index,
            })
        })
        .collect();
    (!fonts.is_empty()).then_some(fonts)
}

/// Every face of the font files (collections included) under the platform's font directories.
/// Files are mapped, so only the tables naming each face are read.
fn scan_font_dirs() -> Vec<OsFont> {
    let home = unbound_project::install::home();
    let dirs = if cfg!(target_os = "macos") {
        vec![
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/Library/Fonts"),
            home.join("Library/Fonts"),
        ]
    } else if cfg!(windows) {
        let mut dirs = vec![
            std::env::var_os("WINDIR")
                .filter(|v| !v.is_empty())
                .map(|dir| PathBuf::from(dir).join("Fonts"))
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows\Fonts")),
        ];
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
        }
        dirs
    } else {
        vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
            home.join(".local/share/fonts"),
            home.join(".fonts"),
        ]
    };
    let mut fonts = Vec::new();
    for dir in dirs {
        for entry in walkdir::WalkDir::new(dir)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            if !matches!(ext.as_deref(), Some("ttf" | "otf" | "ttc" | "otc")) {
                continue;
            }
            let Ok(file) = std::fs::File::open(path) else {
                continue;
            };
            // SAFETY: the map is read while the file is open; OS font files are not rewritten in place.
            let Ok(data) = (unsafe { memmap2::Mmap::map(&file) }) else {
                continue;
            };
            for index in 0..unbound_assets::font::face_count(&data) {
                if let Some((family, style)) = unbound_assets::font::face_family_style(&data, index)
                {
                    fonts.push(OsFont {
                        family,
                        style,
                        path: path.to_path_buf(),
                        index,
                    });
                }
            }
        }
    }
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_names_map_to_font_styles() {
        assert_eq!(style_of("Regular"), 0);
        assert_eq!(style_of("Book"), 0);
        assert_eq!(style_of("SemiBold"), 0);
        assert_eq!(style_of("Bold"), 1);
        assert_eq!(style_of("Condensed Bold"), 1);
        assert_eq!(style_of("Italic"), 2);
        assert_eq!(style_of("Oblique"), 2);
        assert_eq!(style_of("Bold Oblique"), 3);
        assert_eq!(style_of("Bold-Italic"), 3);
    }

    #[test]
    fn a_styled_request_picks_the_plain_width_of_its_family() {
        let font = |family: &str, style: &str, path: &str| OsFont {
            family: family.into(),
            style: style.into(),
            path: path.into(),
            index: 0,
        };
        let fonts = [
            font("DejaVu Sans", "Condensed Bold", "condensed-bold"),
            font("DejaVu Sans", "Bold", "bold"),
            font("DejaVu Sans", "Book", "book"),
            font("DejaVu Sans", "Bold Oblique", "bold-oblique"),
            font("FreeSans", "Bold", "other-family"),
        ];
        let pick = |family, style| pick_styled(&fonts, family, style).map(|f| f.path.clone());
        assert_eq!(pick("dejavu sans", 1), Some("bold".into()));
        assert_eq!(pick("DejaVu Sans", 3), Some("bold-oblique".into()));
        assert_eq!(pick("DejaVu Sans", 2), None);
        assert_eq!(pick("Liberation Sans", 1), None);
    }

    #[test]
    fn handles_start_at_one() {
        assert!(face(0).is_none());
        assert!(glyph(0, 'A' as u32, 12.0, 0).is_none());
    }

    #[test]
    fn finds_the_builtin_font_in_an_install() {
        let Some(data) = unbound_project::install::installed_data("6000.0.71f1") else {
            return;
        };
        if unbound_project::install::playback_engines(&data).is_empty() {
            return;
        }
        let files = default_resource_files(&data);
        assert!(
            files
                .last()
                .unwrap()
                .ends_with("Resources/unity default resources")
        );
    }
}

pub(crate) fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// GSUB ligatures of the selected face, in lookup and subtable order.
pub fn ligatures(handle: u64, glyphs: Option<&[u32]>, lookup: Option<i32>) -> Result<Json> {
    let face = face(handle).context("no such face")?;
    Ok(serde_json::to_value(face.ligatures(glyphs, lookup))?)
}

/// A mark query's list and null-anchor conventions are selected by the managed API overload.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkRequest {
    handle: u64,
    glyphs: Option<Vec<u32>>,
    lookup: Option<i32>,
    mark_to_mark: bool,
    zero_terminated: bool,
    preserve_missing: bool,
}
pub fn marks(request: &MarkRequest) -> Result<Json> {
    let face = face(request.handle).context("no such face")?;
    Ok(serde_json::to_value(face.marks(
        request.glyphs.as_deref(),
        request.lookup,
        request.mark_to_mark,
        request.zero_terminated,
        request.preserve_missing,
    ))?)
}

#[derive(Deserialize)]
pub struct SingleAdjustmentRequest {
    handle: u64,
    glyphs: Vec<u32>,
    lookup: i32,
}
pub fn single_adjustments(request: &SingleAdjustmentRequest) -> Result<Json> {
    let face = face(request.handle).context("no such face")?;
    Ok(serde_json::to_value(
        face.single_adjustments(&request.glyphs, request.lookup),
    )?)
}
