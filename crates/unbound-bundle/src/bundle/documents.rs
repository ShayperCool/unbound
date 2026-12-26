//! Post-processing of decoded serialized-file documents from an AssetBundle: external reference
//! pseudo-GUID rewriting, texture/cubemap/mesh stream inlining, sprite YAML normalization, and
//! shader slimming.

use anyhow::{Context, Result};
use unbound_yaml::{Map, Value};

use crate::serialized::External;

use super::StreamSource;
use super::texture::{compressed_mip_chain_len, decode_texture_mips, pvrtc_mip_chain_len};

/// How AssetBundle textures are represented in decoded serialized-file documents.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TextureInlineMode {
    /// Legacy expanded mode: decode every compressed mip to RGBA32 and duplicate raw source bytes
    /// in `m_SourceTextureData`.
    Expanded,
    /// Keep plain block-compressed textures (BC/DXT/ETC/EAC/ASTC) as compact compressed blocks,
    /// while preserving `m_SourceTextureData` for formats that must be CPU-decoded (PVRTC/Crunch)
    /// so desktop Editor `GetRawTextureData()` retains parity.
    CompactKeepDecodedSource,
    /// Keep plain block-compressed textures compact and omit `m_SourceTextureData` on non-readable
    /// CPU-decoded formats (standalone and mobile builds where non-readable CPU copies are dropped).
    Compact,
}

pub(super) fn prepare_documents_with(
    source: &impl StreamSource,
    docs: &mut [unbound_yaml::Document],
) -> Result<()> {
    prepare_documents_with_mode(source, docs, TextureInlineMode::Expanded)
}

pub(super) fn prepare_documents_with_mode(
    source: &impl StreamSource,
    docs: &mut [unbound_yaml::Document],
    texture_mode: TextureInlineMode,
) -> Result<()> {
    for doc in docs {
        if doc.class_id == 28 {
            inline_texture_with_mode(source, &mut doc.body, texture_mode)
                .with_context(|| format!("texture {}", doc.file_id))?;
        }
        if doc.class_id == 89 {
            inline_cubemap(source, &mut doc.body)
                .with_context(|| format!("cubemap {}", doc.file_id))?;
        }
        if doc.class_id == 43 {
            inline_mesh(source, &mut doc.body);
        }
        if doc.class_id == 48 {
            slim_shader(&mut doc.body);
        }
        if doc.class_id == 213 {
            inline_sprite(&mut doc.body);
        }
    }
    Ok(())
}

/// The pseudo GUID a reference to another file uses: a bundle file's `bundle:<name>`, a built-in
/// file's GUID, else the external's own GUID.
pub(super) fn external_reference(external: &External) -> String {
    let lower = external.path.to_ascii_lowercase();
    if lower.ends_with("unity default resources") {
        return "0000000000000000e000000000000000".into();
    }
    if lower.ends_with("unity_builtin_extra") {
        return "0000000000000000f000000000000000".into();
    }
    if lower.starts_with("archive:/") {
        let name = external.path.rsplit('/').next().unwrap_or(&external.path);
        return format!("bundle:{name}");
    }
    external.guid_hex()
}

pub(super) fn scalar_i64(map: &Map, key: &str) -> Option<i64> {
    match map.get(key)? {
        Value::Scalar(s) => s.parse().ok(),
        _ => None,
    }
}

fn set(map: &mut Map, key: &str, value: Value) {
    match map.0.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => map.0.push((key.to_string(), value)),
    }
}

pub(super) fn hex(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = Vec::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize]);
        out.push(LUT[(b & 0xf) as usize]);
    }
    // SAFETY: `LUT` contains only ASCII bytes.
    unsafe { String::from_utf8_unchecked(out) }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn unhex(text: &str) -> Vec<u8> {
    let raw = text.as_bytes();
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.chunks_exact(2) {
        if let (Some(hi), Some(lo)) = (hex_nibble(pair[0]), hex_nibble(pair[1])) {
            out.push((hi << 4) | lo);
        }
    }
    out
}

/// A texture's pixels from its stream (a `.resS` file) into `image data`; every block-compressed mip
/// decoded to RGBA32 (`m_TextureFormat` 4; `m_SourceTextureFormat` keeps the bundle's).
#[cfg(test)]
pub(super) fn inline_texture(bundle: &impl StreamSource, body: &mut Value) -> Result<()> {
    inline_texture_with_mode(bundle, body, TextureInlineMode::Expanded)
}

/// Extracts raw texture/cubemap bytes from `m_StreamData` (clearing the stream descriptor) or
/// falls back to inline `image data`.
fn take_stream_or_image_data(bundle: &impl StreamSource, map: &mut Map) -> Result<Vec<u8>> {
    let streamed = match map.get("m_StreamData") {
        Some(Value::Map(stream)) => {
            let path = match stream.get("path") {
                Some(Value::Scalar(p)) => p.clone(),
                _ => String::new(),
            };
            let offset = scalar_i64(stream, "offset").unwrap_or(0) as usize;
            let size = scalar_i64(stream, "size").unwrap_or(0) as usize;
            (!path.is_empty() && size > 0).then(|| (path, offset, size))
        }
        _ => None,
    };
    let pixels = match &streamed {
        Some((path, offset, size)) => bundle
            .stream_bytes(path, *offset, *size)
            .with_context(|| format!("its stream {path} is not in the bundle"))?
            .into_owned(),
        None => match get_mut(map, "image data") {
            Some(Value::Scalar(h)) => {
                // Move and drop the inline hex string immediately before decoding so peak RAM
                // does not hold both the 2x hex payload and the decoded pixel buffer simultaneously.
                let taken = std::mem::take(h);
                unhex(&taken)
            }
            _ => Vec::new(),
        },
    };
    if let Some(Value::Map(stream)) = map
        .0
        .iter_mut()
        .find(|(k, _)| k == "m_StreamData")
        .map(|(_, v)| v)
    {
        set(stream, "path", Value::Scalar(String::new()));
        set(stream, "size", Value::Scalar("0".into()));
    }
    Ok(pixels)
}

pub(super) fn inline_texture_with_mode(
    bundle: &impl StreamSource,
    body: &mut Value,
    texture_mode: TextureInlineMode,
) -> Result<()> {
    let Value::Map(map) = body else { return Ok(()) };
    let mut pixels = take_stream_or_image_data(bundle, map)?;
    let format = scalar_i64(map, "m_TextureFormat").unwrap_or(4) as i32;
    let width = scalar_i64(map, "m_Width").unwrap_or(0).max(0) as usize;
    let height = scalar_i64(map, "m_Height").unwrap_or(0).max(0) as usize;
    let mips = scalar_i64(map, "m_MipCount").unwrap_or(1).max(1) as usize;
    let is_readable = scalar_i64(map, "m_IsReadable").unwrap_or(0) != 0;
    let keep_compressed_blocks = texture_mode != TextureInlineMode::Expanded;
    let kept_compressed = if keep_compressed_blocks && !is_readable {
        if let Some(total) = compressed_mip_chain_len(format, &pixels, width, height, mips)? {
            pixels.truncate(total);
            set(map, "m_TextureFormat", Value::Scalar(format.to_string()));
            set(map, "m_MipCount", Value::Scalar(mips.to_string()));
            true
        } else {
            false
        }
    } else {
        false
    };
    if !kept_compressed
        && let Some(decoded) = decode_texture_mips(format, &pixels, width, height, mips)?
    {
        // Preserve `m_SourceTextureFormat` and `m_SourceMipCount` so `Texture2D.format` /
        // `graphicsFormat` reflect the asset's original format; omit `m_SourceTextureData` only in
        // standalone/mobile compact mode for non-readable textures where CPU copies are dropped.
        set(
            map,
            "m_SourceTextureFormat",
            Value::Scalar(format.to_string()),
        );
        set(map, "m_SourceMipCount", Value::Scalar(mips.to_string()));
        if texture_mode != TextureInlineMode::Compact || is_readable {
            set(map, "m_SourceTextureData", Value::Scalar(hex(&pixels)));
        }
        pixels = decoded;
        set(map, "m_TextureFormat", Value::Scalar("4".into()));
        set(map, "m_MipCount", Value::Scalar(mips.to_string()));
    }
    set(map, "image data", Value::Scalar(hex(&pixels)));
    Ok(())
}

/// Inlines a streamed/compressed `Cubemap` (class 89) from an AssetBundle: 6 sequential face mip
/// chains decoded to RGBA32 (`m_TextureFormat` 4) so `Cubemap.ReadSerialized` can upload them.
pub(super) fn inline_cubemap(bundle: &impl StreamSource, body: &mut Value) -> Result<()> {
    let Value::Map(map) = body else {
        return Ok(());
    };
    let mut pixels = take_stream_or_image_data(bundle, map)?;
    let format = scalar_i64(map, "m_TextureFormat").unwrap_or(4) as i32;
    let width = scalar_i64(map, "m_Width").unwrap_or(0).max(0) as usize;
    let height = scalar_i64(map, "m_Height").unwrap_or(0).max(0) as usize;
    let mips = scalar_i64(map, "m_MipCount").unwrap_or(1).max(1) as usize;
    let face_count = scalar_i64(map, "m_ImageCount").unwrap_or(6).max(1) as usize;
    if !pixels.is_empty() && width > 0 && height > 0 && face_count == 6 {
        let per_face_size = match compressed_mip_chain_len(format, &pixels, width, height, mips)? {
            Some(len) => Some(len),
            None => pvrtc_mip_chain_len(format, width, height, mips)?,
        };
        if let Some(face_bytes) = per_face_size {
            let total_needed = face_bytes
                .checked_mul(6)
                .ok_or_else(|| anyhow::anyhow!("cubemap format {format}: size overflow"))?;
            anyhow::ensure!(
                pixels.len() >= total_needed,
                "cubemap format {format}: truncated face data ({} < {total_needed} bytes)",
                pixels.len()
            );
            let mut face_rgba_bytes = 0usize;
            for mip in 0..mips {
                let shift = u32::try_from(mip).unwrap_or(u32::MAX);
                let w = width.checked_shr(shift).unwrap_or(0).max(1);
                let h = height.checked_shr(shift).unwrap_or(0).max(1);
                face_rgba_bytes =
                    face_rgba_bytes.saturating_add(w.saturating_mul(h).saturating_mul(4));
            }
            let mut decoded_faces = Vec::with_capacity(face_rgba_bytes.saturating_mul(6));
            for face in 0..6 {
                let start = face * face_bytes;
                let slice = &pixels[start..start + face_bytes];
                let face_rgba = decode_texture_mips(format, slice, width, height, mips)
                    .with_context(|| format!("cubemap face {face} (format {format})"))?
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "cubemap face {face}: decoder returned no data for format {format}"
                        )
                    })?;
                decoded_faces.extend(face_rgba);
            }
            pixels = decoded_faces;
            set(map, "m_TextureFormat", Value::Scalar("4".into()));
            set(map, "m_MipCount", Value::Scalar(mips.to_string()));
        }
    }
    set(map, "image data", Value::Scalar(hex(&pixels)));
    Ok(())
}

/// A mesh's vertex bytes where the YAML form keeps them (`m_VertexData._typelessdata`, its size
/// in `m_DataSize`), from its stream (a `.resS` file) when it has one.
fn inline_mesh(bundle: &impl StreamSource, body: &mut Value) {
    let Value::Map(map) = body else { return };
    let streamed = match map.get("m_StreamData") {
        Some(Value::Map(stream)) => match stream.get("path") {
            Some(Value::Scalar(p)) if !p.is_empty() => {
                let offset = scalar_i64(stream, "offset").unwrap_or(0) as usize;
                let size = scalar_i64(stream, "size").unwrap_or(0) as usize;
                bundle.stream_bytes(p, offset, size).map(|b| hex(&b))
            }
            _ => None,
        },
        _ => None,
    };
    if streamed.is_some()
        && let Some(Value::Map(stream)) = get_mut(map, "m_StreamData")
    {
        set(stream, "path", Value::Scalar(String::new()));
        set(stream, "size", Value::Scalar("0".into()));
    }
    if let Some(Value::Map(vertex)) = map
        .0
        .iter_mut()
        .find(|(k, _)| k == "m_VertexData")
        .map(|(_, v)| v)
    {
        let bytes = match streamed {
            Some(b) => b,
            None => match get_mut(vertex, "m_DataSize") {
                Some(Value::Scalar(h)) => std::mem::take(h),
                _ => String::new(),
            },
        };
        set(
            vertex,
            "m_DataSize",
            Value::Scalar((bytes.len() / 2).to_string()),
        );
        set(vertex, "_typelessdata", Value::Scalar(bytes));
    }
}

/// Normalizes a binary-bundle `Sprite` (class 213) to the YAML layout `Sprite.ReadSerialized`
/// reads: moves `m_RD.m_VertexData.m_DataSize` hex bytes into `_typelessdata` with a byte count
/// in `m_DataSize` (just like `inline_mesh`), and populates YAML-only `serializedVersion` fields
/// omitted by binary TypeTree serialization.
pub(super) fn inline_sprite(body: &mut Value) {
    let Value::Map(map) = body else { return };
    if let Some(Value::Scalar(poly)) = get_mut(map, "m_IsPolygon") {
        if poly == "false" {
            *poly = "0".into();
        } else if poly == "true" {
            *poly = "1".into();
        }
    }
    if let Some(Value::Map(rect)) = get_mut(map, "m_Rect") {
        set_if_missing(rect, "serializedVersion", Value::Scalar("2".into()));
    }
    if let Some(Value::Seq(bones)) = get_mut(map, "m_Bones") {
        for bone in bones {
            if let Value::Map(bmap) = bone
                && let Some(Value::Map(color)) = get_mut(bmap, "color")
            {
                set_if_missing(color, "serializedVersion", Value::Scalar("2".into()));
            }
        }
    }
    if let Some(Value::Map(rd)) = get_mut(map, "m_RD") {
        let rd_ver = if rd.get("m_SourceSkin").is_some() {
            "2"
        } else {
            "3"
        };
        set_if_missing(rd, "serializedVersion", Value::Scalar(rd_ver.into()));
        if let Some(Value::Map(trect)) = get_mut(rd, "textureRect") {
            set_if_missing(trect, "serializedVersion", Value::Scalar("2".into()));
        }
        if let Some(Value::Seq(submeshes)) = get_mut(rd, "m_SubMeshes") {
            for sub in submeshes {
                if let Value::Map(smap) = sub {
                    set_if_missing(smap, "serializedVersion", Value::Scalar("2".into()));
                }
            }
        }
        if let Some(Value::Map(vertex)) = get_mut(rd, "m_VertexData") {
            set_if_missing(vertex, "serializedVersion", Value::Scalar("3".into()));
            if vertex.get("_typelessdata").is_none() {
                let bytes = match get_mut(vertex, "m_DataSize") {
                    Some(Value::Scalar(h)) => std::mem::take(h),
                    _ => String::new(),
                };
                set(
                    vertex,
                    "m_DataSize",
                    Value::Scalar((bytes.len() / 2).to_string()),
                );
                set(vertex, "_typelessdata", Value::Scalar(bytes));
            }
        }
    }
}

fn get_mut<'a>(map: &'a mut Map, key: &str) -> Option<&'a mut Value> {
    map.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn set_if_missing(map: &mut Map, key: &str, value: Value) {
    if map.get(key).is_none() {
        map.0.push((key.to_string(), value));
    }
}

/// A built shader's name only (`m_ParsedForm.m_Name`, falling back to top-level `m_Name`):
/// Unbound compiles shaders from their sources by name and leaves the built programs alone.
pub(super) fn slim_shader(body: &mut Value) {
    let name = match body {
        Value::Map(map) => map
            .get("m_ParsedForm")
            .and_then(|v| match v {
                Value::Map(parsed) => parsed.get("m_Name"),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Scalar(n) if !n.is_empty() => Some(n.clone()),
                _ => None,
            })
            .or_else(|| match map.get("m_Name") {
                Some(Value::Scalar(n)) if !n.is_empty() => Some(n.clone()),
                _ => None,
            })
            .unwrap_or_default(),
        _ => String::new(),
    };
    let mut slim = Map::default();
    slim.0.push(("m_Name".into(), Value::Scalar(name)));
    *body = Value::Map(slim);
}
