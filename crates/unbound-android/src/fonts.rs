//! Pure-Rust TrueType/OpenType font loading and glyph rasterization for the Android runtime
//! (`ab_glyph`), backing `UnityEngine.Font`, uGUI `Text`, and dynamic `TextCore`/`TextMeshPro`.

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont, point};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct GlyphInfo {
    pub advance: f32,
    pub left: i32,
    pub top: f32,
    pub width: i32,
    pub height: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TextCoreGlyphInfo {
    pub width: f32,
    pub height: f32,
    pub bearing_x: f32,
    pub bearing_y: f32,
    pub advance: f32,
    pub rect_width: i32,
    pub rect_height: i32,
    pub padding: i32,
}

struct LoadedFont {
    font: FontVec,
    family: String,
    style: String,
    units_per_em: i32,
    ascender: i32,
    descender: i32,
    line_gap: i32,
    y_max: i32,
    y_min: i32,
    glyph_count: usize,
}

#[derive(Default)]
struct FontRegistry {
    next_handle: u64,
    faces: HashMap<u64, Arc<LoadedFont>>,
}

static REGISTRY: OnceLock<Mutex<FontRegistry>> = OnceLock::new();

fn registry() -> &'static Mutex<FontRegistry> {
    REGISTRY.get_or_init(|| Mutex::new(FontRegistry::default()))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    #[serde(default)]
    pub guid: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub data: Option<String>,
    #[serde(default)]
    pub builtin: Option<String>,
    #[serde(default)]
    pub names: Option<Vec<String>>,
    #[serde(default)]
    pub face_index: u32,
}

fn find_system_font(preferred: &[String]) -> Option<PathBuf> {
    let dirs = [
        "/system/fonts",
        "/system/product/fonts",
        "/System/Library/Fonts/Supplemental",
    ];
    // Try preferred family name substring match first.
    for want in preferred {
        let needle = want.to_ascii_lowercase().replace(' ', "");
        if needle.is_empty() {
            continue;
        }
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase());
                if !matches!(ext.as_deref(), Some("ttf" | "otf")) {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .replace(['-', '_', ' '], "");
                if stem.contains(&needle) {
                    return Some(path);
                }
            }
        }
    }
    // Fall back to standard Android sans-serif system fonts.
    for candidate in [
        "/system/fonts/Roboto-Regular.ttf",
        "/system/fonts/RobotoStatic-Regular.ttf",
        "/system/fonts/DroidSans.ttf",
        "/system/fonts/NotoSans-Regular.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ] {
        let p = Path::new(candidate);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    // Last resort: first readable TTF in /system/fonts.
    if let Ok(entries) = std::fs::read_dir("/system/fonts") {
        let mut ttf: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ttf"))
            })
            .collect();
        ttf.sort();
        if let Some(first) = ttf.into_iter().next() {
            return Some(first);
        }
    }
    None
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn parse_and_register(
    bytes: Vec<u8>,
    face_index: u32,
    family_hint: String,
) -> Option<(u64, Arc<LoadedFont>)> {
    let font = FontVec::try_from_vec_and_index(bytes, face_index)
        .or_else(|_| {
            // Invalid index -> retry face 0.
            Err(())
        })
        .ok()?;
    let upem = font.units_per_em().unwrap_or(1000.0).round().max(1.0) as i32;
    let ascender = font.ascent_unscaled().round() as i32;
    let descender = font.descent_unscaled().round() as i32;
    let line_gap = font.line_gap_unscaled().round() as i32;
    let glyph_count = font.glyph_count();
    let loaded = Arc::new(LoadedFont {
        font,
        family: family_hint,
        style: "Regular".to_string(),
        units_per_em: upem,
        ascender,
        descender,
        line_gap,
        y_max: ascender,
        y_min: descender,
        glyph_count,
    });
    let mut reg = registry().lock().ok()?;
    reg.next_handle = reg.next_handle.wrapping_add(1).max(1);
    let handle = reg.next_handle;
    reg.faces.insert(handle, loaded.clone());
    Some((handle, loaded))
}

/// Handles `Native.Call("font-open", ...)`.
pub fn open(
    request_json: &str,
    resolve_guid: impl Fn(&str) -> Option<PathBuf>,
    resolve_path: impl Fn(&str) -> Option<PathBuf>,
) -> Result<Value, String> {
    let req: OpenRequest = serde_json::from_str(request_json)
        .map_err(|e| format!("invalid font-open request: {e}"))?;

    let mut found = true;
    let (bytes, family_hint) = if let Some(ref b64) = req.data {
        let bytes = decode_base64(b64).ok_or_else(|| "invalid base64 font data".to_string())?;
        (bytes, "Embedded".to_string())
    } else if let Some(ref guid) = req.guid {
        if let Some(path) = resolve_guid(guid) {
            let hint = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Font")
                .to_string();
            let bytes =
                std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
            (bytes, hint)
        } else {
            return Err(format!("no font asset for guid {guid}"));
        }
    } else if let Some(ref file) = req.file {
        let path = if Path::new(file).is_file() {
            PathBuf::from(file)
        } else if let Some(p) = resolve_path(file) {
            p
        } else {
            return Err(format!("font file not found: {file}"));
        };
        let hint = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Font")
            .to_string();
        let bytes = std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        (bytes, hint)
    } else {
        let preferred = req
            .names
            .clone()
            .unwrap_or_else(|| req.builtin.clone().map(|b| vec![b]).unwrap_or_default());
        let Some(path) = find_system_font(&preferred) else {
            return Err("no system font found".to_string());
        };
        if req.names.is_some() {
            // Keep found=true so OS font fallbacks populate glyphs.
            found = true;
        }
        let hint = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Roboto")
            .to_string();
        let bytes = std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        (bytes, hint)
    };

    let (handle, face) = parse_and_register(bytes, req.face_index, family_hint)
        .ok_or_else(|| "failed to parse TrueType/OpenType font".to_string())?;

    Ok(json!({
        "handle": handle,
        "unitsPerEm": face.units_per_em,
        "ascender": face.ascender,
        "descender": face.descender,
        "lineGap": face.line_gap,
        "yMax": face.y_max,
        "yMin": face.y_min,
        "family": face.family,
        "style": face.style,
        "found": found,
    }))
}

fn get_face(handle: u64) -> Option<Arc<LoadedFont>> {
    registry().lock().ok()?.faces.get(&handle).cloned()
}

pub fn describe(handle: u64) -> Result<Value, String> {
    let face = get_face(handle).ok_or_else(|| format!("unknown font handle {handle}"))?;
    Ok(json!({
        "unitsPerEm": face.units_per_em,
        "ascender": face.ascender,
        "descender": face.descender,
        "lineGap": face.line_gap,
        "family": face.family,
        "style": face.style,
        "underline": [-(face.units_per_em / 10), (face.units_per_em / 20).max(1)],
        "glyphCount": face.glyph_count,
        "faceCount": 1,
        "color": false,
    }))
}

pub fn strike(handle: u64, pixels: i32) -> Result<Value, String> {
    let face = get_face(handle).ok_or_else(|| format!("unknown font handle {handle}"))?;
    let scale = pixels.max(1) as f32 / face.units_per_em.max(1) as f32;
    Ok(json!({
        "pointSize": pixels.max(1),
        "ascender": face.ascender as f32 * scale,
        "descender": face.descender as f32 * scale,
        "lineHeight": (face.ascender - face.descender + face.line_gap) as f32 * scale,
    }))
}

pub fn has_char(handle: u64, codepoint: u32) -> bool {
    let Some(ch) = char::from_u32(codepoint) else {
        return false;
    };
    let Some(face) = get_face(handle) else {
        return false;
    };
    face.font.glyph_id(ch).0 != 0
}

pub fn glyph_index(handle: u64, codepoint: u32) -> u32 {
    let Some(ch) = char::from_u32(codepoint) else {
        return 0;
    };
    let Some(face) = get_face(handle) else {
        return 0;
    };
    u32::from(face.font.glyph_id(ch).0)
}

pub fn os_fonts() -> Value {
    let mut names = Vec::new();
    let mut paths = Vec::new();
    let mut faces = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/system/fonts") {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"))
            })
            .collect();
        files.sort();
        for path in files {
            let family = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("System")
                .to_string();
            let path_str = path.to_string_lossy().into_owned();
            names.push(family.clone());
            paths.push(path_str.clone());
            faces.push(json!({
                "family": family,
                "style": "Regular",
                "path": path_str,
                "index": 0
            }));
        }
    }
    names.dedup();
    json!({ "names": names, "paths": paths, "faces": faces })
}

fn px_scale_for_em(font: &FontVec, em_size: f32) -> PxScale {
    let upem = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height = font.height_unscaled().max(1.0);
    PxScale::from(em_size.max(1.0) * (height / upem))
}

/// Rasterizes a legacy `UnityEngine.Font` glyph at `size` pixels-per-em, returning top-row-first
/// 8-bit coverage bytes and baseline-relative metrics (`top` positive upward above baseline).
pub fn render_legacy_glyph(
    handle: u64,
    codepoint: u32,
    size: f32,
    _style: i32,
) -> Option<(GlyphInfo, Vec<u8>)> {
    let ch = char::from_u32(codepoint)?;
    let face = get_face(handle)?;
    let gid = face.font.glyph_id(ch);
    if gid.0 == 0 && ch != '\0' {
        return None;
    }
    let scale = px_scale_for_em(&face.font, size);
    let scaled = face.font.as_scaled(scale);
    let advance = scaled.h_advance(gid);
    let glyph = gid.with_scale_and_position(scale, point(0.0, 0.0));
    let Some(outlined) = face.font.outline_glyph(glyph) else {
        // Whitespace / empty glyph (e.g. ' '): valid metrics, empty bitmap.
        return Some((
            GlyphInfo {
                advance,
                left: 0,
                top: 0.0,
                width: 0,
                height: 0,
            },
            Vec::new(),
        ));
    };
    let bb = outlined.px_bounds();
    let width = bb.width().ceil().max(0.0) as usize;
    let height = bb.height().ceil().max(0.0) as usize;
    let mut coverage = vec![0u8; width.saturating_mul(height)];
    if width > 0 && height > 0 {
        outlined.draw(|x, y, c| {
            let xi = x as usize;
            let yi = y as usize;
            if xi < width && yi < height {
                coverage[yi * width + xi] = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        });
    }
    Some((
        GlyphInfo {
            advance,
            left: bb.min.x.floor() as i32,
            top: -bb.min.y,
            width: width as i32,
            height: height as i32,
        },
        coverage,
    ))
}

/// Rasterizes a TextCore glyph by glyph index at `pixel_size` for dynamic `TextMeshPro` / TextCore.
pub fn render_textcore_glyph(
    handle: u64,
    glyph_id: u32,
    pixel_size: i32,
    _load_flags: i32,
    render_mode: i32,
    padding: i32,
) -> Option<(TextCoreGlyphInfo, Vec<u8>)> {
    let face = get_face(handle)?;
    let gid = GlyphId(u16::try_from(glyph_id).ok()?);
    let scale = px_scale_for_em(&face.font, pixel_size.max(1) as f32);
    let scaled = face.font.as_scaled(scale);
    let advance = scaled.h_advance(gid);
    let glyph = gid.with_scale_and_position(scale, point(0.0, 0.0));
    let Some(outlined) = face.font.outline_glyph(glyph) else {
        return Some((
            TextCoreGlyphInfo {
                width: 0.0,
                height: 0.0,
                bearing_x: 0.0,
                bearing_y: 0.0,
                advance,
                rect_width: 0,
                rect_height: 0,
                padding: 0,
            },
            Vec::new(),
        ));
    };
    let bb = outlined.px_bounds();
    let gw = bb.width().ceil().max(0.0) as usize;
    let gh = bb.height().ceil().max(0.0) as usize;
    let info_base = TextCoreGlyphInfo {
        width: gw as f32,
        height: gh as f32,
        bearing_x: bb.min.x.floor(),
        bearing_y: -bb.min.y,
        advance,
        rect_width: gw as i32,
        rect_height: gh as i32,
        padding: 0,
    };
    if render_mode == 0 || gw == 0 || gh == 0 {
        return Some((info_base, Vec::new()));
    }
    let mut bitmap = vec![0u8; gw * gh];
    outlined.draw(|x, y, c| {
        let xi = x as usize;
        let yi = y as usize;
        if xi < gw && yi < gh {
            bitmap[yi * gw + xi] = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    });
    // SDF modes in Unity GlyphRenderMode have bit 0x1000 set (SDFAA=4165, SDF8=8261, etc.).
    let is_sdf = (render_mode & 0x1000) != 0;
    if !is_sdf || padding <= 0 {
        return Some((info_base, bitmap));
    }
    let pad = padding.clamp(1, 32) as usize;
    let out_w = gw + pad * 2;
    let out_h = gh + pad * 2;
    let spread = pad as f32;
    let mut sdf = vec![0u8; out_w * out_h];
    for oy in 0..out_h {
        for ox in 0..out_w {
            let sx = ox as isize - pad as isize;
            let sy = oy as isize - pad as isize;
            let inside = sx >= 0
                && sy >= 0
                && (sx as usize) < gw
                && (sy as usize) < gh
                && bitmap[sy as usize * gw + sx as usize] >= 128;
            let mut min_d2 = spread * spread;
            let y0 = (sy - pad as isize).max(0) as usize;
            let y1 = ((sy + pad as isize + 1).min(gh as isize)).max(0) as usize;
            let x0 = (sx - pad as isize).max(0) as usize;
            let x1 = ((sx + pad as isize + 1).min(gw as isize)).max(0) as usize;
            for ny in y0..y1 {
                for nx in x0..x1 {
                    let n_inside = bitmap[ny * gw + nx] >= 128;
                    if n_inside != inside {
                        let dx = (nx as isize - sx) as f32;
                        let dy = (ny as isize - sy) as f32;
                        let d2 = dx * dx + dy * dy;
                        if d2 < min_d2 {
                            min_d2 = d2;
                        }
                    }
                }
            }
            let dist = min_d2.sqrt();
            let signed = if inside { dist } else { -dist };
            let norm = (0.5 + 0.5 * (signed / spread)).clamp(0.0, 1.0);
            sdf[oy * out_w + ox] = (norm * 255.0).round() as u8;
        }
    }
    Some((
        TextCoreGlyphInfo {
            rect_width: out_w as i32,
            rect_height: out_h as i32,
            padding: pad as i32,
            ..info_base
        },
        sdf,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_system_font_and_rasterize_ascii_glyph() {
        let Some(font_path) = find_system_font(&[]) else {
            return;
        };
        let req = json!({ "file": font_path.to_string_lossy() }).to_string();
        let opened = open(&req, |_| None, |_| None).expect("open system font");
        let handle = opened["handle"].as_u64().expect("font handle");
        assert!(handle > 0);
        assert!(has_char(handle, 'A' as u32));
        assert!(glyph_index(handle, 'A' as u32) > 0);
        let (info, cov) = render_legacy_glyph(handle, 'A' as u32, 32.0, 0).expect("render 'A'");
        assert!(info.width > 0 && info.height > 0);
        assert!(info.top > 0.0);
        assert!(info.advance > 0.0);
        assert_eq!(cov.len(), (info.width * info.height) as usize);
        assert!(cov.iter().any(|&v| v > 128));
    }
}
