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
    source: &(impl StreamSource + Sync),
    docs: &mut [unbound_yaml::Document],
) -> Result<()> {
    prepare_documents_with_mode(source, docs, TextureInlineMode::Expanded)
}

fn prepare_document(
    source: &impl StreamSource,
    doc: &mut unbound_yaml::Document,
    texture_mode: TextureInlineMode,
) -> Result<()> {
    match doc.class_id {
        28 => inline_texture_with_mode(source, &mut doc.body, texture_mode)
            .with_context(|| format!("texture {}", doc.file_id))?,
        89 => inline_cubemap(source, &mut doc.body)
            .with_context(|| format!("cubemap {}", doc.file_id))?,
        43 => inline_mesh(source, &mut doc.body),
        48 => slim_shader(&mut doc.body),
        213 => inline_sprite(&mut doc.body),
        _ => {}
    }
    Ok(())
}

pub(super) fn prepare_documents_with_mode(
    source: &(impl StreamSource + Sync),
    docs: &mut [unbound_yaml::Document],
    texture_mode: TextureInlineMode,
) -> Result<()> {
    #[cfg(feature = "parallel")]
    {
        let media_docs = docs
            .iter()
            .filter(|d| matches!(d.class_id, 28 | 89 | 43))
            .take(4)
            .count();
        if media_docs >= 4 {
            use rayon::prelude::*;
            return docs
                .par_iter_mut()
                .try_for_each(|doc| prepare_document(source, doc, texture_mode));
        }
    }
    for doc in docs {
        prepare_document(source, doc, texture_mode)?;
    }
    Ok(())
}

#[inline]
fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

#[inline]
fn ends_with_ignore_ascii_case(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len()
        && s.as_bytes()[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

fn external_guid_hex(guid: &[u8; 16]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 32];
    for (i, &b) in guid.iter().enumerate() {
        buf[i * 2] = LUT[(b & 0xf) as usize];
        buf[i * 2 + 1] = LUT[(b >> 4) as usize];
    }
    // SAFETY: `LUT` contains only ASCII bytes.
    unsafe { String::from_utf8_unchecked(buf.to_vec()) }
}

/// The pseudo GUID a reference to another file uses: a bundle file's `bundle:<name>`, a built-in
/// file's GUID, else the external's own GUID.
pub(super) fn external_reference(external: &External) -> String {
    let path = external.path.as_str();
    if ends_with_ignore_ascii_case(path, "unity default resources") {
        return "0000000000000000e000000000000000".into();
    }
    if ends_with_ignore_ascii_case(path, "unity_builtin_extra") {
        return "0000000000000000f000000000000000".into();
    }
    if starts_with_ignore_ascii_case(path, "archive:/") {
        let name = path.rsplit('/').next().unwrap_or(path);
        let mut out = String::with_capacity("bundle:".len() + name.len());
        out.push_str("bundle:");
        out.push_str(name);
        return out;
    }
    external_guid_hex(&external.guid)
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

#[cfg(test)]
pub(super) fn hex(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = vec![0u8; bytes.len() * 2];
    for (&b, dst) in bytes.iter().zip(out.chunks_exact_mut(2)) {
        dst[0] = LUT[(b >> 4) as usize];
        dst[1] = LUT[(b & 0xf) as usize];
    }
    // SAFETY: `LUT` contains only ASCII bytes.
    unsafe { String::from_utf8_unchecked(out) }
}

const HEX_DECODE_LUT: [u8; 256] = {
    let mut lut = [0xFFu8; 256];
    let mut i = 0usize;
    while i < 10 {
        lut[b'0' as usize + i] = i as u8;
        i += 1;
    }
    let mut j = 0usize;
    while j < 6 {
        lut[b'a' as usize + j] = (10 + j) as u8;
        lut[b'A' as usize + j] = (10 + j) as u8;
        j += 1;
    }
    lut
};

pub(super) fn unhex(text: &str) -> Vec<u8> {
    let raw = text.as_bytes();
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.chunks_exact(2) {
        let hi = HEX_DECODE_LUT[pair[0] as usize];
        let lo = HEX_DECODE_LUT[pair[1] as usize];
        if (hi | lo) < 16 {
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
    let mut streamed: Option<Vec<u8>> = None;
    if let Some(Value::Map(stream)) = get_mut(map, "m_StreamData") {
        let offset = scalar_i64(stream, "offset").unwrap_or(0) as usize;
        let size = scalar_i64(stream, "size").unwrap_or(0) as usize;
        if size > 0
            && let Some(Value::Scalar(path)) = stream.get("path")
            && !path.is_empty()
        {
            let pixels = bundle
                .stream_bytes(path, offset, size)
                .with_context(|| format!("its stream {path} is not in the bundle"))?
                .into_owned();
            streamed = Some(pixels);
        }
        set(stream, "path", Value::Scalar(String::new()));
        set(stream, "size", Value::Scalar("0".into()));
    }
    if let Some(pixels) = streamed {
        return Ok(pixels);
    }
    Ok(match get_mut(map, "image data") {
        Some(Value::Bytes(b)) => std::mem::take(b),
        Some(Value::Scalar(h)) => {
            // Move and drop the inline hex string immediately before decoding so peak RAM
            // does not hold both the 2x hex payload and the decoded pixel buffer simultaneously.
            let taken = std::mem::take(h);
            unhex(&taken)
        }
        _ => Vec::new(),
    })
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
        } else if let Some((block_format, unpacked_blocks)) =
            crate::crunch_unpack::unpack_crunch_blocks(format, &pixels, width, height, mips)
        {
            // Transcode Crunch directly to native GPU compressed blocks (DXT1/DXT5/ETC1/ETC2)
            // for all mips instead of expanding to RGBA32, preserving `m_SourceTextureFormat`
            // (and `m_SourceTextureData` in Editor mode) for Unity API parity.
            set(
                map,
                "m_SourceTextureFormat",
                Value::Scalar(format.to_string()),
            );
            set(map, "m_SourceMipCount", Value::Scalar(mips.to_string()));
            if texture_mode != TextureInlineMode::Compact {
                set(map, "m_SourceTextureData", Value::Bytes(pixels));
            }
            pixels = unpacked_blocks;
            set(
                map,
                "m_TextureFormat",
                Value::Scalar(block_format.to_string()),
            );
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
            set(map, "m_SourceTextureData", Value::Bytes(pixels));
        }
        pixels = decoded;
        set(map, "m_TextureFormat", Value::Scalar("4".into()));
        set(map, "m_MipCount", Value::Scalar(mips.to_string()));
    }
    set(map, "image data", Value::Bytes(pixels));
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
    set(map, "image data", Value::Bytes(pixels));
    Ok(())
}

/// A mesh's vertex bytes where the YAML form keeps them (`m_VertexData._typelessdata`, its size
/// in `m_DataSize`), from its stream (a `.resS` file) when it has one.
fn inline_mesh(bundle: &impl StreamSource, body: &mut Value) {
    let Value::Map(map) = body else { return };
    let mut streamed: Option<Vec<u8>> = None;
    if let Some(Value::Map(stream)) = get_mut(map, "m_StreamData") {
        let offset = scalar_i64(stream, "offset").unwrap_or(0) as usize;
        let size = scalar_i64(stream, "size").unwrap_or(0) as usize;
        if let Some(Value::Scalar(p)) = stream.get("path")
            && !p.is_empty()
        {
            streamed = bundle.stream_bytes(p, offset, size).map(|b| b.into_owned());
        }
        if streamed.is_some() {
            set(stream, "path", Value::Scalar(String::new()));
            set(stream, "size", Value::Scalar("0".into()));
        }
    }
    if let Some(Value::Map(vertex)) = get_mut(map, "m_VertexData") {
        let bytes = match streamed {
            Some(b) => b,
            None => match get_mut(vertex, "m_DataSize") {
                Some(Value::Bytes(b)) => std::mem::take(b),
                Some(Value::Scalar(h)) => {
                    let taken = std::mem::take(h);
                    unhex(&taken)
                }
                _ => Vec::new(),
            },
        };
        set(vertex, "m_DataSize", Value::Scalar(bytes.len().to_string()));
        set(vertex, "_typelessdata", Value::Bytes(bytes));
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
                    Some(Value::Bytes(b)) => std::mem::take(b),
                    Some(Value::Scalar(h)) => {
                        let taken = std::mem::take(h);
                        unhex(&taken)
                    }
                    _ => Vec::new(),
                };
                set(vertex, "m_DataSize", Value::Scalar(bytes.len().to_string()));
                set(vertex, "_typelessdata", Value::Bytes(bytes));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle::{Archive, Bundle, BundleFile, NODE_SERIALIZED, cache_form};
    use crate::serialized::{External, write_serialized_file};
    use unbound_yaml::Document;

    #[test]
    fn external_reference_matches_legacy_semantics_for_all_cases() {
        let cases = [
            External {
                guid: [0u8; 16],
                path: "Resources/unity default resources".into(),
            },
            External {
                guid: [0u8; 16],
                path: "Library/UNITY DEFAULT RESOURCES".into(),
            },
            External {
                guid: [0u8; 16],
                path: "Resources/unity_builtin_extra".into(),
            },
            External {
                guid: [0u8; 16],
                path: "Resources/Unity_Builtin_Extra".into(),
            },
            External {
                guid: [0u8; 16],
                path: "archive:/CAB-abc123/CAB-abc123".into(),
            },
            External {
                guid: [0u8; 16],
                path: "ARCHIVE:/CAB-MixedCase/CAB-MixedCase.sharedAssets".into(),
            },
            External {
                guid: [
                    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76,
                    0x54, 0x32, 0x10,
                ],
                path: "Assets/Materials/Test.mat".into(),
            },
        ];

        assert_eq!(
            external_reference(&cases[0]),
            "0000000000000000e000000000000000"
        );
        assert_eq!(
            external_reference(&cases[1]),
            "0000000000000000e000000000000000"
        );
        assert_eq!(
            external_reference(&cases[2]),
            "0000000000000000f000000000000000"
        );
        assert_eq!(
            external_reference(&cases[3]),
            "0000000000000000f000000000000000"
        );
        assert_eq!(external_reference(&cases[4]), "bundle:CAB-abc123");
        assert_eq!(
            external_reference(&cases[5]),
            "bundle:CAB-MixedCase.sharedAssets"
        );
        assert_eq!(external_reference(&cases[6]), cases[6].guid_hex());
    }

    #[test]
    fn hex_and_unhex_exact_roundtrip_and_invalid_handling() {
        assert_eq!(hex(&[]), "");
        assert_eq!(unhex(""), Vec::<u8>::new());
        let all_bytes: Vec<u8> = (0u8..=255).collect();
        let encoded = hex(&all_bytes);
        assert_eq!(encoded.len(), 512);
        assert_eq!(unhex(&encoded), all_bytes);
        assert_eq!(unhex(&encoded.to_ascii_uppercase()), all_bytes);
        // Invalid pairs and odd trailing nibble are skipped identically to the legacy decoder.
        assert_eq!(unhex("0aZZff1"), vec![0x0a, 0xff]);
    }

    #[test]
    fn synthetic_scene_bundle_roundtrip_chunked_and_cache_form_exact() {
        // Build a synthetic scene SerializedFile with hundreds of GameObjects, Transforms,
        // MonoBehaviours referencing externals, plus 8 streamed meshes and 8 RGBA32 streamed
        // textures so both `prepare_documents_with_mode` (parallel when enabled) and chunked
        // LZ4/uncompressed `Archive` + `cache_form` paths are exercised end-to-end.
        let mut res_stream = Vec::new();
        let mut docs = Vec::new();
        let mut next_id = 1i64;

        for i in 0..8usize {
            let tex_offset = res_stream.len();
            let tex_pixels: Vec<u8> = (0..256).map(|j| ((i * 31 + j) & 0xff) as u8).collect();
            res_stream.extend_from_slice(&tex_pixels);
            let mut stream_map = Map::default();
            stream_map
                .0
                .push(("offset".into(), Value::Scalar(tex_offset.to_string())));
            stream_map
                .0
                .push(("size".into(), Value::Scalar(tex_pixels.len().to_string())));
            stream_map.0.push((
                "path".into(),
                Value::Scalar("archive:/CAB-syn/CAB-syn.resS".into()),
            ));
            let mut body = Map::default();
            body.0
                .push(("m_Name".into(), Value::Scalar(format!("Tex_{i}"))));
            body.0.push(("m_Width".into(), Value::Scalar("8".into())));
            body.0.push(("m_Height".into(), Value::Scalar("8".into())));
            body.0
                .push(("m_TextureFormat".into(), Value::Scalar("4".into())));
            body.0
                .push(("m_MipCount".into(), Value::Scalar("1".into())));
            body.0
                .push(("m_IsReadable".into(), Value::Scalar("0".into())));
            body.0
                .push(("image data".into(), Value::Scalar(String::new())));
            body.0.push(("m_StreamData".into(), Value::Map(stream_map)));
            docs.push(Document {
                class_id: 28,
                file_id: next_id,
                stripped: false,
                type_name: "Texture2D".into(),
                body: Value::Map(body),
            });
            next_id += 1;

            let mesh_offset = res_stream.len();
            let mesh_bytes: Vec<u8> = (0..1024).map(|j| ((i * 17 + j) & 0xff) as u8).collect();
            res_stream.extend_from_slice(&mesh_bytes);
            let mut mstream = Map::default();
            mstream
                .0
                .push(("offset".into(), Value::Scalar(mesh_offset.to_string())));
            mstream
                .0
                .push(("size".into(), Value::Scalar(mesh_bytes.len().to_string())));
            mstream.0.push((
                "path".into(),
                Value::Scalar("archive:/CAB-syn/CAB-syn.resS".into()),
            ));
            let mut vdata = Map::default();
            vdata
                .0
                .push(("m_DataSize".into(), Value::Scalar(String::new())));
            let mut mbody = Map::default();
            mbody
                .0
                .push(("m_Name".into(), Value::Scalar(format!("Mesh_{i}"))));
            mbody.0.push(("m_VertexData".into(), Value::Map(vdata)));
            mbody.0.push(("m_StreamData".into(), Value::Map(mstream)));
            docs.push(Document {
                class_id: 43,
                file_id: next_id,
                stripped: false,
                type_name: "Mesh".into(),
                body: Value::Map(mbody),
            });
            next_id += 1;
        }

        // Pad `.resS` past LAZY_ARCHIVE_THRESHOLD (256 KiB) with > 4 blocks so chunked storage
        // and `read_large_non_lzma_span` are exercised on file-backed archives.
        res_stream.resize(600 * 1024, 0x5A);

        for i in 0..200usize {
            let go_id = next_id;
            let tr_id = next_id + 1;
            next_id += 2;
            let mut go = Map::default();
            go.0.push(("m_Name".into(), Value::Scalar(format!("Obj_{i}"))));
            go.0.push(("m_IsActive".into(), Value::Scalar("1".into())));
            docs.push(Document {
                class_id: 1,
                file_id: go_id,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(go),
            });
            let mut tr = Map::default();
            let mut go_ref = Map::default();
            go_ref
                .0
                .push(("m_FileID".into(), Value::Scalar("0".into())));
            go_ref
                .0
                .push(("m_PathID".into(), Value::Scalar(go_id.to_string())));
            tr.0.push(("m_GameObject".into(), Value::Map(go_ref)));
            let mut ext_ref = Map::default();
            ext_ref
                .0
                .push(("m_FileID".into(), Value::Scalar(((i % 3) + 1).to_string())));
            ext_ref
                .0
                .push(("m_PathID".into(), Value::Scalar((1000 + i).to_string())));
            tr.0.push(("m_ExternalAsset".into(), Value::Map(ext_ref)));
            docs.push(Document {
                class_id: 4,
                file_id: tr_id,
                stripped: false,
                type_name: "Transform".into(),
                body: Value::Map(tr),
            });
        }

        let externals = vec![
            External {
                guid: [0u8; 16],
                path: "Resources/unity_builtin_extra".into(),
            },
            External {
                guid: [0u8; 16],
                path: "archive:/CAB-shared01/CAB-shared01".into(),
            },
            External {
                guid: [
                    0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x0f, 0xed, 0xcb, 0xa9, 0x87,
                    0x65, 0x43, 0x21,
                ],
                path: "Assets/Shared/Mat.mat".into(),
            },
        ];

        let serialized = write_serialized_file("6000.0.71f1", 19, &docs, &externals).unwrap();
        let bundle = Bundle {
            unity_version: "6000.0.71f1".into(),
            files: vec![
                BundleFile {
                    path: "CAB-syn".into(),
                    flags: NODE_SERIALIZED,
                    data: serialized.bytes,
                },
                BundleFile {
                    path: "CAB-syn.resS".into(),
                    flags: 0,
                    data: res_stream,
                },
            ],
        };

        let lz4_bytes = bundle.write();
        let raw_bytes = bundle.write_with_compression(0, false).unwrap().0;

        // Verify exact equivalence between eager Bundle::documents, chunked LZ4 Archive,
        // chunked uncompressed Archive, and `cache_form(..., compress: true)` (Lz4Flex `compress_into`).
        let eager_docs = bundle.documents("CAB-syn").unwrap();
        let archive_lz4 = Archive::open_bytes(lz4_bytes.clone(), 0).unwrap();
        let archive_raw = Archive::open_bytes(raw_bytes.clone(), 0).unwrap();
        assert_eq!(archive_lz4.documents("CAB-syn").unwrap(), eager_docs);
        assert_eq!(archive_raw.documents("CAB-syn").unwrap(), eager_docs);

        let rewritten = cache_form(&raw_bytes, true).unwrap();
        assert!(rewritten.rewritten);
        let archive_cached = Archive::open_bytes(rewritten.data, 0).unwrap();
        assert_eq!(archive_cached.documents("CAB-syn").unwrap(), eager_docs);

        // Verify file-backed `Layout::read_from_file` + `Archive::open_file` matches byte-for-byte.
        let tmp = std::env::temp_dir().join(format!(
            "unbound_bundle_syn_scene_{}.bundle",
            std::process::id()
        ));
        std::fs::write(&tmp, &lz4_bytes).unwrap();
        let file_archive = Archive::open_file(&tmp, 0, 0).unwrap();
        assert_eq!(file_archive.documents("CAB-syn").unwrap(), eager_docs);
        assert_eq!(
            file_archive.file_bytes("CAB-syn.resS").unwrap().as_ref(),
            bundle.file("CAB-syn.resS").unwrap().data.as_slice()
        );
        let _ = std::fs::remove_file(&tmp);
    }
}
