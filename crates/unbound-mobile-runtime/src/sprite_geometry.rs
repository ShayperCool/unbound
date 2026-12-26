//! Shared `sprite-geometry` RPC handler for mobile standalone runtimes (`unbound-android` and
//! `unbound-ios`).
//!
//! Traces Tight sprite meshes and fallback physics shapes via `unbound_assets::sprite_mesh`
//! (backed by `libtess2`), supporting both packed asset GUIDs (resolved by the platform host) and
//! inline bottom-up RGBA8 texel windows (`Sprite.Create`).

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use unbound_assets::sprite_mesh::{SpriteSource, Texture, sprite_geometry};

/// Decoded bottom-up RGBA8 texels of a packed texture asset resolved by GUID.
#[derive(Debug, Clone)]
pub struct DecodedSpriteTexels {
    pub width: u32,
    pub height: u32,
    /// Bottom-up RGBA8 bytes (`width * height * 4`), or `None` for HDR textures with no 8-bit alpha.
    pub rgba: Option<Arc<[u8]>>,
}

/// Decodes mip 0 of a packed `.utex` container into bottom-up RGBA8 texels (or `rgba: None` for
/// HDR formats without an 8-bit alpha channel).
pub fn decode_utex_sprite_texels(bytes: &[u8]) -> Result<DecodedSpriteTexels> {
    let utex = unbound_bundle::utex::decode(bytes)?;
    let sub = utex
        .subresource(0, 0)
        .context("sprite-geometry: missing mip 0")?;
    if utex.format.is_hdr() {
        return Ok(DecodedSpriteTexels {
            width: sub.width,
            height: sub.height,
            rgba: None,
        });
    }
    let data =
        unbound_bundle::utex::decode_to_rgba8(utex.format, sub.width, sub.height, &sub.data)?;
    Ok(DecodedSpriteTexels {
        width: sub.width,
        height: sub.height,
        rgba: Some(Arc::<[u8]>::from(data)),
    })
}

/// Decodes raw PNG or JPEG bytes into Unity bottom-up RGBA8 sprite texels.
pub fn decode_png_or_jpeg_sprite_texels(bytes: &[u8]) -> Result<DecodedSpriteTexels> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().context("decoding PNG header")?;
        let buf_len = reader
            .output_buffer_size()
            .context("PNG output buffer size overflow")?;
        let mut buf = vec![0u8; buf_len];
        let info = reader.next_frame(&mut buf).context("decoding PNG pixels")?;
        let pixels = &buf[..info.buffer_size()];
        let w = info.width;
        let h = info.height;
        let pixel_bytes = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        let mut rgba = match info.color_type {
            png::ColorType::Rgba => pixels.to_vec(),
            png::ColorType::Rgb => {
                let mut out = Vec::with_capacity(pixel_bytes);
                for px in pixels.chunks_exact(3) {
                    out.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
                out
            }
            png::ColorType::GrayscaleAlpha => {
                let mut out = Vec::with_capacity(pixel_bytes);
                for px in pixels.chunks_exact(2) {
                    out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
                out
            }
            png::ColorType::Grayscale => {
                let mut out = Vec::with_capacity(pixel_bytes);
                for &g in pixels {
                    out.extend_from_slice(&[g, g, g, 255]);
                }
                out
            }
            other => bail!("unsupported PNG color type {other:?}"),
        };
        crate::assets::flip_rows_rgba8(&mut rgba, w as usize, h as usize);
        return Ok(DecodedSpriteTexels {
            width: w,
            height: h,
            rgba: Some(Arc::<[u8]>::from(rgba)),
        });
    }
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
        .context("decoding JPEG image")?;
    let rgba_img = img.to_rgba8();
    let (w, h) = rgba_img.dimensions();
    let mut raw = rgba_img.into_raw();
    crate::assets::flip_rows_rgba8(&mut raw, w as usize, h as usize);
    Ok(DecodedSpriteTexels {
        width: w,
        height: h,
        rgba: Some(Arc::<[u8]>::from(raw)),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpriteGeometryRequest {
    guid: Option<String>,
    rgba: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    window: Option<[u32; 4]>,
    rect: [f32; 4],
    pivot: [f32; 2],
    pixels_per_unit: f32,
    extrude: u32,
    tight: bool,
    physics: bool,
}

/// Dispatches a `sprite-geometry` JSON RPC call.
///
/// When the request specifies `guid`, `resolve_guid` receives the lowercased GUID and returns the
/// texture's bottom-up RGBA8 texels (or `rgba: None` for HDR textures). When the request provides
/// inline base64 `rgba`, `width`, `height`, and optional `window`, those texels are traced directly.
pub fn handle_sprite_geometry<F>(request: &str, resolve_guid: F) -> Result<String>
where
    F: FnOnce(&str) -> Result<DecodedSpriteTexels>,
{
    let r: SpriteGeometryRequest = serde_json::from_str(request)?;

    let (width, height, window, owned_rgba, borrowed_rgba): (
        u32,
        u32,
        [u32; 4],
        Option<Vec<u8>>,
        Option<Arc<[u8]>>,
    ) = if let Some(guid) = r.guid {
        let resolved = resolve_guid(&guid.to_ascii_lowercase())?;
        let w = resolved.width;
        let h = resolved.height;
        (w, h, [0, 0, w, h], None, resolved.rgba)
    } else {
        let (Some(rgba_b64), Some(width), Some(height)) = (r.rgba.as_deref(), r.width, r.height)
        else {
            bail!("no texels: a texture GUID or RGBA texels with their size are needed");
        };
        let window = r.window.unwrap_or([0, 0, width, height]);
        let [x, y, w, h] = window;
        anyhow::ensure!(
            x.checked_add(w).is_some_and(|right| right <= width)
                && y.checked_add(h).is_some_and(|top| top <= height),
            "the texel window {window:?} is outside the {width}x{height} texture"
        );
        let expected_len = (w as usize)
            .checked_mul(h as usize)
            .and_then(|px| px.checked_mul(4))
            .context("the texel window dimensions overflow")?;
        let rgba = crate::bundles::decode_base64(rgba_b64).context("texels are not base64")?;
        anyhow::ensure!(
            rgba.len() == expected_len,
            "the texels do not fill a {w}x{h} window"
        );
        (width, height, window, Some(rgba), None)
    };

    let width_i32 = i32::try_from(width).context("texture width exceeds i32::MAX")?;
    let height_i32 = i32::try_from(height).context("texture height exceeds i32::MAX")?;
    let window_i32 = [
        i32::try_from(window[0]).context("texel window x exceeds i32::MAX")?,
        i32::try_from(window[1]).context("texel window y exceeds i32::MAX")?,
        i32::try_from(window[2]).context("texel window width exceeds i32::MAX")?,
        i32::try_from(window[3]).context("texel window height exceeds i32::MAX")?,
    ];
    let rgba_slice: Option<&[u8]> = owned_rgba.as_deref().or(borrowed_rgba.as_deref());
    let texture = Texture {
        window: window_i32,
        ..Texture::whole(width_i32, height_i32, rgba_slice)
    };
    let geometry = sprite_geometry(
        &texture,
        &SpriteSource {
            rect: r.rect,
            pivot: r.pivot,
            pixels_per_unit: r.pixels_per_unit,
            extrude: r.extrude,
            tight: r.tight,
            detail: -1.0,
            outline: &[],
            physics_shape: &[],
            generate_physics_shape: r.physics,
        },
        false,
    );
    Ok(json!({
        "mesh": geometry.mesh,
        "textureRect": geometry.texture_rect,
        "physics": geometry.physics,
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn encode_base64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
            let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(if chunk.len() > 1 {
                TABLE[((n >> 6) & 0x3F) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[(n & 0x3F) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    fn make_diamond_rgba(size: u32) -> Vec<u8> {
        let mut rgba = vec![0u8; (size * size * 4) as usize];
        let center = (size as i32) / 2;
        let radius = (size as i32) / 3;
        for y in 0..size as i32 {
            for x in 0..size as i32 {
                if (x - center).abs() + (y - center).abs() <= radius {
                    let i = ((y as u32 * size + x as u32) * 4) as usize;
                    rgba[i] = 255;
                    rgba[i + 1] = 255;
                    rgba[i + 2] = 255;
                    rgba[i + 3] = 255;
                }
            }
        }
        rgba
    }

    #[test]
    fn sprite_geometry_traces_guid_and_inline_rgba_requests() {
        let rgba = make_diamond_rgba(32);

        // 1. GUID-backed trace returns tight mesh vertices, triangles, cropped textureRect, and physics outline.
        let guid_req = json!({
            "guid": "ABCDEF0123456789ABCDEF0123456789",
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": true,
        })
        .to_string();
        let guid_resp: Value = serde_json::from_str(
            &handle_sprite_geometry(&guid_req, |guid| {
                assert_eq!(guid, "abcdef0123456789abcdef0123456789");
                Ok(DecodedSpriteTexels {
                    width: 32,
                    height: 32,
                    rgba: Some(Arc::<[u8]>::from(rgba.clone())),
                })
            })
            .unwrap(),
        )
        .unwrap();
        let verts = guid_resp["mesh"]["vertices"].as_array().unwrap();
        let tris = guid_resp["mesh"]["triangles"].as_array().unwrap();
        let physics = guid_resp["physics"].as_array().unwrap();
        assert!(
            verts.len() >= 4,
            "expected tight mesh vertices: {guid_resp}"
        );
        assert!(
            tris.len() >= 6 && tris.len() % 3 == 0,
            "expected valid triangle indices: {guid_resp}"
        );
        assert!(
            !physics.is_empty(),
            "expected physics outline paths: {guid_resp}"
        );
        // Tight rect should crop transparent margin around the diamond.
        let tex_rect = guid_resp["textureRect"].as_array().unwrap();
        assert!(
            tex_rect[2].as_f64().unwrap() < 32.0 && tex_rect[3].as_f64().unwrap() < 32.0,
            "expected cropped textureRect around diamond: {tex_rect:?}"
        );

        // 2. Inline base64 RGBA + window request (Sprite.Create path) produces matching geometry.
        let inline_req = json!({
            "rgba": encode_base64(&rgba),
            "width": 32,
            "height": 32,
            "window": [0, 0, 32, 32],
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": true,
        })
        .to_string();
        let inline_resp: Value = serde_json::from_str(
            &handle_sprite_geometry(&inline_req, |_| unreachable!("inline request uses rgba"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(inline_resp, guid_resp);

        // 3. Invalid window / missing source fail loudly.
        let bad_window = json!({
            "rgba": encode_base64(&rgba),
            "width": 32,
            "height": 32,
            "window": [16, 16, 32, 32],
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": false,
        })
        .to_string();
        assert!(handle_sprite_geometry(&bad_window, |_| unreachable!()).is_err());
    }
}
