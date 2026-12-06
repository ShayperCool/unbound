//! The `.meta` the Editor writes for a SpeedTree 7 (`.spm`) file it imports for the first time:
//! the SpeedTreeImporter section of serializedVersion 7 with the tree's level settings (Unity
//! 6000.0.71f1, tests/projects/speedtree7 profile fresh).
//!
//! A `.spm` file is a gzip-compressed XML model followed immediately by an uncompressed
//! `SRT 07.0.0` runtime trailer and a trailing 16-bit one's-complement checksum. The trailer decides
//! three things: the number of mesh levels, whether a vertical billboard is present (adding one
//! overriding level at the end: no light probes or reflection probes, wind quality at most Fastest),
//! and the best wind quality (derived from the wind option flags), which is also the selected
//! quality and every mesh level's. Unlike SpeedTree 8 (`motionVectorModeEnumValue: 1`), a new
//! SpeedTree 7 `.meta` writes `motionVectorModeEnumValue: -1`.

use crate::speedtree8_meta::{TreeShape, section_with_motion_vector};
use flate2::bufread::GzDecoder;
use std::io;

/// The 16-byte signature the embedded runtime trailer starts with.
const SIGNATURE: &[u8; 16] = b"SRT 07.0.0\0\0\0\0\0\0";
/// Offset of the 28 wind option bytes inside the `SRT 07.0.0` trailer.
const WIND_OPTIONS_OFFSET: usize = 1396;
const WIND_OPTIONS_LEN: usize = 28;
/// Offset of the string table right after the header (64) and wind block (1376).
const STRING_TABLE_OFFSET: usize = 1440;
/// Fixed size of one serialized render state record in `SRT 07.0.0`.
const RENDER_STATE_SIZE: usize = 720;
/// Size of one collision object record (`pad`, `string_index`, 2x `vec3`, `radius`).
const COLLISION_SIZE: usize = 36;
/// Size of the horizontal billboard + custom data block between vertical billboard and render states.
const HORIZONTAL_AND_CUSTOM_SIZE: usize = 4 + 32 + 48 + 20;

// Wind option indices (the 28 option bytes in `SRT 07.0.0`, matching SpeedTree8File.WindOption).
const OPT_GLOBAL_WIND: usize = 0;
const OPT_BRANCH_SIMPLE_1: usize = 2;
const OPT_BRANCH_DIRECTIONAL_FROND_1: usize = 4;
const OPT_LEAF_RIPPLE_VERTEX_NORMAL_1: usize = 14;
const OPT_LEAF_TUMBLE_1: usize = 16;

/// Little-endian `u32` at `at`, or `None` when out of bounds.
fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    let slice = bytes.get(at..end)?;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

/// 16-bit one's-complement checksum over `body` with 32-bit wrapping accumulation, matching the
/// 2-byte trailer at the end of an embedded `SRT 07.0.0` block.
pub fn checksum(body: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut chunks = body.chunks_exact(2);
    for pair in &mut chunks {
        sum = sum.wrapping_add(u16::from_le_bytes([pair[0], pair[1]]) as u32);
    }
    if let Some(&last) = chunks.remainder().first() {
        sum = sum.wrapping_add(last as u32);
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// Locates the `SRT 07.0.0` trailer immediately following the gzip member of a `.spm` file, or
/// `None` when the file is not a valid gzip stream with a `SRT 07.0.0` trailer and valid checksum.
pub fn extract_srt(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.len() < 18 || bytes[0] != 0x1f || bytes[1] != 0x8b {
        return None;
    }
    let mut decoder = GzDecoder::new(bytes);
    io::copy(&mut decoder, &mut io::sink()).ok()?;
    let srt = decoder.into_inner();
    if srt.len() < STRING_TABLE_OFFSET + 2 || !srt.starts_with(SIGNATURE) {
        return None;
    }
    let body_len = srt.len() - 2;
    let stored = u16::from_le_bytes([srt[body_len], srt[body_len + 1]]);
    if checksum(&srt[..body_len]) != stored {
        return None;
    }
    Some(&srt[..body_len])
}

/// Best wind quality (`0..=5`) the Unity 6000.0.71f1 Editor assigns a SpeedTree 7 tree from its
/// 28 wind option flags.
fn best_wind_quality(opts: &[u8]) -> u32 {
    if opts[OPT_GLOBAL_WIND] == 0 {
        return 0;
    }
    if opts[OPT_BRANCH_DIRECTIONAL_FROND_1] != 0 {
        return 5;
    }
    if opts[OPT_LEAF_TUMBLE_1] != 0 {
        return 4;
    }
    if opts[OPT_BRANCH_SIMPLE_1] != 0 {
        return 3;
    }
    if opts[OPT_LEAF_RIPPLE_VERTEX_NORMAL_1] != 0 {
        return 2;
    }
    1
}

/// Result of inspecting a SpeedTree 7 (`.spm`) file for `.meta` generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpmMeta {
    /// Valid `SRT 07.0.0` tree of a measured layout.
    Valid(TreeShape),
    /// Empty, non-gzip, missing trailer, bad checksum, or truncated/corrupt `SRT 07.0.0` data.
    /// Matches Unity 6000.0.71f1 (`tests/projects/speedtree7` profile `synthetic`): the Editor
    /// still writes a `SpeedTreeImporter` `.meta` with `bestWindQuality: 4`,
    /// `selectedWindQuality: -1`, `hasBillboard: 0`, and `lODSettings: []`.
    Corrupt,
}

/// Classifies a SpeedTree 7 (`.spm`) file for `.meta` generation. Returns `None` only for valid
/// `SRT 07.0.0` files using an unmeasured layout (big-endian, non-Unity coordinate system, or
/// nonzero texcoord flip flag), which stay refused loudly.
pub fn classify(bytes: &[u8]) -> Option<SpmMeta> {
    let Some(srt) = extract_srt(bytes) else {
        return Some(SpmMeta::Corrupt);
    };
    // Header flags at +16..+20: [big_endian, coord_sys, texcoord_flip, reserved].
    // Measured Unity trees are little-endian (0), coordinate system 3 (Y-up left-handed), and
    // unflipped texcoords (0).
    if srt[16] != 0 || srt[17] != 3 || srt[18] != 0 {
        return None;
    }
    Some(match parse_shape(srt) {
        Some(shape) => SpmMeta::Valid(shape),
        None => SpmMeta::Corrupt,
    })
}

/// The shape of a SpeedTree 7 (`.spm`) file, `None` when it is not a valid `SRT 07.0.0` file of a
/// measured layout (little-endian, Unity Y-up left-handed coordinate system).
pub fn shape(bytes: &[u8]) -> Option<TreeShape> {
    match classify(bytes) {
        Some(SpmMeta::Valid(shape)) => Some(shape),
        _ => None,
    }
}

fn parse_shape(srt: &[u8]) -> Option<TreeShape> {
    let best_wind_quality =
        best_wind_quality(&srt[WIND_OPTIONS_OFFSET..WIND_OPTIONS_OFFSET + WIND_OPTIONS_LEN]);

    // String table.
    let mut pos = STRING_TABLE_OFFSET;
    let n_str = u32_le(srt, pos)? as usize;
    pos = pos.checked_add(4)?;
    let mut str_bytes: usize = 0;
    for _ in 0..n_str {
        let padded_len = u32_le(srt, pos.checked_add(4)?)? as usize;
        str_bytes = str_bytes.checked_add(padded_len)?;
        pos = pos.checked_add(8)?;
    }
    pos = pos.checked_add(str_bytes)?;

    // Collision objects.
    let n_col = u32_le(srt, pos)? as usize;
    pos = pos
        .checked_add(4)?
        .checked_add(n_col.checked_mul(COLLISION_SIZE)?)?;

    // Vertical billboard: width, top, bottom (12 B), n_images (4 B), texcoords (n*16), rotated (aligned to 4),
    // n_verts (4 B), n_indices (4 B), verts (nv*8), indices (ni*2 aligned to 4).
    let vb_n_images = u32_le(srt, pos.checked_add(12)?)? as usize;
    pos = pos.checked_add(16)?;
    let rot_padded = vb_n_images.checked_add(3)? & !3;
    pos = pos
        .checked_add(vb_n_images.checked_mul(16)?)?
        .checked_add(rot_padded)?;
    let vb_n_verts = u32_le(srt, pos)? as usize;
    let vb_n_inds = u32_le(srt, pos.checked_add(4)?)? as usize;
    pos = pos.checked_add(8)?;
    let inds_padded = vb_n_inds.checked_mul(2)?.checked_add(3)? & !3;
    pos = pos
        .checked_add(vb_n_verts.checked_mul(8)?)?
        .checked_add(inds_padded)?;
    let has_billboard = vb_n_images > 0 && vb_n_verts > 0 && vb_n_inds > 0;

    // Horizontal billboard + custom data.
    pos = pos.checked_add(HORIZONTAL_AND_CUSTOM_SIZE)?;

    // Render states: n_rs 3D render states + 1 billboard render state, each 720 bytes.
    let n_rs = u32_le(srt, pos)? as usize;
    pos = pos
        .checked_add(4)?
        .checked_add(n_rs.checked_add(1)?.checked_mul(RENDER_STATE_SIZE)?)?;

    // Geometry header: 3 reserved u32s, then n_lods.
    let mesh_lods = u32_le(srt, pos.checked_add(12)?)? as usize;
    // Verify the geometry header itself lies within the trailer.
    if pos.checked_add(16)? > srt.len() {
        return None;
    }
    let lods = mesh_lods.checked_add(usize::from(has_billboard))?;
    Some(TreeShape {
        lods,
        last_lod_is_billboard: has_billboard,
        best_wind_quality,
    })
}

/// The importer section of the new `.meta` of a SpeedTree 7 tree of `shape` (after
/// `fileFormatVersion` and `guid`).
pub fn section(shape: &TreeShape) -> String {
    section_with_motion_vector(shape, -1)
}

/// The importer section Unity 6000.0.71f1 writes for a corrupt or unreadable `.spm` file
/// (`tests/projects/speedtree7` profile `synthetic`).
pub fn corrupt_section() -> String {
    "SpeedTreeImporter:\n  externalObjects: {}\n  serializedVersion: 7\n  mainColor: {r: 1, g: 1, b: 1, a: 1}\n  \
     hueVariation: {r: 1, g: 0.5, b: 0, a: 0.1}\n  alphaTestRef: 0.33\n  enableHueVariation: 0\n  enableBumpMapping: 1\n  \
     enableSubsurfaceScattering: 1\n  bestWindQuality: 4\n  selectedWindQuality: -1\n  enableShadowCasting: 1\n  \
     enableShadowReceiving: 1\n  enableLightProbes: 1\n  reflectionProbeEnumValue: 1\n  hasBillboard: 0\n  lODSettings: []\n  \
     enableSmoothLODTransition: 1\n  animateCrossFading: 1\n  billboardTransitionCrossFadeWidth: 0.25\n  fadeOutWidth: 0.25\n  \
     scaleFactor: 0.3048\n  unitConversionEnumValue: 1\n  motionVectorModeEnumValue: -1\n  generateColliders: 1\n  \
     generateRigidbody: 1\n  materialVersion: 3\n  materialLocation: 1\n  fileIDType: 2\n  userData: \n  assetBundleName: \n  \
     assetBundleVariant: \n"
        .to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    /// Builds a minimal valid SpeedTree 7 `.spm` file (gzipped XML + `SRT 07.0.0` + checksum).
    pub(crate) fn tree(mesh_lods: usize, has_billboard: bool, wind_options: &[usize]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(b"<?xml version=\"1.0\"?><SpeedTree Version=\"5\"/>")
            .unwrap();
        let mut out = gz.finish().unwrap();

        let mut srt = vec![0u8; STRING_TABLE_OFFSET];
        srt[..16].copy_from_slice(SIGNATURE);
        srt[16] = 0; // little-endian
        srt[17] = 3; // Y-up left-handed (Unity)
        for &opt in wind_options {
            srt[WIND_OPTIONS_OFFSET + opt] = 1;
        }
        // String table: 0 strings.
        srt.extend(0u32.to_le_bytes());
        // Collisions: 0.
        srt.extend(0u32.to_le_bytes());
        // Vertical billboard.
        srt.extend(10.0f32.to_le_bytes());
        srt.extend(20.0f32.to_le_bytes());
        srt.extend(0.0f32.to_le_bytes());
        if has_billboard {
            srt.extend(1u32.to_le_bytes()); // n_images
            srt.extend([0u8; 16]); // 1 texcoord
            srt.extend([0u8; 4]); // 1 rotated byte padded to 4
            srt.extend(3u32.to_le_bytes()); // n_verts
            srt.extend(3u32.to_le_bytes()); // n_inds
            srt.extend([0u8; 24]); // 3 * 8 verts
            srt.extend([0u8; 8]); // 3 * 2 inds padded to 8
        } else {
            srt.extend(0u32.to_le_bytes()); // n_images
            srt.extend(0u32.to_le_bytes()); // n_verts
            srt.extend(0u32.to_le_bytes()); // n_inds
        }
        // Horizontal billboard + custom data.
        srt.extend([0u8; HORIZONTAL_AND_CUSTOM_SIZE]);
        // Render states: 0 3D + 1 billboard.
        srt.extend(0u32.to_le_bytes());
        srt.extend([0u8; RENDER_STATE_SIZE]);
        // Geometry header: 3 zeros + mesh_lods.
        srt.extend([0u8; 12]);
        srt.extend((mesh_lods as u32).to_le_bytes());

        let chk = checksum(&srt);
        srt.extend(chk.to_le_bytes());
        out.extend(srt);
        out
    }

    #[test]
    fn shape_extracts_lods_billboard_and_wind_quality() {
        assert_eq!(
            shape(&tree(3, true, &[OPT_GLOBAL_WIND, OPT_LEAF_TUMBLE_1])),
            Some(TreeShape {
                lods: 4,
                last_lod_is_billboard: true,
                best_wind_quality: 4,
            })
        );
        assert_eq!(
            shape(&tree(3, false, &[OPT_GLOBAL_WIND, OPT_BRANCH_SIMPLE_1])),
            Some(TreeShape {
                lods: 3,
                last_lod_is_billboard: false,
                best_wind_quality: 3,
            })
        );
        assert_eq!(
            shape(&tree(
                2,
                true,
                &[
                    OPT_GLOBAL_WIND,
                    OPT_BRANCH_DIRECTIONAL_FROND_1,
                    OPT_LEAF_TUMBLE_1
                ]
            )),
            Some(TreeShape {
                lods: 3,
                last_lod_is_billboard: true,
                best_wind_quality: 5,
            })
        );
        assert_eq!(
            shape(&tree(
                2,
                false,
                &[OPT_GLOBAL_WIND, OPT_LEAF_RIPPLE_VERTEX_NORMAL_1]
            )),
            Some(TreeShape {
                lods: 2,
                last_lod_is_billboard: false,
                best_wind_quality: 2,
            })
        );
        assert_eq!(
            shape(&tree(2, false, &[OPT_GLOBAL_WIND])),
            Some(TreeShape {
                lods: 2,
                last_lod_is_billboard: false,
                best_wind_quality: 1,
            })
        );
        // Without GLOBAL_WIND, wind quality is 0 even if other options are set.
        assert_eq!(
            shape(&tree(2, false, &[OPT_LEAF_TUMBLE_1])),
            Some(TreeShape {
                lods: 2,
                last_lod_is_billboard: false,
                best_wind_quality: 0,
            })
        );
    }

    #[test]
    fn rejects_corrupt_checksum_or_unmeasured_flags() {
        let mut bad_chk = tree(3, true, &[OPT_GLOBAL_WIND]);
        *bad_chk.last_mut().unwrap() ^= 1;
        assert_eq!(shape(&bad_chk), None);

        assert_eq!(shape(b"not a gzip"), None);

        // Unsupported coordinate system (not 3).
        let mut wrong_cs = tree(3, true, &[OPT_GLOBAL_WIND]);
        let srt_start = wrong_cs.windows(16).position(|w| w == SIGNATURE).unwrap();
        wrong_cs[srt_start + 17] = 1;
        let end = wrong_cs.len() - 2;
        let chk = checksum(&wrong_cs[srt_start..end]);
        wrong_cs[end..].copy_from_slice(&chk.to_le_bytes());
        assert_eq!(shape(&wrong_cs), None);

        // Unsupported texcoord_flip flag (nonzero).
        let mut flipped_uv = tree(3, true, &[OPT_GLOBAL_WIND]);
        let srt_start = flipped_uv.windows(16).position(|w| w == SIGNATURE).unwrap();
        flipped_uv[srt_start + 18] = 1;
        let end = flipped_uv.len() - 2;
        let chk = checksum(&flipped_uv[srt_start..end]);
        flipped_uv[end..].copy_from_slice(&chk.to_le_bytes());
        assert_eq!(shape(&flipped_uv), None);
        assert_eq!(classify(&flipped_uv), None);
        assert_eq!(classify(b""), Some(SpmMeta::Corrupt));
        assert_eq!(classify(b"not a gzip"), Some(SpmMeta::Corrupt));
        assert_eq!(classify(&bad_chk), Some(SpmMeta::Corrupt));
        assert_eq!(classify(&wrong_cs), None);
        let corrupt = corrupt_section();
        assert!(corrupt.contains("  bestWindQuality: 4\n  selectedWindQuality: -1\n"));
        assert!(corrupt.contains("  hasBillboard: 0\n  lODSettings: []\n"));
        assert!(corrupt.contains("  motionVectorModeEnumValue: -1\n"));
    }

    #[test]
    fn section_uses_motion_vector_minus_one() {
        let text = section(&TreeShape {
            lods: 4,
            last_lod_is_billboard: true,
            best_wind_quality: 4,
        });
        assert!(text.contains("  motionVectorModeEnumValue: -1\n"));
        assert!(text.contains("  hasBillboard: 1\n"));
        assert!(text.contains("  bestWindQuality: 4\n  selectedWindQuality: 4\n"));
    }
}
