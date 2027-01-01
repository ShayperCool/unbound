//! Imported models as the engine loads them: the documents of the model's prefab (GameObjects,
//! Transforms, renderers, Materials and Mesh sub-assets with the importer's fileIDs), so that loading
//! a model and expanding a scene's instance of one go through the same prefab machinery as a
//! `.prefab` file; and the geometry of its meshes, which the Mesh documents only point at.
use crate::render_protocol::{SubMeshPacket, Vector3, Vector4, owned};
use base64::Engine as _;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value as Json, json};
use unbound_assets::{
    ImportedModel,
    model::{
        ClipMask, CurveKey, Key, MaterialDescription, MaterialImportMode, MaterialLocation,
        ModelClip, ModelMaterial, ModelMesh, RendererKind, curves, human_transforms_kept,
        mask_keeps,
    },
};
use unbound_project::AssetDb;
use unbound_yaml::{Document, Guid, Map, Value};

const GAME_OBJECT: i32 = 1;
const TRANSFORM: i32 = 4;
const CAMERA: i32 = 20;
const MATERIAL: i32 = 21;
const MESH_RENDERER: i32 = 23;
const MESH_FILTER: i32 = 33;
const MESH: i32 = 43;
const MESH_COLLIDER: i32 = 64;
const ANIMATOR: i32 = 95;
const AVATAR: i32 = 90;
const LIGHT: i32 = 108;
const ANIMATION: i32 = 111;
const ANIMATION_CLIP: i32 = 74;
const SKINNED_MESH_RENDERER: i32 = 137;
const LOD_GROUP: i32 = 205;
/// The main object of a texture asset.
const TEXTURE_MAIN: i64 = 2_800_000;
/// The main object of a material asset.
const MATERIAL_MAIN: i64 = 2_100_000;

/// Unity's built-in resources (`unity_builtin_extra`).
const BUILTIN_EXTRA: &str = "0000000000000000f000000000000000";
const DEFAULT_MATERIAL: i64 = 10303;
const STANDARD_SHADER: i64 = 46;

fn scalar(v: impl ToString) -> Value {
    Value::Scalar(v.to_string())
}

fn map<'a>(entries: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    Value::Map(Map::from(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect::<Vec<_>>(),
    ))
}

fn local(file_id: i64) -> Value {
    map([("fileID", scalar(file_id))])
}

fn external(file_id: i64, guid: &str, kind: i32) -> Value {
    map([
        ("fileID", scalar(file_id)),
        ("guid", scalar(guid)),
        ("type", scalar(kind)),
    ])
}

fn vec2(v: [f32; 2]) -> Value {
    map([("x", scalar(v[0])), ("y", scalar(v[1]))])
}

fn vec3(v: [f32; 3]) -> Value {
    map([
        ("x", scalar(v[0])),
        ("y", scalar(v[1])),
        ("z", scalar(v[2])),
    ])
}

fn color(v: [f32; 4]) -> Value {
    map(vec![
        ("r", scalar(v[0])),
        ("g", scalar(v[1])),
        ("b", scalar(v[2])),
        ("a", scalar(v[3])),
    ])
}

fn quat(v: [f32; 4]) -> Value {
    map(vec![
        ("x", scalar(v[0])),
        ("y", scalar(v[1])),
        ("z", scalar(v[2])),
        ("w", scalar(v[3])),
    ])
}

fn doc(class_id: i32, file_id: i64, type_name: &str, body: Value) -> Document {
    Document {
        class_id,
        file_id,
        stripped: false,
        type_name: type_name.to_string(),
        body,
    }
}

/// The documents of a model's prefab. `path` is the model's asset path; `db` finds the textures
/// and external materials its materials name.
pub fn documents(guid: Guid, path: &str, model: &ImportedModel, db: &AssetDb) -> Vec<Document> {
    documents_inner(guid, path, model, db, false, false, None, None, None)
}

/// Like [`documents`], but emits lightweight metadata stubs for model `AnimationClip` sub-assets
/// (`m_UnboundModel` + `m_UnboundClip`) so the runtime loads keyframe curves lazily through the
/// compact binary `model-clip-curves` bridge instead of expanding every keyframe into YAML nodes.
pub fn documents_for_runtime(
    guid: Guid,
    path: &str,
    model: &ImportedModel,
    db: &AssetDb,
) -> Vec<Document> {
    documents_inner(guid, path, model, db, true, false, None, None, None)
}

/// Like [`documents_for_runtime`], but tailored for standalone `.umesh` v6 containers:
/// - Omits Editor-only `__preview__<take>` clips (`clip.preview == true`) unless referenced by a
///   non-preview clip's `additive_reference.clip`.
/// - Emits deferred `AnimationClip` metadata stubs (`m_UnboundModel` = 32-char lowercase model
///   GUID, `m_UnboundClip` = dense index into the returned `UMC1` binary clip payloads).
/// - Returns `(docs, clip_payloads)` where `clip_payloads[i]` is the canonical `UMC1` binary curve
///   payload for the kept clip whose stub carries `m_UnboundClip == i`.
pub fn documents_and_clips_for_umesh(
    guid: Guid,
    path: &str,
    model: &ImportedModel,
    db: &AssetDb,
) -> (Vec<Document>, Vec<Vec<u8>>) {
    let mut clip_payloads = Vec::new();
    let docs = documents_inner(
        guid,
        path,
        model,
        db,
        true,
        true,
        Some(&mut clip_payloads),
        None,
        None,
    );
    (docs, clip_payloads)
}

/// Like [`documents`], but writes every `Mesh` sub-asset in Unity's serialized mesh layout
/// (using `m_CompressedMesh` when `model.settings.mesh_compression` is Low/Medium/High, or vertex
/// streams appended 16-byte aligned into `res_s_buf` via `m_StreamData`, `m_IndexBuffer`,
/// `m_SubMeshes`, `m_BindPose`, `m_Shapes`, and `m_LocalAABB` when uncompressed) and keeps
/// `AnimationClip` curves eager and compact so AssetBundle objects are self-contained with no
/// source-model GUID lookup at runtime.
pub fn documents_for_bundle(
    guid: Guid,
    path: &str,
    model: &ImportedModel,
    db: &AssetDb,
    res_s_internal: &str,
    res_s_buf: &mut Vec<u8>,
    needed_ids: Option<&std::collections::HashSet<i64>>,
) -> Vec<Document> {
    documents_inner(
        guid,
        path,
        model,
        db,
        false,
        false,
        None,
        Some((res_s_internal, res_s_buf)),
        needed_ids,
    )
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = Vec::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize]);
        out.push(LUT[(b & 0x0f) as usize]);
    }
    // SAFETY: LUT is pure ASCII.
    unsafe { String::from_utf8_unchecked(out) }
}

fn pack_bits_lsb(values: &[u32], bit_size: u8) -> Vec<u8> {
    if values.is_empty() || bit_size == 0 {
        return Vec::new();
    }
    let bit_size = bit_size.min(32) as usize;
    let total_bytes = (values.len() * bit_size).div_ceil(8);
    let mut out = vec![0u8; total_bytes];
    let mask = if bit_size == 32 {
        u32::MAX
    } else {
        (1u32 << bit_size) - 1
    };
    let mut byte_pos = 0usize;
    let mut bit_pos = 0usize;
    for &raw in values {
        let mut v = raw & mask;
        let mut remaining = bit_size;
        while remaining > 0 {
            let take = remaining.min(8 - bit_pos);
            let low = (v & ((1u32 << take) - 1)) as u8;
            out[byte_pos] |= low << bit_pos;
            v >>= take;
            bit_pos += take;
            remaining -= take;
            if bit_pos == 8 {
                bit_pos = 0;
                byte_pos += 1;
            }
        }
    }
    out
}

fn pack_int_vector(values: &[u32]) -> Value {
    if values.is_empty() {
        return map(vec![
            ("m_NumItems", scalar(0)),
            ("m_Data", Value::Bytes(Vec::new())),
            ("m_BitSize", scalar(0)),
        ]);
    }
    let max_val = values.iter().copied().max().unwrap_or(0);
    let bit_size = if max_val == 0 {
        0u8
    } else {
        (32 - max_val.leading_zeros()) as u8
    };
    let data = pack_bits_lsb(values, bit_size);
    map(vec![
        ("m_NumItems", scalar(values.len())),
        ("m_Data", Value::Bytes(data)),
        ("m_BitSize", scalar(bit_size)),
    ])
}

fn pack_float_vector(values: &[f32], bit_size: u8, clamp_unit_unorm: bool) -> Option<Value> {
    if values.is_empty() {
        return Some(map(vec![
            ("m_NumItems", scalar(0)),
            ("m_Range", scalar(0.0f32)),
            ("m_Start", scalar(0.0f32)),
            ("m_Data", Value::Bytes(Vec::new())),
            ("m_BitSize", scalar(0)),
        ]));
    }
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    for &v in values {
        if !v.is_finite() {
            return None;
        }
        min_v = min_v.min(v);
        max_v = max_v.max(v);
    }
    let mut range = (max_v as f64 - min_v as f64) as f32;
    if !range.is_finite() || range < 0.0 {
        return None;
    }
    if clamp_unit_unorm && min_v >= 0.0 && max_v <= 1.0 && min_v + range > 1.0 {
        range = (1.0 - min_v).max(0.0);
    }
    if range == 0.0 || bit_size == 0 {
        return Some(map(vec![
            ("m_NumItems", scalar(values.len())),
            ("m_Range", scalar(0.0f32)),
            ("m_Start", scalar(min_v)),
            ("m_Data", Value::Bytes(Vec::new())),
            ("m_BitSize", scalar(0)),
        ]));
    }
    let bit_size = bit_size.clamp(1, 32);
    let mask = if bit_size == 32 {
        u32::MAX as f64
    } else {
        ((1u64 << bit_size) - 1) as f64
    };
    let inv_range = mask / (range as f64);
    let mut quantized = Vec::with_capacity(values.len());
    for &v in values {
        let q = ((v as f64 - min_v as f64) * inv_range)
            .round()
            .clamp(0.0, mask) as u32;
        quantized.push(q);
    }
    let data = pack_bits_lsb(&quantized, bit_size);
    Some(map(vec![
        ("m_NumItems", scalar(values.len())),
        ("m_Range", scalar(range)),
        ("m_Start", scalar(min_v)),
        ("m_Data", Value::Bytes(data)),
        ("m_BitSize", scalar(bit_size)),
    ]))
}

/// Quantizes per-vertex skin weights into Unity's 5-bit `CompressedMesh` encoding (integer weights
/// summing to 31, omitting the 4th weight when 4 influences are active). Returns `None` if any
/// vertex has non-finite or zero total weight so the caller falls back to uncompressed streams.
fn pack_compressed_weights(
    bone_weights: &[unbound_assets::model::BoneWeight],
) -> Option<(Vec<u32>, Vec<u32>)> {
    const WEIGHT_SUM: u32 = 31;
    let mut weights_out = Vec::with_capacity(bone_weights.len() * 2);
    let mut bones_out = Vec::with_capacity(bone_weights.len() * 2);
    for bw in bone_weights {
        let mut sum = 0.0f64;
        for &w in &bw.weights {
            if !w.is_finite() || w < 0.0 {
                return None;
            }
            sum += w as f64;
        }
        if sum <= 1e-6 {
            return None;
        }
        let mut pairs: [(f64, u32); 4] =
            std::array::from_fn(|i| (bw.weights[i] as f64 / sum, u32::from(bw.bones[i])));
        pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut q = [0u32; 4];
        let mut frac = [(0usize, 0.0f64); 4];
        let mut q_sum = 0u32;
        for i in 0..4 {
            let scaled = pairs[i].0 * WEIGHT_SUM as f64;
            let floor = scaled.floor() as u32;
            q[i] = floor;
            q_sum += floor;
            frac[i] = (i, scaled - floor as f64);
        }
        frac.sort_by(|a, b| b.1.total_cmp(&a.1));
        let rem = WEIGHT_SUM.saturating_sub(q_sum) as usize;
        for &(idx, _) in frac.iter().take(rem.min(4)) {
            q[idx] += 1;
        }
        let mut qb: [(u32, u32); 4] = std::array::from_fn(|i| (q[i], pairs[i].1));
        qb.sort_by(|a, b| b.0.cmp(&a.0));
        let mut acc = 0u32;
        for (j, &(wq, bi)) in qb.iter().enumerate() {
            if j == 3 {
                // Decoder derives slot 3 weight as `(31 - acc) / 31.0` and reads only bone index.
                bones_out.push(bi);
                break;
            }
            weights_out.push(wq);
            bones_out.push(bi);
            acc += wq;
            if acc >= WEIGHT_SUM {
                break;
            }
        }
    }
    Some((weights_out, bones_out))
}

/// Builds Unity's `m_CompressedMesh` payload for `ModelImporterMeshCompression` Low (1), Medium (2),
/// or High (3) matching Unity 6000.0.71f1 quantization bit widths. Returns `None` if any vertex
/// attribute is non-finite or cannot be represented accurately, in which case the caller writes
/// uncompressed vertex streams.
fn try_build_compressed_mesh(
    mesh: &ModelMesh,
    compression: u8,
    has_norm: bool,
    has_tan: bool,
    has_col: bool,
    uv_present: &[bool; 8],
    has_skin: bool,
    all_indices: &[u32],
) -> Option<Value> {
    let (pos_bits, norm_bits, base_uv_bits, col_bits) = match compression {
        1 => (20u8, 10u8, 16u8, 8u8),
        2 => (16u8, 8u8, 10u8, 6u8),
        3 => (10u8, 6u8, 8u8, 4u8),
        _ => return None,
    };
    let vert_count = mesh.positions.len();
    if vert_count == 0 {
        return None;
    }

    let mut verts = Vec::with_capacity(vert_count * 3);
    for p in &mesh.positions {
        verts.extend_from_slice(p);
    }
    let packed_verts = pack_float_vector(&verts, pos_bits, false)?;

    let mut uv_info: u32 = 0;
    let mut uv_floats = Vec::new();
    for (ch, &present) in uv_present.iter().enumerate() {
        if present {
            // Bit 2 = present (4), bits 0..1 = dimension - 1 (1 for 2D UV) => 5.
            uv_info |= 5u32 << (ch * 4);
            uv_floats.reserve(vert_count * 2);
            for uv in &mesh.uvs[ch] {
                uv_floats.extend_from_slice(uv);
            }
        }
    }
    let uv_bits = if uv_floats.is_empty() {
        0u8
    } else {
        let (mut uv_min, mut uv_max) = (f32::INFINITY, f32::NEG_INFINITY);
        for &u in &uv_floats {
            if !u.is_finite() {
                return None;
            }
            uv_min = uv_min.min(u);
            uv_max = uv_max.max(u);
        }
        let uv_range = uv_max as f64 - uv_min as f64;
        if !uv_range.is_finite() {
            return None;
        }
        let extra = if uv_range > 1.0 {
            uv_range.log2().ceil().clamp(0.0, 16.0) as u8
        } else {
            0
        };
        base_uv_bits.saturating_add(extra).min(24)
    };
    let packed_uvs = pack_float_vector(&uv_floats, uv_bits, false)?;

    let (packed_normals, packed_normal_signs) = if has_norm {
        let mut n_xy = Vec::with_capacity(vert_count * 2);
        let mut n_signs = Vec::with_capacity(vert_count);
        for &[nx, ny, nz] in &mesh.normals {
            if !nx.is_finite() || !ny.is_finite() || !nz.is_finite() {
                return None;
            }
            let len =
                ((nx as f64) * (nx as f64) + (ny as f64) * (ny as f64) + (nz as f64) * (nz as f64))
                    .sqrt();
            let (ux, uy, uz) = if len.is_finite() && len > 1e-12 {
                (
                    (nx as f64 / len) as f32,
                    (ny as f64 / len) as f32,
                    (nz as f64 / len) as f32,
                )
            } else {
                (0.0, 0.0, 1.0)
            };
            n_xy.push(ux);
            n_xy.push(uy);
            n_signs.push(u32::from(uz >= 0.0));
        }
        (
            pack_float_vector(&n_xy, norm_bits, false)?,
            pack_int_vector(&n_signs),
        )
    } else {
        (pack_float_vector(&[], 0, false)?, pack_int_vector(&[]))
    };

    let (packed_tangents, packed_tangent_signs) = if has_tan {
        let mut t_xy = Vec::with_capacity(vert_count * 2);
        let mut t_signs = Vec::with_capacity(vert_count * 2);
        for &[tx, ty, tz, tw] in &mesh.tangents {
            if !tx.is_finite() || !ty.is_finite() || !tz.is_finite() || !tw.is_finite() {
                return None;
            }
            let len =
                ((tx as f64) * (tx as f64) + (ty as f64) * (ty as f64) + (tz as f64) * (tz as f64))
                    .sqrt();
            let (ux, uy, uz) = if len.is_finite() && len > 1e-12 {
                (
                    (tx as f64 / len) as f32,
                    (ty as f64 / len) as f32,
                    (tz as f64 / len) as f32,
                )
            } else {
                (1.0, 0.0, 0.0)
            };
            t_xy.push(ux);
            t_xy.push(uy);
            t_signs.push(u32::from(uz >= 0.0));
            t_signs.push(u32::from(tw >= 0.0));
        }
        (
            pack_float_vector(&t_xy, norm_bits, false)?,
            pack_int_vector(&t_signs),
        )
    } else {
        (pack_float_vector(&[], 0, false)?, pack_int_vector(&[]))
    };

    let packed_colors = if has_col {
        let mut cols = Vec::with_capacity(vert_count * 4);
        for c in &mesh.colors {
            cols.extend_from_slice(c);
        }
        pack_float_vector(&cols, col_bits, true)?
    } else {
        pack_float_vector(&[], 0, false)?
    };

    let (packed_weights, packed_bone_indices) = if has_skin {
        let (w, bi) = pack_compressed_weights(&mesh.bone_weights)?;
        (pack_int_vector(&w), pack_int_vector(&bi))
    } else {
        (pack_int_vector(&[]), pack_int_vector(&[]))
    };

    let packed_triangles = pack_int_vector(all_indices);

    Some(map(vec![
        ("m_Vertices", packed_verts),
        ("m_UV", packed_uvs),
        ("m_Normals", packed_normals),
        ("m_Tangents", packed_tangents),
        ("m_Weights", packed_weights),
        ("m_NormalSigns", packed_normal_signs),
        ("m_TangentSigns", packed_tangent_signs),
        ("m_FloatColors", packed_colors),
        ("m_BoneIndices", packed_bone_indices),
        ("m_Triangles", packed_triangles),
        ("m_UVInfo", scalar(uv_info)),
    ]))
}

fn serialized_mesh_body_for_bundle(
    model: &ImportedModel,
    mesh: &ModelMesh,
    res_s_internal: &str,
    res_s_buf: &mut Vec<u8>,
) -> Vec<(&'static str, Value)> {
    let vert_count = mesh.positions.len();
    let has_pos = vert_count > 0;
    let has_norm = vert_count > 0 && mesh.normals.len() == vert_count;
    let has_tan = vert_count > 0 && mesh.tangents.len() == vert_count;
    let has_col = vert_count > 0 && mesh.colors.len() == vert_count;
    let mut uv_present = [false; 8];
    for (u, slot) in uv_present.iter_mut().enumerate() {
        *slot = vert_count > 0 && mesh.uvs.get(u).is_some_and(|uv| uv.len() == vert_count);
    }
    let has_skin = vert_count > 0 && mesh.bone_weights.len() == vert_count;

    let channel = |stream: i32, offset: i32, format: i32, dimension: i32| {
        map(vec![
            ("stream", scalar(stream)),
            ("offset", scalar(offset)),
            ("format", scalar(format)),
            ("dimension", scalar(dimension)),
        ])
    };

    let wide = vert_count > u16::MAX as usize
        || mesh
            .submeshes
            .iter()
            .flatten()
            .any(|&idx| idx > u16::MAX as u32);
    let total_indices: usize = mesh.submeshes.iter().map(Vec::len).sum();
    let index_stride = if wide { 4usize } else { 2usize };
    let mut all_indices = Vec::with_capacity(total_indices);
    let mut submeshes_val = Vec::with_capacity(mesh.submeshes.len());
    for indices in &mesh.submeshes {
        let first_byte = all_indices.len() * index_stride;
        let mut min_v = u32::MAX;
        let mut max_v = 0u32;
        let mut bmin = [f32::INFINITY; 3];
        let mut bmax = [f32::NEG_INFINITY; 3];
        let mut any_valid = false;
        let mut any_finite_pos = false;
        for &idx in indices {
            all_indices.push(idx);
            if let Some(&p) = mesh.positions.get(idx as usize) {
                any_valid = true;
                min_v = min_v.min(idx);
                max_v = max_v.max(idx);
                if p[0].is_finite() && p[1].is_finite() && p[2].is_finite() {
                    any_finite_pos = true;
                    for k in 0..3 {
                        bmin[k] = bmin[k].min(p[k]);
                        bmax[k] = bmax[k].max(p[k]);
                    }
                }
            }
        }
        let (first_vertex, sub_vert_count) = if any_valid {
            (min_v, max_v - min_v + 1)
        } else {
            (0, 0)
        };
        let (center, extent) = if any_finite_pos
            && (0..3).all(|k| bmin[k].is_finite() && bmax[k].is_finite() && bmax[k] >= bmin[k])
        {
            (
                [
                    (bmin[0] + bmax[0]) * 0.5,
                    (bmin[1] + bmax[1]) * 0.5,
                    (bmin[2] + bmax[2]) * 0.5,
                ],
                [
                    ((bmax[0] - bmin[0]) * 0.5).max(0.0),
                    ((bmax[1] - bmin[1]) * 0.5).max(0.0),
                    ((bmax[2] - bmin[2]) * 0.5).max(0.0),
                ],
            )
        } else {
            ([0.0; 3], [0.0; 3])
        };
        submeshes_val.push(map(vec![
            ("firstByte", scalar(first_byte)),
            ("indexCount", scalar(indices.len())),
            ("topology", scalar(0)),
            ("baseVertex", scalar(0)),
            ("firstVertex", scalar(first_vertex)),
            ("vertexCount", scalar(sub_vert_count)),
            (
                "localAABB",
                map(vec![("m_Center", vec3(center)), ("m_Extent", vec3(extent))]),
            ),
        ]));
    }

    let compressed_mesh = if model.settings.mesh_compression > 0 {
        try_build_compressed_mesh(
            mesh,
            model.settings.mesh_compression,
            has_norm,
            has_tan,
            has_col,
            &uv_present,
            has_skin,
            &all_indices,
        )
    } else {
        None
    };

    let (
        effective_compression,
        vertex_data_count,
        channels,
        index_bytes,
        stream_offset,
        vert_bytes_len,
    ) = if compressed_mesh.is_some() {
        let empty_channels = (0..14).map(|_| channel(0, 0, 0, 0)).collect();
        (
            model.settings.mesh_compression,
            0usize,
            empty_channels,
            Vec::new(),
            0usize,
            0usize,
        )
    } else {
        let mut stride: i32 = 0;
        let mut channels = Vec::with_capacity(14);
        let mut add_ch = |present: bool, format: i32, dim: i32, bytes: i32| {
            if present {
                let off = stride;
                stride += bytes;
                channels.push(channel(0, off, format, dim));
            } else {
                channels.push(channel(0, 0, 0, 0));
            }
        };
        add_ch(has_pos, 0, 3, 12); // 0: Position (Float32 x3)
        add_ch(has_norm, 0, 3, 12); // 1: Normal (Float32 x3)
        add_ch(has_tan, 0, 4, 16); // 2: Tangent (Float32 x4)
        add_ch(has_col, 2, 4, 4); // 3: Color (UNorm8 x4)
        for &present in &uv_present {
            add_ch(present, 0, 2, 8); // 4..=11: TexCoord0..7 (Float32 x2)
        }
        add_ch(has_skin, 0, 4, 16); // 12: BlendWeight (Float32 x4)
        add_ch(has_skin, 10, 4, 16); // 13: BlendIndices (UInt32 x4)

        let vert_bytes_len = (stride as usize) * vert_count;
        let stream_offset = if vert_bytes_len > 0 {
            while !res_s_buf.len().is_multiple_of(16) {
                res_s_buf.push(0);
            }
            let offset = res_s_buf.len();
            res_s_buf.reserve(vert_bytes_len);
            for v in 0..vert_count {
                if has_pos {
                    for f in mesh.positions[v] {
                        res_s_buf.extend_from_slice(&f.to_le_bytes());
                    }
                }
                if has_norm {
                    for f in mesh.normals[v] {
                        res_s_buf.extend_from_slice(&f.to_le_bytes());
                    }
                }
                if has_tan {
                    for f in mesh.tangents[v] {
                        res_s_buf.extend_from_slice(&f.to_le_bytes());
                    }
                }
                if has_col {
                    for c in mesh.colors[v] {
                        res_s_buf.push((c.clamp(0.0, 1.0) * 255.0).round() as u8);
                    }
                }
                for (u, &present) in uv_present.iter().enumerate() {
                    if present {
                        for f in mesh.uvs[u][v] {
                            res_s_buf.extend_from_slice(&f.to_le_bytes());
                        }
                    }
                }
                if has_skin {
                    let bw = &mesh.bone_weights[v];
                    for f in bw.weights {
                        res_s_buf.extend_from_slice(&f.to_le_bytes());
                    }
                    for b in bw.bones {
                        res_s_buf.extend_from_slice(&(u32::from(b)).to_le_bytes());
                    }
                }
            }
            offset
        } else {
            0
        };

        let mut index_bytes = Vec::with_capacity(all_indices.len() * index_stride);
        for &idx in &all_indices {
            if wide {
                index_bytes.extend_from_slice(&idx.to_le_bytes());
            } else {
                index_bytes.extend_from_slice(&(idx as u16).to_le_bytes());
            }
        }
        (
            0u8,
            vert_count,
            channels,
            index_bytes,
            stream_offset,
            vert_bytes_len,
        )
    };

    let bind_poses_val: Vec<Value> = mesh
        .bind_poses
        .iter()
        .map(|pose| {
            let mut entries = Vec::with_capacity(16);
            for r in 0..4 {
                for c in 0..4 {
                    entries.push((format!("e{r}{c}"), scalar(pose[c * 4 + r])));
                }
            }
            Value::Map(Map::from(entries))
        })
        .collect();

    let mut shape_vertices = Vec::new();
    let mut shape_frames = Vec::new();
    let mut shape_channels = Vec::new();
    let mut shape_weights = Vec::new();
    for bs in &mesh.blend_shapes {
        let frame_start = shape_frames.len();
        for frame in &bs.frames {
            let first_vert = shape_vertices.len();
            let has_normals = frame.normals.len() == vert_count;
            let has_tangents = frame.tangents.len() == vert_count;
            let n = frame.vertices.len().min(vert_count);
            for idx in 0..n {
                let dv = frame.vertices[idx];
                let dn = if has_normals {
                    frame.normals[idx]
                } else {
                    [0.0; 3]
                };
                let dt = if has_tangents {
                    frame.tangents[idx]
                } else {
                    [0.0; 3]
                };
                if dv != [0.0; 3] || dn != [0.0; 3] || dt != [0.0; 3] {
                    shape_vertices.push(map(vec![
                        ("vertex", vec3(dv)),
                        ("normal", vec3(dn)),
                        ("tangent", vec3(dt)),
                        ("index", scalar(idx)),
                    ]));
                }
            }
            shape_frames.push(map(vec![
                ("firstVertex", scalar(first_vert)),
                ("vertexCount", scalar(shape_vertices.len() - first_vert)),
                ("hasNormals", scalar(u8::from(has_normals))),
                ("hasTangents", scalar(u8::from(has_tangents))),
            ]));
            shape_weights.push(scalar(frame.weight));
        }
        shape_channels.push(map(vec![
            ("name", scalar(&bs.name)),
            ("frameIndex", scalar(frame_start)),
            ("frameCount", scalar(bs.frames.len())),
        ]));
    }

    let (aabb_center, aabb_extent) = if vert_count > 0
        && (0..3).all(|k| {
            mesh.bounds_min[k].is_finite()
                && mesh.bounds_max[k].is_finite()
                && mesh.bounds_max[k] >= mesh.bounds_min[k]
        }) {
        (
            [
                (mesh.bounds_min[0] + mesh.bounds_max[0]) * 0.5,
                (mesh.bounds_min[1] + mesh.bounds_max[1]) * 0.5,
                (mesh.bounds_min[2] + mesh.bounds_max[2]) * 0.5,
            ],
            [
                ((mesh.bounds_max[0] - mesh.bounds_min[0]) * 0.5).max(0.0),
                ((mesh.bounds_max[1] - mesh.bounds_min[1]) * 0.5).max(0.0),
                ((mesh.bounds_max[2] - mesh.bounds_min[2]) * 0.5).max(0.0),
            ],
        )
    } else {
        ([0.0; 3], [0.0; 3])
    };

    let mut body = vec![
        ("m_Name", scalar(&mesh.name)),
        ("m_SubMeshes", Value::Seq(submeshes_val)),
        (
            "m_Shapes",
            map(vec![
                ("vertices", Value::Seq(shape_vertices)),
                ("shapes", Value::Seq(shape_frames)),
                ("channels", Value::Seq(shape_channels)),
                ("fullWeights", Value::Seq(shape_weights)),
            ]),
        ),
        ("m_BindPose", Value::Seq(bind_poses_val)),
        ("m_MeshCompression", scalar(effective_compression)),
        ("m_IsReadable", scalar(u8::from(model.settings.is_readable))),
        ("m_IndexFormat", scalar(if wide { 1 } else { 0 })),
        ("m_IndexBuffer", scalar(hex_lower(&index_bytes))),
        (
            "m_VertexData",
            map(vec![
                ("m_VertexCount", scalar(vertex_data_count)),
                ("m_Channels", Value::Seq(channels)),
                ("m_DataSize", scalar(0)),
            ]),
        ),
    ];
    if let Some(cm) = compressed_mesh {
        body.push(("m_CompressedMesh", cm));
    }
    body.extend([
        (
            "m_LocalAABB",
            map(vec![
                ("m_Center", vec3(aabb_center)),
                ("m_Extent", vec3(aabb_extent)),
            ]),
        ),
        ("m_MeshMetrics[0]", scalar(1)),
        ("m_MeshMetrics[1]", scalar(1)),
        (
            "m_StreamData",
            map(vec![
                ("offset", scalar(stream_offset)),
                ("size", scalar(vert_bytes_len)),
                (
                    "path",
                    scalar(if vert_bytes_len > 0 {
                        format!("archive:/{res_s_internal}")
                    } else {
                        String::new()
                    }),
                ),
            ]),
        ),
    ]);
    body
}

#[allow(clippy::too_many_arguments)]
fn documents_inner(
    guid: Guid,
    path: &str,
    model: &ImportedModel,
    db: &AssetDb,
    defer_clips: bool,
    strip_unreferenced_previews: bool,
    mut clip_payloads_out: Option<&mut Vec<Vec<u8>>>,
    mut bundle_stream: Option<(&str, &mut Vec<u8>)>,
    needed_ids: Option<&std::collections::HashSet<i64>>,
) -> Vec<Document> {
    let mut docs = Vec::with_capacity(
        model.materials.len() + model.meshes.len() + model.clips.len() + model.nodes.len() * 2 + 2,
    );
    let guid_text = guid.to_string();
    let settings = &model.settings;
    let mut file_name_index = FileNameIndex::default();

    // Material slots: a remapped Material asset; with the legacy external location, the Material
    // asset the importer made and the material search finds; a sub-asset the managed side builds
    // from the material's description (legacy conversion or the description preprocessors);
    // Unity's Default-Material when the importer makes no materials.
    let mut slot_refs = Vec::with_capacity(model.materials.len());
    for material in &model.materials {
        if let Some(remap) = &material.remap
            && !remap.is_null()
        {
            slot_refs.push(external(remap.file_id, &remap.guid.to_string(), 2));
            continue;
        }
        if settings.material_import == MaterialImportMode::None {
            slot_refs.push(external(DEFAULT_MATERIAL, BUILTIN_EXTRA, 0));
            continue;
        }
        if settings.material_location == MaterialLocation::External {
            if let Some(found) = find_material(
                db,
                &mut file_name_index,
                path,
                &model.name,
                material,
                settings,
            ) {
                slot_refs.push(external(MATERIAL_MAIN, &found.to_string(), 2));
                continue;
            }
            tracing::warn!(
                "{path}: no external material for '{}' (the Editor creates it on import); \
                 using the importer's own",
                material.name
            );
        }
        docs.push(doc(
            MATERIAL,
            material.file_id.id,
            "Material",
            map([
                ("m_Name", scalar(&material.name)),
                ("m_Shader", external(STANDARD_SHADER, BUILTIN_EXTRA, 0)),
                (
                    "m_UnboundMaterialImport",
                    material_import(
                        db,
                        &mut file_name_index,
                        path,
                        settings.material_import,
                        &material.description,
                    ),
                ),
            ]),
        ));
        slot_refs.push(local(material.file_id.id));
    }
    drop(file_name_index);
    let material_ref = |slot: &Option<u32>| match slot {
        Some(i) => slot_refs
            .get(*i as usize)
            .cloned()
            .unwrap_or_else(|| local(0)),
        None => external(DEFAULT_MATERIAL, BUILTIN_EXTRA, 0),
    };

    // Precompute the first SkinnedMeshRenderer per mesh index in O(nodes) instead of O(meshes * nodes),
    // and memoize root-relative node paths across bones.
    let mut first_skin_for_mesh: Vec<Option<usize>> = vec![None; model.meshes.len()];
    for (node_idx, node) in model.nodes.iter().enumerate() {
        if let Some(r) = &node.renderer
            && r.kind == RendererKind::SkinnedMesh
            && let Some(slot) = first_skin_for_mesh.get_mut(r.mesh as usize)
            && slot.is_none()
        {
            *slot = Some(node_idx);
        }
    }
    let mut node_paths: Vec<Option<String>> = Vec::new();
    let mut cached_node_path = |node: u32| -> String {
        let idx = node as usize;
        if idx < model.nodes.len() {
            if node_paths.is_empty() {
                node_paths.resize(model.nodes.len(), None);
            }
            node_paths[idx]
                .get_or_insert_with(|| node_path(model, node))
                .clone()
        } else {
            node_path(model, node)
        }
    };

    for (index, mesh) in model.meshes.iter().enumerate() {
        if needed_ids.is_some_and(|ids| !ids.contains(&mesh.file_id.id)) {
            continue;
        }
        let mut body = if let Some((res_s_internal, res_s_buf)) = bundle_stream.as_mut() {
            serialized_mesh_body_for_bundle(model, mesh, res_s_internal, res_s_buf)
        } else {
            let mut stub = vec![
                ("m_Name", scalar(&mesh.name)),
                ("m_UnboundModel", scalar(&guid_text)),
                ("m_UnboundMesh", scalar(index)),
            ];
            if can_defer_mesh(model, mesh) {
                append_deferred_mesh_meta(&mut stub, mesh);
            }
            stub
        };
        // A skinned mesh names its bones by their paths below the model's root (Unity's
        // bone name hashes): what skins it from an Animator's skeleton once the bones are gone.
        if let Some(skin) =
            first_skin_for_mesh[index].and_then(|node_idx| model.nodes[node_idx].renderer.as_ref())
        {
            body.push((
                "m_UnboundBonePaths",
                Value::Seq(
                    skin.bones
                        .iter()
                        .map(|&b| scalar(cached_node_path(b)))
                        .collect(),
                ),
            ));
            if let Some(root) = skin.root_bone {
                body.push(("m_UnboundRootBonePath", scalar(cached_node_path(root))));
            }
        }
        docs.push(doc(MESH, mesh.file_id.id, "Mesh", map(body)));
    }
    drop(node_paths);

    // A Humanoid model's clips are muscle clips of its avatar: when `avatarSetup == 2`
    // (CopyFromOther) and the clip model carries its own `humanDescription`, Unity builds an
    // ephemeral Avatar from the clip model's own hierarchy and normalized `humanDescription`
    // (at the clip model's own `meshes.globalScale`) without exposing an Avatar sub-asset or
    // adding a root Animator, falling back to `source_avatar` if absent or invalid.
    let human_avatar = (settings.animation_type == 3)
        .then(|| {
            model.avatar.map(|a| local(a.id)).or_else(|| {
                settings
                    .source_avatar
                    .as_ref()
                    .map(|s| external(s.file_id, &s.guid.to_string(), 3))
            })
        })
        .flatten();
    let clip_avatar = (settings.animation_type == 3
        && model.avatar.is_none()
        && model.human_description.is_some())
    .then(|| map(avatar_body(model, false)));
    let referenced_previews: FxHashSet<i64> = if strip_unreferenced_previews {
        model
            .clips
            .iter()
            .filter(|c| !c.preview)
            .filter_map(|c| c.additive_reference.clip)
            .collect()
    } else {
        FxHashSet::default()
    };
    // Cache parsed AvatarMask assets by GUID across clips on this model so shared masks are read
    // and YAML-parsed once while still warning per clip on missing masks.
    let mut mask_cache: FxHashMap<&str, Option<Vec<(String, f32)>>> = FxHashMap::default();
    for (clip_index, clip) in model.clips.iter().enumerate() {
        if needed_ids.is_some_and(|ids| !ids.contains(&clip.file_id.id)) {
            continue;
        }
        if strip_unreferenced_previews
            && clip.preview
            && !referenced_previews.contains(&clip.file_id.id)
        {
            continue;
        }
        let mask: Option<&[(String, f32)]> = match &clip.mask {
            ClipMask::Asset { guid, .. } => {
                let entry = mask_cache
                    .entry(guid.as_str())
                    .or_insert_with(|| try_read_mask_asset(db, guid));
                match entry.as_deref() {
                    Some(elements) => Some(elements),
                    None => {
                        tracing::warn!(
                            "{path}: clip '{}' copies its mask from a missing AvatarMask ({guid}); masking nothing",
                            clip.name
                        );
                        Some(&[])
                    }
                }
            }
            _ => None,
        };
        // A Humanoid clip's asset mask is measured with every transform on
        // (tests/projects/modelclips HumanMaskAsset): warn when it takes out transform curves
        // the clip has.
        if let (Some(listed), Some(m)) = (&clip.human_transforms, mask)
            && human_transforms_kept(listed, Some(m)).len() != listed.len()
        {
            tracing::warn!(
                "{path}: humanoid clip '{}' copies its mask from an AvatarMask that turns off transforms whose curves it has: the curves it keeps are not measured (the asset's transform list is applied as the model's own is)",
                clip.name
            );
        }
        let deferred_index = if let Some(out_clips) = clip_payloads_out.as_deref_mut() {
            let idx = out_clips.len();
            out_clips.push(encode_clip_curves_binary(clip, mask));
            idx
        } else {
            clip_index
        };
        let mut document = if defer_clips {
            clip_document_inner(clip, mask, Some((&guid_text, deferred_index)), false)
        } else {
            clip_document_inner(clip, mask, None, bundle_stream.is_some())
        };
        if let (false, Value::Map(map)) = (clip.legacy, &mut document.body) {
            if let Some(avatar) = &human_avatar {
                map.0
                    .push(("m_UnboundHumanAvatar".to_string(), avatar.clone()));
            }
            if let Some(inline_avatar) = &clip_avatar {
                map.0
                    .push(("m_UnboundClipAvatar".to_string(), inline_avatar.clone()));
            }
        }
        docs.push(document);
    }

    // The model's own Avatar sub-asset (created only when `avatarSetup == 1`, `CreateFromThisModel`,
    // which is also the only Generic/Humanoid case that adds a root Animator). It carries the
    // model's root and transforms in file order, from which the managed side builds the avatar's
    // skeleton; a humanoid one also carries the meta's human description.
    let avatar = if let Some(own) = model.avatar {
        let body = avatar_body(
            model,
            model.settings.auto_generate_avatar_mapping_if_unspecified,
        );
        docs.push(doc(AVATAR, own.id, "Avatar", map(body)));
        local(own.id)
    } else {
        local(0)
    };

    for (index, node) in model.nodes.iter().enumerate() {
        let mut components = vec![local(node.transform.id)];
        let go = node.game_object.id;
        if let Some(renderer) = &node.renderer {
            let mesh_id = model
                .meshes
                .get(renderer.mesh as usize)
                .map_or(0, |m| m.file_id.id);
            let materials = Value::Seq(renderer.materials.iter().map(&material_ref).collect());
            match renderer.kind {
                RendererKind::Mesh => {
                    if let Some(filter) = renderer.filter {
                        components.push(local(filter.id));
                        docs.push(doc(
                            MESH_FILTER,
                            filter.id,
                            "MeshFilter",
                            map(vec![
                                ("m_GameObject", local(go)),
                                ("m_Mesh", local(mesh_id)),
                            ]),
                        ));
                    }
                    components.push(local(renderer.renderer.id));
                    docs.push(doc(
                        MESH_RENDERER,
                        renderer.renderer.id,
                        "MeshRenderer",
                        map(vec![
                            ("m_GameObject", local(go)),
                            ("m_Enabled", scalar(1)),
                            ("m_CastShadows", scalar(1)),
                            ("m_ReceiveShadows", scalar(1)),
                            ("m_Materials", materials),
                        ]),
                    ));
                    if let Some(collider) = renderer.collider {
                        components.push(local(collider.id));
                        docs.push(doc(
                            MESH_COLLIDER,
                            collider.id,
                            "MeshCollider",
                            map(vec![
                                ("m_GameObject", local(go)),
                                ("m_Enabled", scalar(1)),
                                ("m_IsTrigger", scalar(0)),
                                ("m_Convex", scalar(0)),
                                ("m_Mesh", local(mesh_id)),
                            ]),
                        ));
                    }
                }
                RendererKind::SkinnedMesh => {
                    components.push(local(renderer.renderer.id));
                    let bones = renderer
                        .bones
                        .iter()
                        .map(|b| local(model.nodes.get(*b as usize).map_or(0, |n| n.transform.id)))
                        .collect();
                    let root = renderer
                        .root_bone
                        .and_then(|b| model.nodes.get(b as usize))
                        .map_or(0, |n| n.transform.id);
                    // The importer's local bounds (Update When Offscreen off).
                    let aabb = renderer.local_bounds.map(|(centre, extent)| {
                        map(vec![("m_Center", vec3(centre)), ("m_Extent", vec3(extent))])
                    });
                    docs.push(doc(
                        SKINNED_MESH_RENDERER,
                        renderer.renderer.id,
                        "SkinnedMeshRenderer",
                        map(aabb.map(|aabb| ("m_AABB", aabb)).into_iter().chain([
                            ("m_GameObject", local(go)),
                            ("m_Enabled", scalar(1)),
                            ("m_CastShadows", scalar(1)),
                            ("m_ReceiveShadows", scalar(1)),
                            ("m_Materials", materials),
                            ("m_Mesh", local(mesh_id)),
                            ("m_Bones", Value::Seq(bones)),
                            ("m_RootBone", local(root)),
                            (
                                "m_UpdateWhenOffscreen",
                                scalar(i32::from(renderer.update_when_offscreen)),
                            ),
                            (
                                "m_BlendShapeWeights",
                                Value::Seq(
                                    renderer
                                        .blend_shape_weights
                                        .iter()
                                        .map(|w| scalar(w))
                                        .collect(),
                                ),
                            ),
                        ])),
                    ));
                }
            }
        }
        if let Some(camera) = &node.camera {
            components.push(local(camera.file_id.id));
            docs.push(doc(
                CAMERA,
                camera.file_id.id,
                "Camera",
                map(vec![
                    ("m_GameObject", local(go)),
                    ("m_Enabled", scalar(1)),
                    ("m_ClearFlags", scalar(1)),
                    (
                        "m_projectionMatrixMode",
                        scalar(if camera.use_physical_properties { 2 } else { 1 }),
                    ),
                    ("m_GateFitMode", scalar(camera.gate_fit)),
                    ("m_FocalLength", scalar(camera.focal_length)),
                    ("m_SensorSize", vec2(camera.sensor_size)),
                    ("m_LensShift", vec2(camera.lens_shift)),
                    ("m_FocusDistance", scalar(camera.focus_distance)),
                    ("near clip plane", scalar(camera.near_clip_plane)),
                    ("far clip plane", scalar(camera.far_clip_plane)),
                    ("field of view", scalar(camera.field_of_view)),
                    ("orthographic", scalar(i32::from(camera.orthographic))),
                    ("orthographic size", scalar(camera.orthographic_size)),
                ]),
            ));
        }
        if let Some(light) = &node.light {
            components.push(local(light.file_id.id));
            docs.push(doc(
                LIGHT,
                light.file_id.id,
                "Light",
                map(vec![
                    ("m_GameObject", local(go)),
                    ("m_Enabled", scalar(1)),
                    ("m_Type", scalar(light.light_type)),
                    ("m_Color", color(light.color)),
                    ("m_Intensity", scalar(light.intensity)),
                    ("m_Range", scalar(light.range)),
                    ("m_SpotAngle", scalar(light.spot_angle)),
                    ("m_Shadows", map(vec![("m_Type", scalar(light.shadows))])),
                ]),
            ));
        }
        if index == 0
            && let Some(animator) = model.animator
        {
            components.push(local(animator.id));
            docs.push(if model.settings.animation_type == 1 {
                doc(
                    ANIMATION,
                    animator.id,
                    "Animation",
                    map(vec![
                        ("m_GameObject", local(go)),
                        ("m_Enabled", scalar(1)),
                        (
                            "m_Animation",
                            local(
                                model
                                    .clips
                                    .iter()
                                    .find(|c| !c.preview)
                                    .map_or(0, |c| c.file_id.id),
                            ),
                        ),
                        (
                            "m_Animations",
                            Value::Seq(
                                model
                                    .clips
                                    .iter()
                                    .filter(|c| !c.preview)
                                    .map(|c| local(c.file_id.id))
                                    .collect(),
                            ),
                        ),
                        ("m_PlayAutomatically", scalar(1)),
                    ]),
                )
            } else {
                let mut body = vec![
                    ("m_GameObject", local(go)),
                    ("m_Enabled", scalar(1)),
                    ("m_Avatar", avatar.clone()),
                    ("m_Controller", local(0)),
                    // The importer applies root motion for humanoid avatars (measured:
                    // tests/projects/humanoid, the model moves with its clip).
                    (
                        "m_ApplyRootMotion",
                        scalar(
                            (model.avatar.is_some() && model.human_description.is_some()) as i32,
                        ),
                    ),
                ];
                // Models containing a SkinnedMeshRenderer default to CullUpdateTransforms (1),
                // matching the Unity 6000.0.71f1 Editor (tests/projects/humanmotionavatar).
                if model.nodes.iter().any(|n| {
                    n.renderer
                        .as_ref()
                        .is_some_and(|r| r.kind == RendererKind::SkinnedMesh)
                }) {
                    body.push(("m_CullingMode", scalar(1)));
                }
                // Optimize Game Objects: the importer optimizes the hierarchy with the extra
                // exposed paths; the managed side does it when the prefab is loaded.
                if model.settings.optimize_game_objects {
                    body.push(("m_UnboundOptimizeGameObjects", scalar(1)));
                    body.push((
                        "m_UnboundExtraExposedTransformPaths",
                        Value::Seq(
                            model
                                .settings
                                .extra_exposed_transform_paths
                                .iter()
                                .map(scalar)
                                .collect(),
                        ),
                    ));
                }
                doc(ANIMATOR, animator.id, "Animator", map(body))
            });
        }
        if index == 0
            && let Some(group) = &model.lod_group
        {
            components.push(local(group.file_id.id));
            let renderer_of = |node: u32| {
                model
                    .nodes
                    .get(node as usize)
                    .and_then(|n| n.renderer.as_ref())
                    .map_or(0, |r| r.renderer.id)
            };
            let lods = group
                .lods
                .iter()
                .map(|lod| {
                    map(vec![
                        ("screenRelativeHeight", scalar(lod.screen_relative_height)),
                        ("fadeTransitionWidth", scalar(0)),
                        (
                            "renderers",
                            Value::Seq(
                                lod.renderers
                                    .iter()
                                    .map(|&n| map(vec![("renderer", local(renderer_of(n)))]))
                                    .collect(),
                            ),
                        ),
                    ])
                })
                .collect();
            docs.push(doc(
                LOD_GROUP,
                group.file_id.id,
                "LODGroup",
                map(vec![
                    ("m_GameObject", local(go)),
                    ("m_Enabled", scalar(1)),
                    ("m_LocalReferencePoint", vec3(group.local_reference_point)),
                    ("m_Size", scalar(group.size)),
                    ("m_FadeMode", scalar(0)),
                    ("m_AnimateCrossFading", scalar(0)),
                    ("m_LastLODIsBillboard", scalar(0)),
                    ("m_LODs", Value::Seq(lods)),
                ]),
            ));
        }
        docs.push(doc(
            GAME_OBJECT,
            go,
            "GameObject",
            map(vec![
                (
                    "m_Component",
                    Value::Seq(
                        components
                            .into_iter()
                            .map(|c| map(vec![("component", c)]))
                            .collect(),
                    ),
                ),
                ("m_Layer", scalar(0)),
                ("m_Name", scalar(&node.name)),
                ("m_TagString", scalar("Untagged")),
                ("m_IsActive", scalar(1)),
            ]),
        ));
        let children = node
            .children
            .iter()
            .map(|c| local(model.nodes.get(*c as usize).map_or(0, |n| n.transform.id)))
            .collect();
        let father = node
            .parent
            .and_then(|p| model.nodes.get(p as usize))
            .map_or(0, |n| n.transform.id);
        docs.push(doc(
            TRANSFORM,
            node.transform.id,
            "Transform",
            map(vec![
                ("m_GameObject", local(go)),
                ("m_LocalRotation", quat(node.rotation)),
                ("m_LocalPosition", vec3(node.position)),
                ("m_LocalScale", vec3(node.scale)),
                ("m_Children", Value::Seq(children)),
                ("m_Father", local(father)),
            ]),
        ));
    }
    docs
}

/// A node's path below the model's root: its ancestors' names joined by `/` (empty for the root).
fn node_path(model: &ImportedModel, node: u32) -> String {
    let mut names = Vec::new();
    let mut at = model.nodes.get(node as usize);
    while let Some(n) = at {
        let Some(parent) = n.parent else { break };
        names.push(n.name.as_str());
        at = model.nodes.get(parent as usize);
    }
    names.reverse();
    names.join("/")
}

/// Lazy case-insensitive file-name index over [`AssetDb`] preserving exact lex-smallest path
/// tie-breaking, built at most once per model import only when fallback filename search runs.
#[derive(Default)]
struct FileNameIndex<'a> {
    by_lower_name: Option<FxHashMap<String, (&'a str, Guid)>>,
}

impl<'a> FileNameIndex<'a> {
    fn get(&mut self, db: &'a AssetDb, name: &str) -> Option<Guid> {
        let map = self.by_lower_name.get_or_insert_with(|| {
            let mut m: FxHashMap<String, (&'a str, Guid)> = FxHashMap::default();
            for a in db.iter() {
                if a.is_folder {
                    continue;
                }
                let Some(file_name) = a.path.rsplit('/').next() else {
                    continue;
                };
                let key = file_name.to_ascii_lowercase();
                m.entry(key)
                    .and_modify(|existing| {
                        if a.path.as_str() < existing.0 {
                            *existing = (a.path.as_str(), a.guid);
                        }
                    })
                    .or_insert((a.path.as_str(), a.guid));
            }
            m
        });
        map.get(&name.to_ascii_lowercase()).map(|&(_, guid)| guid)
    }
}

/// What the managed side needs to make a model's material: the importer (`legacy` or
/// `description`), the model's path, and the description with each texture's asset found.
fn material_import<'a>(
    db: &'a AssetDb,
    file_name_index: &mut FileNameIndex<'a>,
    model_path: &str,
    mode: MaterialImportMode,
    description: &MaterialDescription,
) -> Value {
    let named = |entries: Vec<(String, Value)>| Value::Map(Map::from(entries));
    let xy = |v: [f32; 2]| map([("x", scalar(v[0])), ("y", scalar(v[1]))]);
    let textures = description
        .textures
        .iter()
        .map(|t| {
            let texture = find_texture(db, file_name_index, model_path, &t.relative_path, &t.path)
                .map_or_else(|| local(0), |g| external(TEXTURE_MAIN, &g.to_string(), 3));
            (
                t.property.clone(),
                map([
                    ("path", scalar(&t.path)),
                    ("relativePath", scalar(&t.relative_path)),
                    ("texture", texture),
                    ("offset", xy(t.offset)),
                    ("scale", xy(t.scale)),
                ]),
            )
        })
        .collect();
    map([
        (
            "importer",
            scalar(match mode {
                MaterialImportMode::Legacy => "legacy",
                _ => "description",
            }),
        ),
        ("assetPath", scalar(model_path)),
        (
            "floats",
            named(
                description
                    .floats
                    .iter()
                    .map(|(n, v)| (n.clone(), scalar(v)))
                    .collect(),
            ),
        ),
        (
            "vectors",
            named(
                description
                    .vectors
                    .iter()
                    .map(|(n, v)| (n.clone(), quat(*v)))
                    .collect(),
            ),
        ),
        (
            "strings",
            named(
                description
                    .strings
                    .iter()
                    .map(|(n, v)| (n.clone(), scalar(v)))
                    .collect(),
            ),
        ),
        ("textures", named(textures)),
    ])
}

/// The folder of an asset path (`Assets/A/b.fbx` → `Assets/A`).
fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// `relative` resolved against `dir`, with `.` and `..` segments applied.
fn join(dir: &str, relative: &str) -> String {
    let mut parts: Vec<&str> = if dir.is_empty() {
        Vec::new()
    } else {
        dir.split('/').collect()
    };
    for part in relative.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

/// The folders from `dir` up to the root of its asset tree (`Assets` or `Packages/<name>`).
fn up_from(dir: &str) -> Vec<&str> {
    let top = if dir.starts_with("Packages/") { 2 } else { 1 };
    let mut out = Vec::new();
    let mut current = dir;
    loop {
        out.push(current);
        if current.split('/').count() <= top {
            break;
        }
        match current.rsplit_once('/') {
            Some((parent, _)) => current = parent,
            None => break,
        }
    }
    out
}

/// The texture asset a model's material names, found as the Editor's model importer finds it: at
/// the path relative to the model, in the model's folder or its `Textures` folder, in the
/// `Textures` folder of each folder above, then by file name anywhere in the project (measured:
/// tests/projects/modelimport). An embedded texture is not extracted: unless such a file exists
/// in the project, the slot stays empty, as in the Editor.
fn find_texture<'a>(
    db: &'a AssetDb,
    file_name_index: &mut FileNameIndex<'a>,
    model_path: &str,
    relative: &str,
    path: &str,
) -> Option<Guid> {
    let dir = folder(model_path);
    let is_file = |p: &str| db.by_path(p).filter(|a| !a.is_folder).map(|a| a.guid);
    for candidate in [relative, path] {
        if !candidate.is_empty() && !candidate.starts_with('/') && !candidate.contains(':') {
            if let Some(found) = is_file(&join(dir, candidate)) {
                return Some(found);
            }
        }
    }
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .or_else(|| relative.rsplit(['/', '\\']).next())?;
    if name.is_empty() {
        return None;
    }
    if let Some(found) = is_file(&format!("{dir}/{name}")) {
        return Some(found);
    }
    for folder in up_from(dir) {
        if let Some(found) = is_file(&format!("{folder}/Textures/{name}")) {
            return Some(found);
        }
    }
    file_name_index.get(db, name)
}

/// The Material asset the legacy importer made for a material with the external location, found
/// by `materialName` and `materialSearch` (measured: tests/projects/modelimport): named after the
/// diffuse texture, the material, or the model and the material (`<model>-<material>`), looked up
/// in the `Materials` folder next to the model, in those of the folders above it, or anywhere.
fn find_material<'a>(
    db: &'a AssetDb,
    file_name_index: &mut FileNameIndex<'a>,
    model_path: &str,
    model_name: &str,
    material: &ModelMaterial,
    settings: &unbound_assets::model::ModelSettings,
) -> Option<Guid> {
    let texture = material
        .description
        .texture("DiffuseColor")
        .and_then(|t| {
            let file = t.path.rsplit(['/', '\\']).next()?;
            Some(
                file.rsplit_once('.')
                    .map_or(file, |(stem, _)| stem)
                    .to_string(),
            )
        })
        .filter(|n| !n.is_empty());
    let by_model = format!("{model_name}-{}", material.name);
    let name = match settings.material_name {
        0 => texture.unwrap_or_else(|| material.name.clone()),
        2 => by_model,
        3 => texture.unwrap_or(by_model),
        _ => material.name.clone(),
    };
    let file = format!("{name}.mat");
    let dir = folder(model_path);
    let is_file = |p: &str| db.by_path(p).filter(|a| !a.is_folder).map(|a| a.guid);
    if settings.material_search == 0 {
        return is_file(&format!("{dir}/Materials/{file}"));
    }
    for folder in up_from(dir) {
        if let Some(found) = is_file(&format!("{folder}/Materials/{file}")) {
            return Some(found);
        }
    }
    if settings.material_search == 2 {
        return file_name_index.get(db, &file);
    }
    None
}

fn try_read_mask_asset(db: &AssetDb, guid: &str) -> Option<Vec<(String, f32)>> {
    let asset = db.by_guid(Guid::parse(guid)?)?;
    let text = std::fs::read_to_string(&asset.file).ok()?;
    let docs = unbound_yaml::parse_documents(&text).ok()?;
    let mask = docs.iter().find(|d| d.type_name == "AvatarMask")?;
    Some(
        mask.body
            .get("m_Elements")
            .and_then(Value::as_seq)
            .unwrap_or_default()
            .iter()
            .map(|e| {
                (
                    e.get("m_Path")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    e.get("m_Weight").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                )
            })
            .collect(),
    )
}

/// The transform list of the AvatarMask a clip copies its mask from (`maskSource`). The Editor
/// reads the asset when it imports, not the copy in the clip's `transformMask`. A missing or
/// unreadable mask keeps every curve, with a warning.
fn mask_asset(db: &AssetDb, model: &str, clip: &str, guid: &str, warn: bool) -> Vec<(String, f32)> {
    try_read_mask_asset(db, guid).unwrap_or_else(|| {
        if warn {
            tracing::warn!("{model}: clip '{clip}' copies its mask from a missing AvatarMask ({guid}); masking nothing");
        }
        Vec::new()
    })
}

/// Magic bytes of the binary model animation clip curve payload (`UMC1`).
pub const CLIP_CURVES_MAGIC: &[u8; 4] = b"UMC1";

const CLIP_CURVE_KIND_POSITION: u8 = 0;
const CLIP_CURVE_KIND_ROTATION: u8 = 1;
const CLIP_CURVE_KIND_SCALE: u8 = 2;
const CLIP_CURVE_KIND_FLOAT: u8 = 3;
const CLIP_CURVE_KIND_PARAMETER: u8 = 4;

fn clip_keeps_node(clip: &ModelClip, mask: Option<&[(String, f32)]>, path: &str) -> bool {
    clip.human_transforms.is_some() || mask.is_none_or(|m| mask_keeps(m, path))
}

/// Encodes a model clip's curves into the compact `UMC1` binary buffer consumed by managed
/// `AnimationClip` hydration (identical filtering, curve ordering, and tangents to [`clip_document`]).
pub fn encode_clip_curves_binary(clip: &ModelClip, mask: Option<&[(String, f32)]>) -> Vec<u8> {
    let mut curve_count: u32 = 0;
    let mut estimated_bytes: usize = 8;
    for node in &clip.curves {
        if !clip_keeps_node(clip, mask, &node.path) {
            continue;
        }
        if !node.positions.is_empty() {
            curve_count += 1;
            estimated_bytes += 9 + node.path.len() + node.positions.len() * 40;
        }
        if !node.rotations.is_empty() {
            curve_count += 1;
            estimated_bytes += 9 + node.path.len() + node.rotations.len() * 52;
        }
        if !node.scales.is_empty() {
            curve_count += 1;
            estimated_bytes += 9 + node.path.len() + node.scales.len() * 40;
        }
    }
    for f in &clip.floats {
        curve_count += 1;
        estimated_bytes += 17 + f.path.len() + f.attribute.len() + f.keys.len() * 16;
    }
    for p in &clip.parameters {
        curve_count += 1;
        estimated_bytes += 25 + p.name.len() + p.keys.len() * 32;
    }

    let mut out = Vec::with_capacity(estimated_bytes);
    out.extend_from_slice(CLIP_CURVES_MAGIC);
    out.extend_from_slice(&curve_count.to_le_bytes());

    fn write_str(out: &mut Vec<u8>, s: &str) {
        let bytes = s.as_bytes();
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
    }
    fn write_vec_curve<const N: usize>(
        out: &mut Vec<u8>,
        kind: u8,
        path: &str,
        keys: &[Key<N>],
        slopes: curves::Slopes<N>,
    ) {
        out.push(kind);
        write_str(out, path);
        out.extend_from_slice(&(keys.len() as u32).to_le_bytes());
        for (key, (incoming, outgoing)) in keys.iter().zip(slopes) {
            out.extend_from_slice(&key.time.to_le_bytes());
            for v in key.value {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for s in incoming {
                out.extend_from_slice(&s.to_le_bytes());
            }
            for s in outgoing {
                out.extend_from_slice(&s.to_le_bytes());
            }
        }
    }

    // Preserve exact ClipReader.Read ordering: positions, rotations, scales, floats, parameters.
    for node in &clip.curves {
        if !clip_keeps_node(clip, mask, &node.path) || node.positions.is_empty() {
            continue;
        }
        write_vec_curve(
            &mut out,
            CLIP_CURVE_KIND_POSITION,
            &node.path,
            &node.positions,
            node.positions_slopes(),
        );
    }
    for node in &clip.curves {
        if !clip_keeps_node(clip, mask, &node.path) || node.rotations.is_empty() {
            continue;
        }
        let (keys, slopes) = node.rotation_track(clip.smooth);
        write_vec_curve(
            &mut out,
            CLIP_CURVE_KIND_ROTATION,
            &node.path,
            &keys,
            slopes,
        );
    }
    for node in &clip.curves {
        if !clip_keeps_node(clip, mask, &node.path) || node.scales.is_empty() {
            continue;
        }
        write_vec_curve(
            &mut out,
            CLIP_CURVE_KIND_SCALE,
            &node.path,
            &node.scales,
            node.scales_slopes(clip.smooth),
        );
    }
    for f in &clip.floats {
        out.push(CLIP_CURVE_KIND_FLOAT);
        write_str(&mut out, &f.path);
        write_str(&mut out, &f.attribute);
        out.extend_from_slice(&f.class_id.to_le_bytes());
        out.extend_from_slice(&(f.keys.len() as u32).to_le_bytes());
        for (key, (incoming, outgoing)) in f.keys.iter().zip(f.key_slopes()) {
            out.extend_from_slice(&key.time.to_le_bytes());
            out.extend_from_slice(&key.value[0].to_le_bytes());
            out.extend_from_slice(&incoming[0].to_le_bytes());
            out.extend_from_slice(&outgoing[0].to_le_bytes());
        }
    }
    for p in &clip.parameters {
        out.push(CLIP_CURVE_KIND_PARAMETER);
        write_str(&mut out, "");
        write_str(&mut out, &p.name);
        out.extend_from_slice(&ANIMATOR.to_le_bytes());
        out.extend_from_slice(&p.pre_infinity.to_le_bytes());
        out.extend_from_slice(&p.post_infinity.to_le_bytes());
        out.extend_from_slice(&(p.keys.len() as u32).to_le_bytes());
        for k in &p.keys {
            out.extend_from_slice(&k.time.to_le_bytes());
            out.extend_from_slice(&k.value.to_le_bytes());
            out.extend_from_slice(&k.in_slope.to_le_bytes());
            out.extend_from_slice(&k.out_slope.to_le_bytes());
            out.extend_from_slice(&k.tangent_mode.to_le_bytes());
            out.extend_from_slice(&k.weighted_mode.to_le_bytes());
            out.extend_from_slice(&k.in_weight.to_le_bytes());
            out.extend_from_slice(&k.out_weight.to_le_bytes());
        }
    }
    out
}

/// Encodes one clip of `model` for the binary `model-clip-curves` bridge.
pub fn model_clip_curves_binary(
    model: &ImportedModel,
    clip_index: usize,
    path: &str,
    db: &AssetDb,
) -> anyhow::Result<Vec<u8>> {
    let clip = model
        .clips
        .get(clip_index)
        .ok_or_else(|| anyhow::anyhow!("no such clip {clip_index}"))?;
    let mask = match &clip.mask {
        ClipMask::Asset { guid, .. } if clip.human_transforms.is_none() => {
            Some(mask_asset(db, path, &clip.name, guid, false))
        }
        _ => None,
    };
    Ok(encode_clip_curves_binary(clip, mask.as_deref()))
}

/// A clip as Unity serializes an AnimationClip, so the managed clip reader takes it as it is:
/// position, rotation and scale curves per node path, with slopes from the neighbouring keys;
/// curves of transforms an asset `mask` leaves out are not there. A Humanoid clip keeps every
/// node's curves for its conversion, and the mask applies to the paths it lists as kept.
fn avatar_body(model: &ImportedModel, auto_generate: bool) -> Vec<(&'static str, Value)> {
    let mut body = vec![
        ("m_Name", scalar(format!("{}Avatar", model.name))),
        (
            "m_UnboundRoot",
            local(model.nodes.first().map_or(0, |n| n.game_object.id)),
        ),
        (
            "m_UnboundSkeletonOrder",
            Value::Seq(
                model
                    .file_order
                    .iter()
                    .filter_map(|&i| model.nodes.get(i as usize))
                    .map(|n| local(n.transform.id))
                    .collect(),
            ),
        ),
    ];
    if let Some(human) = &model.human_description {
        body.push(("m_UnboundHumanDescription", human.clone()));
        body.push((
            "m_UnboundAutoGenerateAvatarMapping",
            scalar(i32::from(auto_generate)),
        ));
    }
    body
}

fn collapse_exact_constant_curve<'a, const N: usize>(
    keys: &'a [Key<N>],
    slopes: curves::Slopes<N>,
) -> (std::borrow::Cow<'a, [Key<N>]>, curves::Slopes<N>) {
    if keys.len() < 3 || slopes.len() != keys.len() {
        return (std::borrow::Cow::Borrowed(keys), slopes);
    }
    let first = keys[0].value;
    let zero = [0.0f32; N];
    let is_exact_constant = keys.iter().all(|k| k.value == first)
        && slopes
            .iter()
            .all(|(in_s, out_s)| *in_s == zero && *out_s == zero);
    if is_exact_constant {
        (
            std::borrow::Cow::Owned(vec![
                keys[0],
                Key {
                    time: keys[keys.len() - 1].time,
                    value: first,
                },
            ]),
            vec![(zero, zero); 2],
        )
    } else {
        (std::borrow::Cow::Borrowed(keys), slopes)
    }
}

fn clip_document_inner(
    clip: &ModelClip,
    mask: Option<&[(String, f32)]>,
    deferred: Option<(&str, usize)>,
    for_bundle: bool,
) -> Document {
    fn axes<const N: usize>(names: &[&'static str; N], v: [f32; N]) -> Value {
        // A float curve's values are plain numbers.
        if N == 1 && names[0].is_empty() {
            return scalar(v[0]);
        }
        map(names.iter().zip(v).map(|(n, x)| (*n, scalar(x))))
    }
    fn curve<const N: usize>(
        path: &str,
        keys: &[Key<N>],
        slopes: curves::Slopes<N>,
        names: &[&'static str; N],
        compact_unweighted: bool,
    ) -> Value {
        let third = [1.0 / 3.0; N];
        let frames = keys
            .iter()
            .zip(slopes)
            .map(|(key, (incoming, outgoing))| {
                if compact_unweighted {
                    // Unweighted imported keyframes carry default `tangentMode = 0`,
                    // `weightedMode = 0`, and `inWeight = outWeight = 1/3`, which the runtime
                    // reader defaults identically when omitted.
                    map(vec![
                        ("time", scalar(key.time)),
                        ("value", axes(names, key.value)),
                        ("inSlope", axes(names, incoming)),
                        ("outSlope", axes(names, outgoing)),
                    ])
                } else {
                    map(vec![
                        ("serializedVersion", scalar(3)),
                        ("time", scalar(key.time)),
                        ("value", axes(names, key.value)),
                        ("inSlope", axes(names, incoming)),
                        ("outSlope", axes(names, outgoing)),
                        ("tangentMode", scalar(0)),
                        ("weightedMode", scalar(0)),
                        ("inWeight", axes(names, third)),
                        ("outWeight", axes(names, third)),
                    ])
                }
            })
            .collect();
        map(vec![
            (
                "curve",
                map(vec![
                    ("serializedVersion", scalar(2)),
                    ("m_Curve", Value::Seq(frames)),
                    ("m_PreInfinity", scalar(2)),
                    ("m_PostInfinity", scalar(2)),
                    ("m_RotationOrder", scalar(4)),
                ]),
            ),
            ("path", scalar(path)),
        ])
    }
    const XYZ: [&str; 3] = ["x", "y", "z"];
    const XYZW: [&str; 4] = ["x", "y", "z", "w"];
    let mut positions = Vec::new();
    let mut rotations = Vec::new();
    let mut scales = Vec::new();
    // A Humanoid clip's nodes all stay for the conversion; its mask picks, among the paths the
    // importer lists, the transforms whose curves the converted clip keeps, and
    // `human_transform_channels` keeps only their animated channels.
    let kept_human_paths: Option<Vec<String>> = clip
        .human_transforms
        .as_ref()
        .map(|paths| human_transforms_kept(paths, mask));
    let human_transforms: Option<Vec<Value>> = kept_human_paths
        .as_ref()
        .map(|paths| paths.iter().map(|path| scalar(path.as_str())).collect());
    let human_transform_channels: Option<Vec<Value>> = kept_human_paths.as_ref().map(|paths| {
        if clip.human_transform_channels.len() > 8 {
            let mut lookup: FxHashMap<&str, u8> = FxHashMap::with_capacity_and_hasher(
                clip.human_transform_channels.len(),
                Default::default(),
            );
            for (p, bits) in &clip.human_transform_channels {
                lookup.entry(p.as_str()).or_insert(*bits);
            }
            paths
                .iter()
                .map(|path| scalar(lookup.get(path.as_str()).copied().unwrap_or(7) as i32))
                .collect()
        } else {
            paths
                .iter()
                .map(|path| {
                    let bits = clip
                        .human_transform_channels
                        .iter()
                        .find(|(p, _)| p == path)
                        .map_or(7, |&(_, bits)| bits);
                    scalar(bits as i32)
                })
                .collect()
        }
    });
    let (rotations, positions, scales, floats, deferred_meta) =
        if let Some((model_guid, clip_index)) = deferred {
            let mut has_any_curve = !clip.floats.is_empty() || !clip.parameters.is_empty();
            let mut has_root_transform = clip.floats.iter().any(|f| {
                f.path.is_empty()
                    && f.class_id == TRANSFORM
                    && (f.attribute.starts_with("m_LocalPosition")
                        || f.attribute.starts_with("m_LocalRotation")
                        || f.attribute.starts_with("localEulerAngles")
                        || f.attribute.starts_with("m_LocalEulerAngles"))
            });
            let mut has_keys_after_start = clip
                .floats
                .iter()
                .any(|f| f.keys.iter().any(|k| k.time > 0.0))
                || clip
                    .parameters
                    .iter()
                    .any(|p| p.keys.iter().any(|k| k.time > 0.0));
            for node in &clip.curves {
                if !clip_keeps_node(clip, mask, &node.path) {
                    continue;
                }
                let has_pos = !node.positions.is_empty();
                let has_rot = !node.rotations.is_empty();
                let has_scale = !node.scales.is_empty();
                if has_pos || has_rot || has_scale {
                    has_any_curve = true;
                }
                if node.path.is_empty() && (has_pos || has_rot) {
                    has_root_transform = true;
                }
                if !has_keys_after_start
                    && (node.positions.iter().any(|k| k.time > 0.0)
                        || node.rotations.iter().any(|k| k.time > 0.0)
                        || node.scales.iter().any(|k| k.time > 0.0))
                {
                    has_keys_after_start = true;
                }
            }
            let has_parameter_curves = !clip.parameters.is_empty()
                || clip
                    .floats
                    .iter()
                    .any(|f| f.path.is_empty() && f.class_id == ANIMATOR);
            (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Some((
                    model_guid,
                    clip_index,
                    !has_any_curve,
                    has_keys_after_start,
                    has_root_transform,
                    has_parameter_curves,
                )),
            )
        } else {
            // Humanoid model clips retain dense per-frame transform curves at import time so
            // muscle retargeting runs on smooth source transforms. When serializing directly into
            // a player AssetBundle, reduce redundant constant/collinear transform keys using
            // tight tolerances (or lossless constant-curve collapse when compression is Off) so
            // muscle retargeting evaluates identically without multi-megabyte dense keyframe arrays.
            let reduce_human_bundle = for_bundle && clip.human_transforms.is_some();
            let step = if clip.sample_rate > 0.0 {
                1.0 / clip.sample_rate
            } else {
                1.0 / 30.0
            };
            let human_tols = clip
                .human_key_reduction
                .filter(|&err| err.is_finite() && err > 0.0)
                .map(|err| {
                    let pos_tol = err.clamp(1e-5, 0.005);
                    let rot_tol = (err * 100.0).clamp(0.05, 0.5);
                    (pos_tol, rot_tol)
                });

            for node in &clip.curves {
                if !clip_keeps_node(clip, mask, &node.path) {
                    continue;
                }
                if !node.positions.is_empty() {
                    let slopes = node.positions_slopes();
                    let (keys, slopes) = if reduce_human_bundle {
                        if let Some((pos_tol, _)) = human_tols {
                            let (rk, rs) = curves::reduce(
                                &node.positions,
                                &slopes,
                                step,
                                curves::vector_within(pos_tol),
                            );
                            (std::borrow::Cow::Owned(rk), rs)
                        } else {
                            collapse_exact_constant_curve(&node.positions, slopes)
                        }
                    } else {
                        (
                            std::borrow::Cow::Borrowed(node.positions.as_slice()),
                            slopes,
                        )
                    };
                    positions.push(curve(&node.path, &keys, slopes, &XYZ, for_bundle));
                }
                if !node.rotations.is_empty() {
                    let (keys, slopes) = node.rotation_track(clip.smooth);
                    let (keys, slopes) = if reduce_human_bundle {
                        if let Some((_, rot_tol)) = human_tols {
                            let (rk, rs) = curves::reduce(
                                &keys,
                                &slopes,
                                step,
                                curves::rotation_within(rot_tol),
                            );
                            (std::borrow::Cow::Owned(rk), rs)
                        } else {
                            collapse_exact_constant_curve(&keys, slopes)
                        }
                    } else {
                        (std::borrow::Cow::Borrowed(keys.as_slice()), slopes)
                    };
                    rotations.push(curve(&node.path, &keys, slopes, &XYZW, for_bundle));
                }
                if !node.scales.is_empty() {
                    let slopes = node.scales_slopes(clip.smooth);
                    let (keys, slopes) = if reduce_human_bundle {
                        if let Some((pos_tol, _)) = human_tols {
                            let (rk, rs) = curves::reduce(
                                &node.scales,
                                &slopes,
                                step,
                                curves::vector_within(pos_tol),
                            );
                            (std::borrow::Cow::Owned(rk), rs)
                        } else {
                            collapse_exact_constant_curve(&node.scales, slopes)
                        }
                    } else {
                        (std::borrow::Cow::Borrowed(node.scales.as_slice()), slopes)
                    };
                    scales.push(curve(&node.path, &keys, slopes, &XYZ, for_bundle));
                }
            }
            let float_curve = |curve: Value, attribute: &str, class_id: i32| {
                let Value::Map(curve_map) = curve else {
                    unreachable!()
                };
                let mut entries = curve_map.0;
                entries.push(("attribute".to_string(), scalar(attribute)));
                entries.push(("classID".to_string(), scalar(class_id)));
                entries.push(("script".to_string(), map(vec![("fileID", scalar(0))])));
                Value::Map(Map::from(entries))
            };
            let mut floats: Vec<Value> = clip
                .floats
                .iter()
                .map(|f| {
                    let slopes = f.key_slopes();
                    let (keys, slopes) = if reduce_human_bundle {
                        if let Some((pos_tol, _)) = human_tols {
                            let (rk, rs) = curves::reduce(
                                &f.keys,
                                &slopes,
                                step,
                                curves::float_within(pos_tol),
                            );
                            (std::borrow::Cow::Owned(rk), rs)
                        } else {
                            collapse_exact_constant_curve(&f.keys, slopes)
                        }
                    } else {
                        (std::borrow::Cow::Borrowed(f.keys.as_slice()), slopes)
                    };
                    float_curve(
                        curve(&f.path, &keys, slopes, &[""], for_bundle),
                        &f.attribute,
                        f.class_id,
                    )
                })
                .collect();
            // Parameter curves: on the root's Animator, keys with their own tangents.
            for parameter in &clip.parameters {
                let key = |k: &CurveKey| {
                    if for_bundle {
                        let mut fields = vec![
                            ("time", scalar(k.time)),
                            ("value", scalar(k.value)),
                            ("inSlope", scalar(k.in_slope)),
                            ("outSlope", scalar(k.out_slope)),
                        ];
                        if k.weighted_mode != 0 {
                            fields.push(("weightedMode", scalar(k.weighted_mode)));
                            fields.push(("inWeight", scalar(k.in_weight)));
                            fields.push(("outWeight", scalar(k.out_weight)));
                        }
                        map(fields)
                    } else {
                        map(vec![
                            ("serializedVersion", scalar(3)),
                            ("time", scalar(k.time)),
                            ("value", scalar(k.value)),
                            ("inSlope", scalar(k.in_slope)),
                            ("outSlope", scalar(k.out_slope)),
                            ("tangentMode", scalar(k.tangent_mode)),
                            ("weightedMode", scalar(k.weighted_mode)),
                            ("inWeight", scalar(k.in_weight)),
                            ("outWeight", scalar(k.out_weight)),
                        ])
                    }
                };
                let curve = map(vec![
                    (
                        "curve",
                        map(vec![
                            ("serializedVersion", scalar(2)),
                            (
                                "m_Curve",
                                Value::Seq(parameter.keys.iter().map(key).collect()),
                            ),
                            ("m_PreInfinity", scalar(parameter.pre_infinity)),
                            ("m_PostInfinity", scalar(parameter.post_infinity)),
                            ("m_RotationOrder", scalar(4)),
                        ]),
                    ),
                    ("path", scalar("")),
                ]);
                floats.push(float_curve(curve, &parameter.name, ANIMATOR));
            }
            (rotations, positions, scales, floats, None)
        };
    let settings = &clip.settings;
    let reference = &clip.additive_reference;
    let mut fields = vec![
        // Imported clips are NotEditable; a take's preview clip is also HideInHierarchy.
        (
            "m_ObjectHideFlags",
            scalar(if clip.preview { 9 } else { 8 }),
        ),
        ("m_Name", scalar(&clip.name)),
        ("serializedVersion", scalar(7)),
        ("m_Legacy", scalar(clip.legacy as i32)),
        ("m_RotationCurves", Value::Seq(rotations)),
        ("m_PositionCurves", Value::Seq(positions)),
        ("m_ScaleCurves", Value::Seq(scales)),
        ("m_FloatCurves", Value::Seq(floats)),
        ("m_SampleRate", scalar(clip.sample_rate)),
        ("m_WrapMode", scalar(clip.wrap_mode)),
        (
            "m_UnboundHumanKeyReduction",
            scalar(clip.human_key_reduction.unwrap_or(0.0)),
        ),
        (
            "m_UnboundHumanTransformPaths",
            human_transforms.map_or(Value::Null, Value::Seq),
        ),
        (
            "m_UnboundHumanTransformChannels",
            human_transform_channels.map_or(Value::Null, Value::Seq),
        ),
        ("m_UnboundHumanPartsOff", scalar(clip.human_parts_off)),
        ("m_UnboundTakeStart", scalar(clip.take_start)),
        (
            "m_AnimationClipSettings",
            map(vec![
                ("m_StartTime", scalar(0)),
                ("m_StopTime", scalar(clip.length)),
                ("m_LoopTime", scalar(clip.loop_time as i32)),
                ("m_LoopBlend", scalar(clip.loop_blend as i32)),
                ("m_CycleOffset", scalar(clip.cycle_offset)),
                (
                    "m_HasAdditiveReferencePose",
                    scalar(reference.enabled as i32),
                ),
                (
                    "m_AdditiveReferencePoseClip",
                    local(reference.clip.unwrap_or(0)),
                ),
                ("m_AdditiveReferencePoseTime", scalar(reference.time)),
                (
                    "m_OrientationOffsetY",
                    scalar(settings.orientation_offset_y),
                ),
                ("m_Level", scalar(settings.level)),
                (
                    "m_LoopBlendOrientation",
                    scalar(settings.loop_blend_orientation as i32),
                ),
                (
                    "m_LoopBlendPositionY",
                    scalar(settings.loop_blend_position_y as i32),
                ),
                (
                    "m_LoopBlendPositionXZ",
                    scalar(settings.loop_blend_position_xz as i32),
                ),
                (
                    "m_KeepOriginalOrientation",
                    scalar(settings.keep_original_orientation as i32),
                ),
                (
                    "m_KeepOriginalPositionY",
                    scalar(settings.keep_original_position_y as i32),
                ),
                (
                    "m_KeepOriginalPositionXZ",
                    scalar(settings.keep_original_position_xz as i32),
                ),
                ("m_HeightFromFeet", scalar(settings.height_from_feet as i32)),
                ("m_Mirror", scalar(settings.mirror as i32)),
            ]),
        ),
        (
            "m_Events",
            Value::Seq(
                clip.events
                    .iter()
                    .map(|e| {
                        map(vec![
                            ("time", scalar(e.time)),
                            ("functionName", scalar(&e.function_name)),
                            ("data", scalar(&e.data)),
                            ("objectReferenceParameter", map(vec![("fileID", scalar(0))])),
                            ("floatParameter", scalar(e.float_parameter)),
                            ("intParameter", scalar(e.int_parameter)),
                            ("messageOptions", scalar(e.message_options)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ];
    if let Some((clip_start, clip_end)) = clip.human_clip_range {
        fields.push(("m_UnboundHumanClipStart", scalar(clip_start)));
        fields.push(("m_UnboundHumanClipEnd", scalar(clip_end)));
    }
    if let Some((
        model_guid,
        clip_index,
        is_empty,
        has_keys_after_start,
        has_root_transform,
        has_parameter_curves,
    )) = deferred_meta
    {
        fields.push(("m_UnboundModel", scalar(model_guid)));
        fields.push(("m_UnboundClip", scalar(clip_index)));
        fields.push(("m_UnboundEmpty", scalar(is_empty as i32)));
        fields.push((
            "m_UnboundHasKeysAfterStart",
            scalar(has_keys_after_start as i32),
        ));
        fields.push((
            "m_UnboundHasRootTransformCurves",
            scalar(has_root_transform as i32),
        ));
        fields.push((
            "m_UnboundHasParameterCurves",
            scalar(has_parameter_curves as i32),
        ));
    }
    doc(
        ANIMATION_CLIP,
        clip.file_id.id,
        "AnimationClip",
        map(fields),
    )
}

/// Static unreadable imported meshes keep only metadata on the managed side and upload directly
/// from the native `ImportedModel` on first draw, hydrating managed arrays only on CPU reads.
fn can_defer_mesh(model: &ImportedModel, mesh: &ModelMesh) -> bool {
    if model.settings.is_readable
        || !mesh.bone_weights.is_empty()
        || !mesh.bind_poses.is_empty()
        || !mesh.blend_shapes.is_empty()
        || mesh.uvs.len() > 8
    {
        return false;
    }
    let n = mesh.positions.len();
    mesh.submeshes
        .iter()
        .all(|indices| indices.len() % 3 == 0 && indices.iter().all(|&i| (i as usize) < n))
}

fn submesh_measure(
    positions: &[[f32; 3]],
    indices: &[u32],
) -> Option<(u32, u32, [f32; 3], [f32; 3])> {
    if indices.is_empty() {
        return None;
    }
    let mut min_v = u32::MAX;
    let mut max_v = 0u32;
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for &i in indices {
        let Some(&p) = positions.get(i as usize) else {
            continue;
        };
        any = true;
        min_v = min_v.min(i);
        max_v = max_v.max(i);
        for k in 0..3 {
            if p[k] < lo[k] {
                lo[k] = p[k];
            }
            if p[k] > hi[k] {
                hi[k] = p[k];
            }
        }
    }
    any.then(|| (min_v, max_v - min_v + 1, lo, hi))
}

/// Whether an imported mesh's vertex channel is one the mesh has: as long as its positions (a
/// channel of another length is not uploaded, as the managed fill leaves it out).
fn kept_channel<T>(channel: &[T], mesh: &ModelMesh) -> bool {
    let n = mesh.positions.len();
    n > 0 && channel.len() == n
}

fn append_deferred_mesh_meta(body: &mut Vec<(&str, Value)>, mesh: &ModelMesh) {
    let mut channels: u32 = 0;
    if kept_channel(&mesh.normals, mesh) {
        channels |= 1 << 0;
    }
    if kept_channel(&mesh.tangents, mesh) {
        channels |= 1 << 1;
    }
    if kept_channel(&mesh.colors, mesh) {
        channels |= 1 << 2;
    }
    for (ch, uv) in mesh.uvs.iter().take(8).enumerate() {
        if kept_channel(uv, mesh) {
            channels |= 1 << (3 + ch);
        }
    }
    let submeshes: Vec<Value> = mesh
        .submeshes
        .iter()
        .map(|indices| {
            let mut entries = vec![("indexCount", scalar(indices.len()))];
            if let Some((first, count, lo, hi)) = submesh_measure(&mesh.positions, indices) {
                entries.push(("firstVertex", scalar(first)));
                entries.push(("vertexCount", scalar(count)));
                entries.push(("boundsMin", vec3(lo)));
                entries.push(("boundsMax", vec3(hi)));
            }
            map(entries)
        })
        .collect();
    body.push(("m_UnboundDeferred", scalar(1)));
    body.push(("m_UnboundVertexCount", scalar(mesh.positions.len())));
    body.push(("m_UnboundChannels", scalar(channels)));
    body.push(("m_UnboundBoundsMin", vec3(mesh.bounds_min)));
    body.push(("m_UnboundBoundsMax", vec3(mesh.bounds_max)));
    body.push(("m_UnboundSubmeshes", Value::Seq(submeshes)));
}

/// Converts an imported model mesh directly into a renderer upload packet, matching the
/// managed `MeshFromModel` + `Mesh.Sync` layout and UNorm8 vertex-color quantization.
pub fn model_mesh_owned(mesh: &ModelMesh) -> owned::Mesh {
    fn quantize_color_channel(v: f32) -> f32 {
        let clamped = if v < 0.0 {
            0.0
        } else if v > 1.0 {
            1.0
        } else {
            v
        };
        let byte = (f64::from(clamped * 255.0_f32).round_ties_even() as f32) as u8;
        f32::from(byte) / 255.0_f32
    }

    let positions = mesh
        .positions
        .iter()
        .map(|&[x, y, z]| Vector3 { x, y, z })
        .collect();
    let normals = if kept_channel(&mesh.normals, mesh) {
        mesh.normals
            .iter()
            .map(|&[x, y, z]| Vector3 { x, y, z })
            .collect()
    } else {
        Vec::new()
    };
    let tangents = if kept_channel(&mesh.tangents, mesh) {
        mesh.tangents
            .iter()
            .map(|&[x, y, z, w]| Vector4 { x, y, z, w })
            .collect()
    } else {
        Vec::new()
    };
    let colors = if kept_channel(&mesh.colors, mesh) {
        mesh.colors
            .iter()
            .map(|&[r, g, b, a]| Vector4 {
                x: quantize_color_channel(r),
                y: quantize_color_channel(g),
                z: quantize_color_channel(b),
                w: quantize_color_channel(a),
            })
            .collect()
    } else {
        Vec::new()
    };
    let uv = std::array::from_fn(|ch| {
        if mesh.uvs.get(ch).is_some_and(|u| kept_channel(u, mesh)) {
            mesh.uvs[ch]
                .iter()
                .map(|&[x, y]| Vector4 {
                    x,
                    y,
                    z: 0.0,
                    w: 0.0,
                })
                .collect()
        } else {
            Vec::new()
        }
    });
    let mut indices = Vec::with_capacity(mesh.submeshes.iter().map(Vec::len).sum());
    let mut submeshes = Vec::with_capacity(mesh.submeshes.len().max(1));
    if mesh.submeshes.is_empty() {
        submeshes.push(SubMeshPacket {
            index_start: 0,
            index_count: 0,
            topology: 0,
            base_vertex: 0,
        });
    } else {
        for sub in &mesh.submeshes {
            let start = indices.len() as i32;
            indices.extend_from_slice(sub);
            submeshes.push(SubMeshPacket {
                index_start: start,
                index_count: sub.len() as i32,
                topology: 0,
                base_vertex: 0,
            });
        }
    }
    owned::Mesh {
        positions,
        normals,
        tangents,
        colors,
        uv,
        indices,
        submeshes,
    }
}

fn floats_base64<const N: usize>(items: &[[f32; N]]) -> String {
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `[f32; N]` has size `N * 4` with no padding bytes and `u8` has alignment 1.
        // For an empty slice, `items.as_ptr()` is non-null and `size_of_val(items) == 0`.
        let byte_len = std::mem::size_of_val(items);
        let bytes = unsafe { std::slice::from_raw_parts(items.as_ptr().cast::<u8>(), byte_len) };
        base64(bytes)
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut bytes = Vec::with_capacity(items.len() * N * 4);
        for item in items {
            for v in item {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        base64(&bytes)
    }
}

fn u32s_base64(indices: &[u32]) -> String {
    #[cfg(target_endian = "little")]
    {
        // SAFETY: `u32` has size 4 with no padding bytes and `u8` has alignment 1.
        let byte_len = std::mem::size_of_val(indices);
        let bytes = unsafe { std::slice::from_raw_parts(indices.as_ptr().cast::<u8>(), byte_len) };
        base64(bytes)
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut bytes = Vec::with_capacity(indices.len() * 4);
        for i in indices {
            bytes.extend_from_slice(&i.to_le_bytes());
        }
        base64(&bytes)
    }
}

fn bone_weights_base64(mesh: &ModelMesh) -> String {
    let mut weights = Vec::with_capacity(mesh.bone_weights.len() * 32);
    for w in &mesh.bone_weights {
        for b in w.bones {
            weights.extend_from_slice(&(b as i32).to_le_bytes());
        }
        for v in w.weights {
            weights.extend_from_slice(&v.to_le_bytes());
        }
    }
    base64(&weights)
}

fn blend_shapes_json(mesh: &ModelMesh) -> Json {
    Json::Array(
        mesh.blend_shapes
            .iter()
            .map(|shape| {
                json!({
                    "name": shape.name,
                    "frames": shape.frames.iter().map(|f| json!({
                        "weight": f.weight,
                        "vertices": floats_base64(&f.vertices),
                        "normals": floats_base64(&f.normals),
                        "tangents": floats_base64(&f.tangents),
                    })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

/// Compact metadata-only JSON for a `UMB1` binary `.umesh` payload (omits the bulk geometry
/// channels that `UMB1` stores directly as raw little-endian bytes).
pub fn mesh_meta_json(mesh: &ModelMesh, readable: bool) -> Json {
    json!({
        "name": mesh.name,
        "vertexCount": mesh.positions.len(),
        "readable": readable,
        "boneWeights": bone_weights_base64(mesh),
        "bindPoses": floats_base64(&mesh.bind_poses),
        "boundsMin": mesh.bounds_min,
        "boundsMax": mesh.bounds_max,
        "blendShapes": blend_shapes_json(mesh),
    })
}

/// A mesh's geometry for the managed Mesh: little-endian arrays in base64.
pub fn mesh_json(mesh: &ModelMesh) -> Json {
    let submeshes: Vec<String> = mesh
        .submeshes
        .iter()
        .map(|indices| u32s_base64(indices))
        .collect();
    json!({
        "name": mesh.name,
        "vertexCount": mesh.positions.len(),
        "positions": floats_base64(&mesh.positions),
        "normals": floats_base64(&mesh.normals),
        "tangents": floats_base64(&mesh.tangents),
        "uvs": mesh.uvs.iter().map(|uv| floats_base64(uv)).collect::<Vec<_>>(),
        "colors": floats_base64(&mesh.colors),
        "submeshes": submeshes,
        "boneWeights": bone_weights_base64(mesh),
        "bindPoses": floats_base64(&mesh.bind_poses),
        "boundsMin": mesh.bounds_min,
        "boundsMax": mesh.bounds_max,
        "blendShapes": blend_shapes_json(mesh),
    })
}

/// Standard base64 with padding.
pub(crate) fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
fn clip_document(clip: &ModelClip, mask: Option<&[(String, f32)]>) -> Document {
    clip_document_inner(clip, mask, None, false)
}

#[cfg(test)]
mod tests {
    use super::{base64, clip_document};
    use unbound_assets::{Importer, ModelImporter};
    use unbound_yaml::Value;

    /// A Humanoid clip under a mask from another asset keeps every node's curves for the
    /// conversion (a masked human bone too), and the mask picks among the paths the importer
    /// lists as kept. Control: a Generic clip loses the curves of the transform the mask
    /// turns off.
    #[test]
    fn an_asset_mask_filters_a_humanoid_clips_kept_paths_not_its_nodes() {
        let clip_of = |file: &str| {
            let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/projects/modelclips/Assets/Resources")
                .join(file);
            let meta = std::fs::read_to_string(source.with_extension("fbx.meta")).unwrap();
            let model = ModelImporter::default()
                .import(
                    &source,
                    &std::fs::read(&source).unwrap(),
                    &unbound_yaml::parse_value(&meta).unwrap(),
                )
                .unwrap();
            model.clips.into_iter().find(|c| !c.preview).unwrap()
        };
        fn paths(document: &unbound_yaml::Document, key: &str) -> Vec<String> {
            let items = document
                .body
                .get(key)
                .and_then(Value::as_seq)
                .unwrap_or_default();
            items
                .iter()
                .map(|item| match item {
                    Value::Scalar(path) => path.clone(),
                    _ => item
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                })
                .collect()
        }
        let left = "Root/Hips/SpineHelper/Spine/LeftUpperArm/LeftUpperArmTwist";
        let right = "Root/Hips/SpineHelper/Spine/RightUpperArm/RightUpperArmTwist";
        let leg = "Root/Hips/LeftUpperLeg";
        let mask = [
            (left.to_string(), 0.0),
            (right.to_string(), 1.0),
            (leg.to_string(), 0.0),
        ];

        let human = clip_of("HumanTwistAll.fbx");
        let document = clip_document(&human, Some(&mask));
        let rotations = paths(&document, "m_RotationCurves");
        assert!(rotations.iter().any(|p| p == left) && rotations.iter().any(|p| p == leg));
        assert_eq!(paths(&document, "m_UnboundHumanTransformPaths"), [right]);
        let unmasked = paths(&clip_document(&human, None), "m_UnboundHumanTransformPaths");
        assert!(unmasked.iter().any(|p| p == left) && unmasked.iter().any(|p| p == right));

        let generic = clip_of("RigDefault.fbx");
        let all = paths(&clip_document(&generic, None), "m_RotationCurves");
        let off = [(all[0].clone(), 0.0)];
        let masked = paths(&clip_document(&generic, Some(&off)), "m_RotationCurves");
        assert!(!all.is_empty() && masked.is_empty());
        assert!(
            paths(
                &clip_document(&generic, None),
                "m_UnboundHumanTransformPaths"
            )
            .is_empty()
        );
    }

    #[test]
    fn base64_matches_the_rfc_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn deferred_mesh_documents_and_direct_upload_match_eager_model_mesh() {
        use super::{documents, model_mesh_owned};
        use unbound_assets::ImportedModel;
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{
            BoneWeight, FileId, ModelBlendFrame, ModelBlendShape, ModelMesh, ModelSettings,
        };
        use unbound_project::AssetDb;
        use unbound_yaml::Guid;

        let make_mesh = || ModelMesh {
            name: "Prop".to_string(),
            file_id: FileId {
                id: 4300000,
                source: FileIdSource::Fixed,
            },
            positions: vec![
                [0.0, 0.0, 0.0],
                [1.0, 2.0, 0.0],
                [-1.0, 0.5, 3.0],
                [2.0, -1.0, 1.0],
            ],
            normals: vec![
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
            ],
            tangents: vec![
                [1.0, 0.0, 0.0, -1.0],
                [1.0, 0.0, 0.0, -1.0],
                [1.0, 0.0, 0.0, -1.0],
                [1.0, 0.0, 0.0, -1.0],
            ],
            uvs: vec![
                vec![[0.0, 0.0], [0.5, 1.0], [1.0, 0.0], [0.25, 0.75]],
                vec![[0.1, 0.2], [0.3, 0.4], [0.5, 0.6], [0.7, 0.8]],
            ],
            // Include out-of-range, exact half-step (0.5 * 255 = 127.5 -> banker's round 128),
            // and NaN -> 0 controls for UNorm8 quantization parity with Unity Color32.
            colors: vec![
                [1.0, 0.5, -0.2, 1.5],
                [0.0, 1.0 / 510.0, f32::NAN, 1.0],
                [0.25, 0.75, 0.5, 1.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            submeshes: vec![vec![0, 1, 2], vec![1, 2, 3]],
            bone_weights: Vec::new(),
            bind_poses: Vec::new(),
            bounds_min: [-1.0, -1.0, 0.0],
            bounds_max: [2.0, 2.0, 3.0],
            blend_shapes: Vec::new(),
        };

        let mesh = make_mesh();
        let owned = model_mesh_owned(&mesh);
        assert_eq!(owned.positions.len(), 4);
        assert_eq!(owned.normals.len(), 4);
        assert_eq!(owned.tangents.len(), 4);
        assert_eq!(owned.uv[0].len(), 4);
        assert_eq!(owned.uv[1].len(), 4);
        assert!(owned.uv[2].is_empty());
        assert_eq!(owned.uv[0][3].x, 0.25);
        assert_eq!(owned.uv[0][3].y, 0.75);
        assert_eq!(owned.uv[0][3].z, 0.0);
        assert_eq!(owned.uv[0][3].w, 0.0);
        // 0.5 * 255 = 127.5 -> 128 (ties to even); 1/510 * 255 = 0.5 -> 0 (ties to even).
        assert_eq!(owned.colors[0].x, 1.0);
        assert_eq!(owned.colors[0].y, 128.0 / 255.0);
        assert_eq!(owned.colors[0].z, 0.0);
        assert_eq!(owned.colors[0].w, 1.0);
        assert_eq!(owned.colors[1].y, 0.0);
        assert_eq!(owned.colors[1].z, 0.0);
        assert_eq!(owned.indices, vec![0, 1, 2, 1, 2, 3]);
        assert_eq!(owned.submeshes.len(), 2);
        assert_eq!(owned.submeshes[0].index_start, 0);
        assert_eq!(owned.submeshes[0].index_count, 3);
        assert_eq!(owned.submeshes[1].index_start, 3);
        assert_eq!(owned.submeshes[1].index_count, 3);

        let guid = Guid::parse("0123456789abcdef0123456789abcdef").unwrap();
        let db = AssetDb::default();
        let mut settings = ModelSettings::read(&Value::Null);
        settings.is_readable = false;
        let mut model = ImportedModel {
            name: "Prop".to_string(),
            settings,
            nodes: Vec::new(),
            meshes: vec![mesh],
            materials: Vec::new(),
            clips: Vec::new(),
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };

        let docs = documents(guid, "Assets/Prop.fbx", &model, &db);
        let mesh_doc = docs.iter().find(|d| d.type_name == "Mesh").unwrap();
        assert_eq!(
            mesh_doc
                .body
                .get("m_UnboundDeferred")
                .and_then(Value::as_i64),
            Some(1)
        );
        assert_eq!(
            mesh_doc
                .body
                .get("m_UnboundVertexCount")
                .and_then(Value::as_i64),
            Some(4)
        );
        // Normal (1) | Tangent (2) | Color (4) | UV0 (8) | UV1 (16) = 31.
        assert_eq!(
            mesh_doc
                .body
                .get("m_UnboundChannels")
                .and_then(Value::as_i64),
            Some(31)
        );
        let subs = mesh_doc
            .body
            .get("m_UnboundSubmeshes")
            .and_then(Value::as_seq)
            .unwrap();
        assert_eq!(subs.len(), 2);
        assert_eq!(subs[0].get("indexCount").and_then(Value::as_i64), Some(3));
        assert_eq!(subs[0].get("firstVertex").and_then(Value::as_i64), Some(0));
        assert_eq!(subs[0].get("vertexCount").and_then(Value::as_i64), Some(3));
        assert_eq!(subs[1].get("firstVertex").and_then(Value::as_i64), Some(1));
        assert_eq!(subs[1].get("vertexCount").and_then(Value::as_i64), Some(3));

        // Control 1: readable model stays eager.
        model.settings.is_readable = true;
        let readable_docs = documents(guid, "Assets/Prop.fbx", &model, &db);
        assert!(readable_docs[0].body.get("m_UnboundDeferred").is_none());

        // Control 2: skinned or blend-shape meshes stay eager even when unreadable.
        model.settings.is_readable = false;
        model.meshes[0].bone_weights.push(BoneWeight {
            bones: [0; 4],
            weights: [1.0, 0.0, 0.0, 0.0],
        });
        assert!(
            documents(guid, "Assets/Prop.fbx", &model, &db)[0]
                .body
                .get("m_UnboundDeferred")
                .is_none()
        );
        model.meshes[0].bone_weights.clear();
        model.meshes[0].blend_shapes.push(ModelBlendShape {
            name: "Smile".to_string(),
            frames: vec![ModelBlendFrame {
                weight: 100.0,
                vertices: vec![[0.0; 3]; 4],
                normals: Vec::new(),
                tangents: Vec::new(),
            }],
        });
        assert!(
            documents(guid, "Assets/Prop.fbx", &model, &db)[0]
                .body
                .get("m_UnboundDeferred")
                .is_none()
        );

        // Control 3: malformed submesh index stays eager so Mesh.AcceptsIndices logs its error.
        model.meshes[0].blend_shapes.clear();
        model.meshes[0].submeshes[0] = vec![0, 1, 99];
        assert!(
            documents(guid, "Assets/Prop.fbx", &model, &db)[0]
                .body
                .get("m_UnboundDeferred")
                .is_none()
        );
    }

    /// The imported mesh both converters see, and what the native one uploads: the managed tests
    /// fill a Mesh from `mesh` (as an imported mesh loads) and check its upload packet against
    /// `upload` (UnityEngine.Tests `DeferredModelMeshTests`), so the two cannot drift apart.
    /// Inputs past the ordinary: colors out of range, a half step and NaN, tangents and a UV
    /// channel shorter than the vertices (dropped), two submeshes.
    /// `UNBOUND_BLESS=1 cargo test -p unbound-runtime model_mesh_upload` rewrites the fixture.
    #[test]
    fn model_mesh_upload_fixture_is_current() {
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{FileId, ModelMesh};
        let mesh = ModelMesh {
            name: "Prop".to_string(),
            file_id: FileId {
                id: 4300000,
                source: FileIdSource::Fixed,
            },
            positions: vec![
                [0.0, 0.0, 0.0],
                [1.0, 2.0, 0.0],
                [-1.0, 0.5, 3.0],
                [2.0, -1.0, 1.0],
            ],
            normals: vec![
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
            ],
            tangents: vec![[1.0, 0.0, 0.0, -1.0]; 3],
            uvs: vec![
                vec![[0.0, 0.0], [0.5, 1.0], [1.0, 0.0], [0.25, 0.75]],
                vec![[0.1, 0.2], [0.3, 0.4], [0.5, 0.6]],
                vec![[0.9, 0.8], [0.7, 0.6], [0.5, 0.4], [0.3, 0.2]],
            ],
            colors: vec![
                [1.0, 0.5, -0.2, 1.5],
                [0.0, 1.0 / 510.0, f32::NAN, 1.0],
                [0.25, 0.75, 0.5, 1.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            submeshes: vec![vec![0, 1, 2], vec![1, 2, 3, 0, 1, 3]],
            bone_weights: Vec::new(),
            bind_poses: Vec::new(),
            bounds_min: [-1.0, -1.0, 0.0],
            bounds_max: [2.0, 2.0, 3.0],
            blend_shapes: Vec::new(),
        };
        let owned = super::model_mesh_owned(&mesh);
        let v3 = |v: &[crate::render_protocol::Vector3]| {
            v.iter().map(|p| vec![p.x, p.y, p.z]).collect::<Vec<_>>()
        };
        let v4 = |v: &[crate::render_protocol::Vector4]| {
            v.iter()
                .map(|p| vec![p.x, p.y, p.z, p.w])
                .collect::<Vec<_>>()
        };
        let fixture = serde_json::json!({
            "mesh": super::mesh_json(&mesh),
            "upload": {
                "positions": v3(&owned.positions),
                "normals": v3(&owned.normals),
                "tangents": v4(&owned.tangents),
                "colors": v4(&owned.colors),
                "uv": owned.uv.iter().map(|uv| v4(uv)).collect::<Vec<_>>(),
                "indices": owned.indices,
                "submeshes": owned.submeshes.iter().map(|s| {
                    vec![s.index_start, s.index_count, s.topology, s.base_vertex]
                }).collect::<Vec<_>>(),
            },
        });
        let text = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../managed/UnityEngine.Tests/Fixtures/model-mesh-upload.json");
        if std::env::var_os("UNBOUND_BLESS").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &text).unwrap();
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            committed == text,
            "{} is stale: run `UNBOUND_BLESS=1 cargo test -p unbound-runtime model_mesh_upload`",
            path.display()
        );
    }

    #[test]
    fn runtime_documents_defer_clip_curves_and_binary_payload_matches_yaml() {
        use unbound_assets::ImportedModel;
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{
            AdditiveReference, ClipMask, ClipSettings, CurveKey, FileId, FloatCurve, Key,
            ModelClip, ModelSettings, NodeCurves, ParameterCurve,
        };
        use unbound_project::AssetDb;
        use unbound_yaml::Guid;

        let clip = ModelClip {
            name: "Walk".into(),
            file_id: FileId {
                id: 7400000,
                source: FileIdSource::Fixed,
            },
            legacy: false,
            sample_rate: 30.0,
            take_start: 0.0,
            length: 1.0,
            wrap_mode: 0,
            loop_time: true,
            loop_blend: false,
            cycle_offset: 0.0,
            curves: vec![
                NodeCurves {
                    path: "".into(),
                    positions: vec![
                        Key {
                            time: 0.0,
                            value: [0.0, 1.0, 2.0],
                        },
                        Key {
                            time: 1.0,
                            value: [3.0, 4.0, 5.0],
                        },
                    ],
                    rotations: vec![
                        Key {
                            time: 0.0,
                            value: [0.0, 0.0, 0.0, 1.0],
                        },
                        Key {
                            time: 1.0,
                            value: [0.0, 0.70710677, 0.0, 0.70710677],
                        },
                    ],
                    scales: vec![Key {
                        time: 0.0,
                        value: [1.0, 1.0, 1.0],
                    }],
                    position_slopes: Vec::new(),
                    rotation_slopes: Vec::new(),
                    scale_slopes: Vec::new(),
                },
                NodeCurves {
                    path: "MaskedOut".into(),
                    positions: vec![Key {
                        time: 0.5,
                        value: [9.0, 9.0, 9.0],
                    }],
                    rotations: Vec::new(),
                    scales: Vec::new(),
                    position_slopes: Vec::new(),
                    rotation_slopes: Vec::new(),
                    scale_slopes: Vec::new(),
                },
            ],
            floats: vec![FloatCurve {
                path: "Body".into(),
                attribute: "blendShape.Smile".into(),
                class_id: 137,
                keys: vec![
                    Key {
                        time: 0.0,
                        value: [0.0],
                    },
                    Key {
                        time: 0.5,
                        value: [100.0],
                    },
                ],
                slopes: Vec::new(),
            }],
            events: Vec::new(),
            parameters: vec![ParameterCurve {
                name: "Speed".into(),
                pre_infinity: 1,
                post_infinity: 0,
                keys: vec![CurveKey {
                    time: 0.25,
                    value: 2.5,
                    in_slope: 0.5,
                    out_slope: -0.5,
                    tangent_mode: 34,
                    weighted_mode: 3,
                    in_weight: 0.2,
                    out_weight: 0.8,
                }],
            }],
            mask: ClipMask::None,
            additive_reference: AdditiveReference::default(),
            settings: ClipSettings::default(),
            preview: false,
            smooth: true,
            human_key_reduction: None,
            human_transforms: None,
            human_transform_channels: Vec::new(),
            human_parts_off: 0,
            human_clip_range: None,
        };
        let empty_clip = ModelClip {
            name: "IdleEmpty".into(),
            file_id: FileId {
                id: 7400002,
                source: FileIdSource::Fixed,
            },
            curves: Vec::new(),
            floats: Vec::new(),
            parameters: Vec::new(),
            ..clip.clone()
        };

        let model = ImportedModel {
            name: "Char".to_string(),
            settings: ModelSettings::read(&Value::Null),
            nodes: Vec::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            clips: vec![clip.clone(), empty_clip],
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };

        let guid = Guid::parse("0123456789abcdef0123456789abcdef").unwrap();
        let db = AssetDb::default();
        let eager_docs = super::documents(guid, "Assets/Char.fbx", &model, &db);
        let runtime_docs = super::documents_for_runtime(guid, "Assets/Char.fbx", &model, &db);

        let eager_clip = eager_docs
            .iter()
            .find(|d| d.file_id == 7400000)
            .expect("eager clip document");
        let rt_clip = runtime_docs
            .iter()
            .find(|d| d.file_id == 7400000)
            .expect("runtime clip document");
        let rt_empty = runtime_docs
            .iter()
            .find(|d| d.file_id == 7400002)
            .expect("runtime empty clip document");

        // Eager documents (used by standalone asset packers) keep YAML curves; runtime documents
        // defer them to `UMC1` binary payloads while preserving metadata flags.
        assert!(
            !eager_clip
                .body
                .get("m_PositionCurves")
                .and_then(|v| v.as_seq())
                .unwrap()
                .is_empty()
        );
        assert!(
            rt_clip
                .body
                .get("m_PositionCurves")
                .and_then(|v| v.as_seq())
                .unwrap()
                .is_empty()
        );
        assert!(
            rt_clip
                .body
                .get("m_RotationCurves")
                .and_then(|v| v.as_seq())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            rt_clip.body.get("m_UnboundModel").and_then(|v| v.as_str()),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            rt_clip.body.get("m_UnboundClip").and_then(|v| v.as_str()),
            Some("0")
        );
        assert_eq!(
            rt_clip.body.get("m_UnboundEmpty").and_then(|v| v.as_str()),
            Some("0")
        );
        assert_eq!(
            rt_clip
                .body
                .get("m_UnboundHasKeysAfterStart")
                .and_then(|v| v.as_str()),
            Some("1")
        );
        assert_eq!(
            rt_clip
                .body
                .get("m_UnboundHasRootTransformCurves")
                .and_then(|v| v.as_str()),
            Some("1")
        );
        assert_eq!(
            rt_clip
                .body
                .get("m_UnboundHasParameterCurves")
                .and_then(|v| v.as_str()),
            Some("1")
        );
        assert_eq!(
            rt_empty.body.get("m_UnboundEmpty").and_then(|v| v.as_str()),
            Some("1")
        );
        assert_eq!(
            rt_empty
                .body
                .get("m_UnboundHasRootTransformCurves")
                .and_then(|v| v.as_str()),
            Some("0")
        );

        // Binary payload with AvatarMask keeping "" and filtering out "MaskedOut" keeps 5 records
        // in exact order: position(""), rotation(""), scale(""), float("Body"/"blendShape.Smile"), param("Speed").
        let mask = vec![("".to_string(), 1.0f32), ("MaskedOut".to_string(), 0.0f32)];
        let bytes = super::encode_clip_curves_binary(&clip, Some(&mask));
        assert_eq!(&bytes[0..4], b"UMC1");
        let count = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        assert_eq!(count, 5);

        // Verify record kinds and paths in order.
        let mut off = 8usize;
        let read_u32 = |buf: &[u8], p: &mut usize| -> u32 {
            let v = u32::from_le_bytes(buf[*p..*p + 4].try_into().unwrap());
            *p += 4;
            v
        };
        let read_str = |buf: &[u8], p: &mut usize| -> String {
            let len = read_u32(buf, p) as usize;
            let s = std::str::from_utf8(&buf[*p..*p + len]).unwrap().to_string();
            *p += len;
            s
        };

        assert_eq!(bytes[off], super::CLIP_CURVE_KIND_POSITION);
        off += 1;
        assert_eq!(read_str(&bytes, &mut off), "");
        assert_eq!(read_u32(&bytes, &mut off), 2);
        off += 2 * 40;

        assert_eq!(bytes[off], super::CLIP_CURVE_KIND_ROTATION);
        off += 1;
        assert_eq!(read_str(&bytes, &mut off), "");
        assert_eq!(read_u32(&bytes, &mut off), 2);
        off += 2 * 52;

        assert_eq!(bytes[off], super::CLIP_CURVE_KIND_SCALE);
        off += 1;
        assert_eq!(read_str(&bytes, &mut off), "");
        assert_eq!(read_u32(&bytes, &mut off), 1);
        off += 40;

        assert_eq!(bytes[off], super::CLIP_CURVE_KIND_FLOAT);
        off += 1;
        assert_eq!(read_str(&bytes, &mut off), "Body");
        assert_eq!(read_str(&bytes, &mut off), "blendShape.Smile");
        assert_eq!(read_u32(&bytes, &mut off), 137);
        assert_eq!(read_u32(&bytes, &mut off), 2);
        off += 2 * 16;

        assert_eq!(bytes[off], super::CLIP_CURVE_KIND_PARAMETER);
        off += 1;
        assert_eq!(read_str(&bytes, &mut off), "");
        assert_eq!(read_str(&bytes, &mut off), "Speed");
        assert_eq!(read_u32(&bytes, &mut off), super::ANIMATOR as u32);
        assert_eq!(read_u32(&bytes, &mut off), 1);
        assert_eq!(read_u32(&bytes, &mut off), 0);
        assert_eq!(read_u32(&bytes, &mut off), 1);
        off += 32;
        assert_eq!(off, bytes.len());
    }

    #[test]
    fn legacy_copy_avatar_clip_carries_source_avatar_and_omits_model_animator() {
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{
            AdditiveReference, ClipMask, ClipSettings, FileId, ImportedModel, ModelClip,
            ModelSettings,
        };
        use unbound_project::AssetDb;
        use unbound_yaml::Guid;

        let meta_val = unbound_yaml::parse_value(
            "ModelImporter:\n  serializedVersion: 23\n  animationType: 3\n  copyAvatar: 1\n  lastHumanDescriptionAvatarSource: {fileID: 9000000, guid: a27eba44c20c79374a4695b6683fbfc6, type: 3}\n",
        )
        .unwrap();
        let settings = ModelSettings::read(&meta_val);
        assert_eq!(settings.avatar_setup, 2);
        let clip = ModelClip {
            name: "Sit".into(),
            file_id: FileId {
                id: 7400000,
                source: FileIdSource::Fixed,
            },
            legacy: false,
            sample_rate: 30.0,
            take_start: 0.0,
            length: 1.0,
            wrap_mode: 0,
            loop_time: true,
            loop_blend: false,
            cycle_offset: 0.0,
            curves: Vec::new(),
            floats: Vec::new(),
            events: Vec::new(),
            parameters: Vec::new(),
            mask: ClipMask::None,
            additive_reference: AdditiveReference::default(),
            settings: ClipSettings::default(),
            preview: false,
            smooth: true,
            human_key_reduction: None,
            human_transforms: None,
            human_transform_channels: Vec::new(),
            human_parts_off: 0,
            human_clip_range: None,
        };
        let model = ImportedModel {
            name: "Driver".to_string(),
            settings,
            nodes: Vec::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            clips: vec![clip],
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };
        let guid = Guid::parse("11111111111111111111111111111111").unwrap();
        let db = AssetDb::default();
        let docs = super::documents(guid, "Assets/Driver.fbx", &model, &db);
        assert!(
            !docs.iter().any(|d| d.class_id == super::AVATAR),
            "copyAvatar: 1 must not emit a self-generated Avatar document"
        );
        assert!(
            !docs.iter().any(|d| d.class_id == super::ANIMATOR),
            "copyAvatar: 1 must not emit a root Animator document"
        );
        let clip_doc = docs
            .iter()
            .find(|d| d.class_id == super::ANIMATION_CLIP)
            .expect("clip document emitted");
        let human_avatar = clip_doc
            .body
            .get("m_UnboundHumanAvatar")
            .and_then(unbound_yaml::Value::as_ref)
            .expect("m_UnboundHumanAvatar should resolve to source_avatar");
        assert_eq!(human_avatar.file_id, 9000000);
        assert_eq!(
            human_avatar.guid.to_string(),
            "a27eba44c20c79374a4695b6683fbfc6"
        );
        assert!(
            clip_doc.body.get("m_UnboundClipAvatar").is_none(),
            "CopyFromOther without human_description must not emit m_UnboundClipAvatar"
        );
    }

    #[test]
    fn copy_from_other_with_human_description_emits_inline_clip_avatar_without_avatar_subasset() {
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{
            AdditiveReference, ClipMask, ClipSettings, FileId, ImportedModel, ModelClip,
            ModelSettings,
        };
        use unbound_project::AssetDb;
        use unbound_yaml::Guid;

        let meta_val = unbound_yaml::parse_value(
            "ModelImporter:\n  serializedVersion: 22200\n  animationType: 3\n  avatarSetup: 2\n  lastHumanDescriptionAvatarSource: {fileID: 9000000, guid: a27eba44c20c79374a4695b6683fbfc6, type: 3}\n",
        )
        .unwrap();
        let settings = ModelSettings::read(&meta_val);
        let clip = ModelClip {
            name: "Walk".to_string(),
            file_id: FileId {
                id: 7400000,
                source: FileIdSource::Fixed,
            },
            legacy: false,
            sample_rate: 30.0,
            take_start: 0.0,
            length: 1.0,
            wrap_mode: 0,
            loop_time: true,
            loop_blend: false,
            cycle_offset: 0.0,
            curves: Vec::new(),
            floats: Vec::new(),
            events: Vec::new(),
            parameters: Vec::new(),
            mask: ClipMask::None,
            additive_reference: AdditiveReference::default(),
            settings: ClipSettings::default(),
            preview: false,
            smooth: true,
            human_key_reduction: None,
            human_transforms: None,
            human_transform_channels: Vec::new(),
            human_parts_off: 0,
            human_clip_range: None,
        };
        let hd = unbound_yaml::parse_value(
            "human:\n- boneName: Hips\n  humanName: Hips\nskeleton:\n- name: Hips\n  position: {x: 0, y: 0.35, z: 0}\nglobalScale: 1\n",
        )
        .unwrap();
        let model = ImportedModel {
            name: "WalkClip".to_string(),
            settings,
            nodes: Vec::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            clips: vec![clip],
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: Some(hd),
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };
        let guid = Guid::parse("22222222222222222222222222222222").unwrap();
        let db = AssetDb::default();
        let docs = super::documents(guid, "Assets/WalkClip.fbx", &model, &db);
        assert!(
            !docs.iter().any(|d| d.class_id == super::AVATAR),
            "CopyFromOther must not expose an Avatar sub-asset"
        );
        assert!(
            !docs.iter().any(|d| d.class_id == super::ANIMATOR),
            "CopyFromOther must not add a root Animator"
        );
        let clip_doc = docs
            .iter()
            .find(|d| d.class_id == super::ANIMATION_CLIP)
            .expect("clip document emitted");
        assert!(
            clip_doc.body.get("m_UnboundHumanAvatar").is_some(),
            "fallback m_UnboundHumanAvatar should still be emitted"
        );
        let inline_avatar = clip_doc
            .body
            .get("m_UnboundClipAvatar")
            .expect("CopyFromOther with human_description should emit inline m_UnboundClipAvatar");
        assert!(inline_avatar.get("m_UnboundHumanDescription").is_some());
        assert_eq!(
            inline_avatar
                .get("m_UnboundAutoGenerateAvatarMapping")
                .and_then(unbound_yaml::Value::as_i64),
            Some(0)
        );
    }

    #[test]
    fn documents_for_bundle_serializes_self_contained_mesh_geometry() {
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{
            BoneWeight, FileId, ModelBlendFrame, ModelBlendShape, ModelMesh, ModelSettings,
        };
        let mut settings = ModelSettings::read(&Value::Null);
        settings.is_readable = false;
        let mesh = ModelMesh {
            name: "BundleVessel".to_string(),
            file_id: FileId {
                id: 4300000,
                source: FileIdSource::Fixed,
            },
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            tangents: vec![[1.0, 0.0, 0.0, 1.0]; 3],
            uvs: vec![vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]],
            colors: vec![[1.0, 0.5, 0.0, 1.0]; 3],
            submeshes: vec![vec![0, 1, 2]],
            bone_weights: vec![
                BoneWeight {
                    bones: [0, 1, 0, 0],
                    weights: [0.75, 0.25, 0.0, 0.0],
                };
                3
            ],
            bind_poses: vec![[
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 2.0, 3.0, 4.0, 1.0,
            ]],
            bounds_min: [0.0, 0.0, 0.0],
            bounds_max: [1.0, 1.0, 0.0],
            blend_shapes: vec![ModelBlendShape {
                name: "Stretch".to_string(),
                frames: vec![ModelBlendFrame {
                    weight: 100.0,
                    vertices: vec![[0.0, 0.0, 0.0], [0.25, 0.0, 0.0], [0.0, 0.0, 0.0]],
                    normals: Vec::new(),
                    tangents: Vec::new(),
                }],
            }],
        };
        let model = unbound_assets::ImportedModel {
            name: "BundleVessel".to_string(),
            settings,
            nodes: Vec::new(),
            meshes: vec![mesh],
            materials: Vec::new(),
            clips: Vec::new(),
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };
        let guid = unbound_yaml::Guid::parse("33333333333333333333333333333333").unwrap();
        let db = unbound_project::AssetDb::default();
        let mut res_s = vec![0xAAu8; 5]; // unaligned prefix to test 16-byte alignment
        let docs = super::documents_for_bundle(
            guid,
            "Assets/BundleVessel.fbx",
            &model,
            &db,
            "CAB-mesh/CAB-mesh.resS",
            &mut res_s,
            None,
        );
        let mesh_doc = docs
            .iter()
            .find(|d| d.class_id == super::MESH)
            .expect("mesh doc");
        assert!(mesh_doc.body.get("m_UnboundModel").is_none());
        assert!(mesh_doc.body.get("m_UnboundDeferred").is_none());
        assert_eq!(
            mesh_doc.body.get("m_IndexBuffer").and_then(Value::as_str),
            Some("000001000200")
        );
        assert_eq!(
            mesh_doc.body.get("m_IsReadable").and_then(Value::as_i64),
            Some(0)
        );
        let stream = mesh_doc.body.get("m_StreamData").unwrap();
        assert_eq!(stream.get("offset").and_then(Value::as_i64), Some(16));
        // Stride = 12 (pos) + 12 (norm) + 16 (tan) + 4 (col) + 8 (uv0) + 16 (bw) + 16 (bi) = 84
        assert_eq!(stream.get("size").and_then(Value::as_i64), Some(84 * 3));
        assert_eq!(
            stream.get("path").and_then(Value::as_str),
            Some("archive:/CAB-mesh/CAB-mesh.resS")
        );
        assert_eq!(res_s.len(), 16 + 84 * 3);
        // Column-major bind pose translation (2, 3, 4) sits in column 3 (e03, e13, e23).
        let pose = &mesh_doc
            .body
            .get("m_BindPose")
            .and_then(Value::as_seq)
            .unwrap()[0];
        assert_eq!(pose.get("e03").and_then(Value::as_str), Some("2"));
        assert_eq!(pose.get("e13").and_then(Value::as_str), Some("3"));
        assert_eq!(pose.get("e23").and_then(Value::as_str), Some("4"));
        // Blend shapes emit only the non-zero delta vertex (index 1).
        let shape_verts = mesh_doc
            .body
            .get("m_Shapes")
            .and_then(|s| s.get("vertices"))
            .and_then(Value::as_seq)
            .unwrap();
        assert_eq!(shape_verts.len(), 1);
        assert_eq!(shape_verts[0].get("index").and_then(Value::as_i64), Some(1));
    }

    #[test]
    fn documents_for_bundle_guards_nan_and_inf_bounds_on_all_axes() {
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{FileId, ModelMesh, ModelSettings};
        let settings = ModelSettings::read(&Value::Null);
        let mesh = ModelMesh {
            name: "NanMesh".to_string(),
            file_id: FileId {
                id: 4300000,
                source: FileIdSource::Fixed,
            },
            positions: vec![
                [f32::NAN, 0.0, 0.0],
                [1.0, f32::INFINITY, 0.0],
                [0.0, 1.0, f32::NAN],
            ],
            normals: Vec::new(),
            tangents: Vec::new(),
            uvs: Vec::new(),
            colors: Vec::new(),
            submeshes: vec![vec![0, 1, 2]],
            bone_weights: Vec::new(),
            bind_poses: Vec::new(),
            bounds_min: [0.0, f32::NAN, 0.0],
            bounds_max: [1.0, 1.0, f32::INFINITY],
            blend_shapes: Vec::new(),
        };
        let model = unbound_assets::ImportedModel {
            name: "NanMesh".to_string(),
            settings,
            nodes: Vec::new(),
            meshes: vec![mesh],
            materials: Vec::new(),
            clips: Vec::new(),
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };
        let guid = unbound_yaml::Guid::parse("44444444444444444444444444444444").unwrap();
        let db = unbound_project::AssetDb::default();
        let mut res_s = Vec::new();
        let docs = super::documents_for_bundle(
            guid,
            "Assets/NanMesh.fbx",
            &model,
            &db,
            "CAB-nan/CAB-nan.resS",
            &mut res_s,
            None,
        );
        let mesh_doc = docs
            .iter()
            .find(|d| d.class_id == super::MESH)
            .expect("mesh doc");
        for aabb in [
            mesh_doc.body.get("m_LocalAABB").unwrap(),
            mesh_doc
                .body
                .get("m_SubMeshes")
                .and_then(Value::as_seq)
                .unwrap()[0]
                .get("localAABB")
                .unwrap(),
        ] {
            for field in ["m_Center", "m_Extent"] {
                let v = aabb.get(field).unwrap();
                for axis in ["x", "y", "z"] {
                    let s = v.get(axis).and_then(Value::as_str).unwrap();
                    assert_eq!(s, "0", "{field}.{axis} must be finite 0, got {s}");
                }
            }
        }
    }

    #[test]
    #[ignore]
    fn bench_runtime_opt_models_mesh_json_and_base64() {
        use std::time::Instant;
        let vcount = 50_000usize;
        let mesh = unbound_assets::model::ModelMesh {
            file_id: unbound_assets::model::FileId {
                id: 4300000,
                source: unbound_assets::meta::FileIdSource::Fixed,
            },
            name: "BenchMesh".into(),
            positions: (0..vcount)
                .map(|i| [i as f32 * 0.01, (i % 97) as f32, -1.5])
                .collect(),
            normals: vec![[0.0, 1.0, 0.0]; vcount],
            tangents: vec![[1.0, 0.0, 0.0, 1.0]; vcount],
            uvs: vec![vec![[0.5, 0.25]; vcount], vec![[0.1, 0.9]; vcount]],
            colors: vec![[1.0, 0.5, 0.25, 1.0]; vcount],
            submeshes: vec![
                (0..150_000u32).map(|i| i % vcount as u32).collect(),
                (0..150_000u32).map(|i| (i * 3) % vcount as u32).collect(),
            ],
            bone_weights: Vec::new(),
            bind_poses: Vec::new(),
            bounds_min: [0.0; 3],
            bounds_max: [10.0; 3],
            blend_shapes: Vec::new(),
        };
        let mut samples = Vec::new();
        for _ in 0..5 {
            let t0 = Instant::now();
            let j = super::mesh_json(&mesh);
            assert_eq!(j["vertexCount"].as_u64(), Some(vcount as u64));
            samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(|a, b| a.total_cmp(b));
        let raw = vec![0x5Au8; 4 << 20];
        let mut b64_samples = Vec::new();
        for _ in 0..5 {
            let t0 = Instant::now();
            let encoded = base64(&raw);
            assert!(!encoded.is_empty());
            b64_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        b64_samples.sort_by(|a, b| a.total_cmp(b));
        eprintln!(
            "BENCH_OPT models: mesh_json_50k_med={:.2}ms base64_4MiB_med={:.2}ms",
            samples[2], b64_samples[2]
        );
    }

    #[test]
    fn models_zero_copy_base64_readable_parity_and_filename_index_tiebreaker() {
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{FileId, ModelMesh, ModelSettings};

        // 1. Zero-copy little-endian floats_base64 & u32s_base64 match manual to_le_bytes exactly,
        // including empty slices, -0.0, and explicit NaN bit patterns.
        assert_eq!(super::floats_base64::<3>(&[]), "");
        assert_eq!(super::u32s_base64(&[]), "");
        let special = [
            [0.0f32, -0.0f32, 1.5f32],
            [f32::from_bits(0x7fc0_1234), -42.25f32, f32::INFINITY],
        ];
        let mut manual_f = Vec::new();
        for item in &special {
            for v in item {
                manual_f.extend_from_slice(&v.to_le_bytes());
            }
        }
        assert_eq!(super::floats_base64(&special), base64(&manual_f));
        let idx = [0u32, 1, 2, 65537, u32::MAX];
        let mut manual_u = Vec::new();
        for i in &idx {
            manual_u.extend_from_slice(&i.to_le_bytes());
        }
        assert_eq!(super::u32s_base64(&idx), base64(&manual_u));

        // 2. isReadable parity: non-readable static mesh gets deferred metadata, whereas
        // isReadable == true MUST NOT defer so CPU mesh reads keep full parity.
        let make_model = |is_readable: bool| {
            let mut settings = ModelSettings::read(&Value::Null);
            settings.is_readable = is_readable;
            unbound_assets::ImportedModel {
                name: "ParityCube".to_string(),
                settings,
                materials: Vec::new(),
                meshes: vec![ModelMesh {
                    name: "Cube".to_string(),
                    file_id: FileId {
                        id: 4300000,
                        source: FileIdSource::Fixed,
                    },
                    positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                    normals: vec![[0.0, 0.0, 1.0]; 3],
                    tangents: Vec::new(),
                    uvs: vec![vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]],
                    colors: Vec::new(),
                    submeshes: vec![vec![0, 1, 2]],
                    bone_weights: Vec::new(),
                    bind_poses: Vec::new(),
                    bounds_min: [0.0, 0.0, 0.0],
                    bounds_max: [1.0, 1.0, 0.0],
                    blend_shapes: Vec::new(),
                }],
                nodes: Vec::new(),
                clips: Vec::new(),
                avatar: None,
                animator: None,
                lod_group: None,
                file_order: Vec::new(),
                human_description: None,
                scale: 1.0,
                warnings: Vec::new(),
                user_properties: Vec::new(),
                animated_user_properties: Vec::new(),
                takes: Vec::new(),
                root_node_name: None,
                file_id_table: Default::default(),
                read_error: None,
            }
        };
        let guid = unbound_yaml::Guid::parse("55555555555555555555555555555555").unwrap();
        let db = unbound_project::AssetDb::default();
        let unreadable_docs =
            super::documents_for_runtime(guid, "Assets/Cube.fbx", &make_model(false), &db);
        let unreadable_mesh = unreadable_docs
            .iter()
            .find(|d| d.class_id == super::MESH)
            .unwrap();
        assert_eq!(
            unreadable_mesh
                .body
                .get("m_UnboundDeferred")
                .and_then(Value::as_i64),
            Some(1)
        );
        let readable_docs =
            super::documents_for_runtime(guid, "Assets/Cube.fbx", &make_model(true), &db);
        let readable_mesh = readable_docs
            .iter()
            .find(|d| d.class_id == super::MESH)
            .unwrap();
        assert!(
            readable_mesh.body.get("m_UnboundDeferred").is_none(),
            "isReadable == true mesh must NOT be marked deferred"
        );

        // 3. FileNameIndex case-insensitive lookup & lex-smallest path tie-breaking parity.
        let dir = std::env::temp_dir().join(format!(
            "unbound-models-fnidx-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let assets = dir.join("Assets");
        std::fs::create_dir_all(assets.join("Z")).unwrap();
        std::fs::create_dir_all(assets.join("A")).unwrap();
        let g_z = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1";
        let g_a = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb2";
        std::fs::write(assets.join("Z/Tex.png"), b"").unwrap();
        std::fs::write(assets.join("Z/Tex.png.meta"), format!("guid: {g_z}\n")).unwrap();
        std::fs::write(assets.join("A/tex.PNG"), b"").unwrap();
        std::fs::write(assets.join("A/tex.PNG.meta"), format!("guid: {g_a}\n")).unwrap();
        let db_files = unbound_project::AssetDb::scan(&[unbound_project::assetdb::Root {
            dir: &assets,
            virtual_path: "Assets".into(),
        }]);
        let mut idx = super::FileNameIndex::default();
        assert_eq!(
            idx.get(&db_files, "TEX.png"),
            Some(unbound_yaml::Guid::parse(g_a).unwrap()),
            "lex-smallest path Assets/A/tex.PNG must win over Assets/Z/Tex.png"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn documents_for_bundle_mesh_compression_roundtrips_and_controls() {
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{
            BoneWeight, FileId, ModelBlendFrame, ModelBlendShape, ModelMesh, ModelSettings,
        };
        use unbound_bundle::serialized::{
            documents as read_serialized_docs, write_serialized_file,
        };

        let make_rich_mesh = |id: i64, name: &str| ModelMesh {
            name: name.to_string(),
            file_id: FileId {
                id,
                source: FileIdSource::Fixed,
            },
            positions: vec![
                [-1.5, 0.25, 2.0],
                [1.25, -0.75, 0.5],
                [0.0, 2.5, -1.0],
                [0.75, 1.0, 1.5],
            ],
            normals: vec![
                [0.0, 0.0, 1.0],
                [0.0, 0.0, -1.0],
                [0.6, 0.8, 0.0],
                [-0.36, 0.48, -0.8],
            ],
            tangents: vec![
                [1.0, 0.0, 0.0, 1.0],
                [0.0, 1.0, 0.0, -1.0],
                [0.0, -0.6, 0.8, 1.0],
                [0.6, 0.0, -0.8, -1.0],
            ],
            uvs: vec![
                vec![[0.0, 0.0], [1.0, 0.5], [0.25, 1.0], [0.75, 0.25]],
                // Tiled UV1 range > 1.0 exercises extra bit allocation.
                vec![[-2.0, 0.0], [3.5, 4.25], [1.0, -1.5], [2.25, 3.0]],
            ],
            colors: vec![
                [1.0, 0.0, 0.5, 1.0],
                [0.25, 0.75, 1.0, 0.5],
                [0.0, 0.0, 0.0, 1.0],
                [1.0, 1.0, 1.0, 0.25],
            ],
            submeshes: vec![vec![0, 1, 2], vec![0, 2, 3]],
            bone_weights: vec![
                BoneWeight {
                    bones: [3, 0, 0, 0],
                    weights: [1.0, 0.0, 0.0, 0.0],
                },
                BoneWeight {
                    bones: [1, 4, 0, 0],
                    weights: [0.6, 0.4, 0.0, 0.0],
                },
                BoneWeight {
                    bones: [0, 2, 5, 0],
                    weights: [0.5, 0.3, 0.2, 0.0],
                },
                BoneWeight {
                    bones: [2, 1, 6, 7],
                    weights: [0.25, 0.25, 0.25, 0.25],
                },
            ],
            bind_poses: vec![[
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ]],
            bounds_min: [-1.5, -0.75, -1.0],
            bounds_max: [1.25, 2.5, 2.0],
            blend_shapes: vec![ModelBlendShape {
                name: "Smile".to_string(),
                frames: vec![ModelBlendFrame {
                    weight: 100.0,
                    vertices: vec![[0.0, 0.1, 0.0], [0.0; 3], [0.0; 3], [0.0; 3]],
                    normals: Vec::new(),
                    tangents: Vec::new(),
                }],
            }],
        };

        let guid = unbound_yaml::Guid::parse("66666666666666666666666666666666").unwrap();
        let db = unbound_project::AssetDb::default();

        for (mc, pos_tol, norm_tol, uv_tol, col_tol) in [
            (1u8, 1e-4f32, 0.01f32, 5e-4f32, 0.01f32),
            (2u8, 5e-4f32, 0.03f32, 0.02f32, 0.03f32),
            (3u8, 0.02f32, 0.10f32, 0.06f32, 0.08f32),
        ] {
            let mut settings = ModelSettings::read(&Value::Null);
            settings.mesh_compression = mc;
            let src = make_rich_mesh(4300000, "RichMesh");
            let model = unbound_assets::ImportedModel {
                name: "RichModel".to_string(),
                settings,
                materials: Vec::new(),
                meshes: vec![src.clone()],
                nodes: Vec::new(),
                clips: Vec::new(),
                avatar: None,
                animator: None,
                lod_group: None,
                file_order: Vec::new(),
                human_description: None,
                scale: 1.0,
                warnings: Vec::new(),
                user_properties: Vec::new(),
                animated_user_properties: Vec::new(),
                takes: Vec::new(),
                root_node_name: None,
                file_id_table: Default::default(),
                read_error: None,
            };
            let mut res_s = Vec::new();
            let docs = super::documents_for_bundle(
                guid,
                "Assets/Rich.fbx",
                &model,
                &db,
                "CAB-test.resS",
                &mut res_s,
                None,
            );
            assert!(
                res_s.is_empty(),
                "compressed mesh (mc={mc}) must not dump uncompressed vertices into .resS"
            );
            let written = write_serialized_file("6000.0.71f1", 13, &docs, &[])
                .expect("write_serialized_file");
            let decoded_docs = read_serialized_docs(&written.bytes).expect("read_serialized_docs");
            let mesh_doc = decoded_docs
                .iter()
                .find(|d| d.class_id == super::MESH)
                .expect("mesh doc");
            assert_eq!(
                mesh_doc
                    .body
                    .get("m_MeshCompression")
                    .and_then(Value::as_i64),
                Some(mc as i64)
            );
            let parsed = unbound_assets::serialized_mesh::read_mesh(&mesh_doc.body)
                .expect("read_mesh compressed");
            assert_eq!(parsed.positions.len(), src.positions.len());
            for (got, want) in parsed.positions.iter().zip(&src.positions) {
                for k in 0..3 {
                    assert!(
                        (got[k] - want[k]).abs() <= pos_tol,
                        "mc={mc} pos[{k}] got {} want {}",
                        got[k],
                        want[k]
                    );
                }
            }
            assert_eq!(parsed.normals.len(), src.normals.len());
            for (got, want) in parsed.normals.iter().zip(&src.normals) {
                let dot = got[0] * want[0] + got[1] * want[1] + got[2] * want[2];
                assert!(
                    dot >= 1.0 - norm_tol,
                    "mc={mc} normal dot {dot} too low: got {got:?} want {want:?}"
                );
            }
            assert_eq!(parsed.tangents.len(), src.tangents.len());
            for (got, want) in parsed.tangents.iter().zip(&src.tangents) {
                assert_eq!(
                    got[3], want[3],
                    "mc={mc} tangent handedness sign must match"
                );
                let dot = got[0] * want[0] + got[1] * want[1] + got[2] * want[2];
                assert!(
                    dot >= 1.0 - norm_tol,
                    "mc={mc} tangent dot {dot} too low: got {got:?} want {want:?}"
                );
            }
            for ch in 0..2 {
                assert_eq!(parsed.uvs[ch].len(), src.uvs[ch].len());
                for (got, want) in parsed.uvs[ch].iter().zip(&src.uvs[ch]) {
                    for k in 0..2 {
                        assert!(
                            (got[k] - want[k]).abs() <= uv_tol,
                            "mc={mc} uv{ch}[{k}] got {} want {}",
                            got[k],
                            want[k]
                        );
                    }
                }
            }
            assert_eq!(parsed.colors.len(), src.colors.len());
            for (got, want) in parsed.colors.iter().zip(&src.colors) {
                for k in 0..4 {
                    assert!(
                        (got[k] - want[k]).abs() <= col_tol,
                        "mc={mc} color[{k}] got {} want {}",
                        got[k],
                        want[k]
                    );
                }
            }
            assert_eq!(parsed.bone_weights.len(), src.bone_weights.len());
            for (v, want) in src.bone_weights.iter().enumerate() {
                let sum: f32 = parsed.bone_weights[v].iter().sum();
                assert!((sum - 1.0).abs() <= 1e-4, "mc={mc} bone weights sum={sum}");
                for slot in 0..4 {
                    if want.weights[slot] > 0.0 {
                        let b = u32::from(want.bones[slot]);
                        let matched = (0..4)
                            .find(|&j| {
                                parsed.bone_indices[v][j] == b && parsed.bone_weights[v][j] > 0.0
                            })
                            .expect("matching bone index");
                        assert!(
                            (parsed.bone_weights[v][matched] - want.weights[slot]).abs() <= 0.05,
                            "mc={mc} bone {b} weight mismatch: got {} want {}",
                            parsed.bone_weights[v][matched],
                            want.weights[slot]
                        );
                    }
                }
            }
            assert_eq!(parsed.indices, vec![0, 1, 2, 0, 2, 3]);
            assert_eq!(parsed.submeshes, vec![[0, 3, 0, 0], [3, 3, 0, 0]]);
            // Blendshapes are preserved alongside compressed vertices.
            assert_eq!(
                mesh_doc
                    .body
                    .get("m_Shapes")
                    .and_then(|s| s.get("channels"))
                    .and_then(Value::as_seq)
                    .map(<[Value]>::len),
                Some(1)
            );
        }

        // Control 1: mesh_compression == 0 keeps uncompressed vertices in .resS.
        let mut settings_off = ModelSettings::read(&Value::Null);
        settings_off.mesh_compression = 0;
        let model_off = unbound_assets::ImportedModel {
            name: "Uncompressed".to_string(),
            settings: settings_off,
            materials: Vec::new(),
            meshes: vec![
                make_rich_mesh(4300000, "Included"),
                make_rich_mesh(4300002, "Excluded"),
            ],
            nodes: Vec::new(),
            clips: Vec::new(),
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };
        let mut res_s_all = Vec::new();
        let _ = super::documents_for_bundle(
            guid,
            "Assets/Uncomp.fbx",
            &model_off,
            &db,
            "CAB-all.resS",
            &mut res_s_all,
            None,
        );
        let mut res_s_one = Vec::new();
        let needed: std::collections::HashSet<i64> = [4300000].into_iter().collect();
        let docs_one = super::documents_for_bundle(
            guid,
            "Assets/Uncomp.fbx",
            &model_off,
            &db,
            "CAB-one.resS",
            &mut res_s_one,
            Some(&needed),
        );
        assert!(
            !res_s_one.is_empty() && res_s_one.len() < res_s_all.len(),
            "needed_ids filter must avoid dumping unrequested meshes into .resS"
        );
        assert_eq!(
            docs_one
                .iter()
                .filter(|d| d.class_id == super::MESH)
                .count(),
            1
        );

        // Control 2: non-finite vertex position falls back cleanly to uncompressed (m_MeshCompression == 0).
        let mut bad_mesh = make_rich_mesh(4300000, "BadVert");
        bad_mesh.positions[1][0] = f32::NAN;
        let mut settings_hi = ModelSettings::read(&Value::Null);
        settings_hi.mesh_compression = 3;
        let bad_model = unbound_assets::ImportedModel {
            name: "BadModel".to_string(),
            settings: settings_hi,
            materials: Vec::new(),
            meshes: vec![bad_mesh],
            nodes: Vec::new(),
            clips: Vec::new(),
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };
        let mut res_s_bad = Vec::new();
        let bad_docs = super::documents_for_bundle(
            guid,
            "Assets/Bad.fbx",
            &bad_model,
            &db,
            "CAB-bad.resS",
            &mut res_s_bad,
            None,
        );
        let bad_doc = bad_docs.iter().find(|d| d.class_id == super::MESH).unwrap();
        assert_eq!(
            bad_doc
                .body
                .get("m_MeshCompression")
                .and_then(Value::as_i64),
            Some(0),
            "non-finite vertex data must fall back to uncompressed streams"
        );
        assert!(!res_s_bad.is_empty());

        // Control 3: zero-weight skinned vertex falls back to uncompressed (m_MeshCompression == 0).
        let mut zero_w_mesh = make_rich_mesh(4300000, "ZeroWeight");
        zero_w_mesh.bone_weights[2].weights = [0.0; 4];
        let mut zero_w_settings = ModelSettings::read(&Value::Null);
        zero_w_settings.mesh_compression = 2;
        let zero_w_model = unbound_assets::ImportedModel {
            name: "ZeroWModel".to_string(),
            settings: zero_w_settings,
            materials: Vec::new(),
            meshes: vec![zero_w_mesh],
            nodes: Vec::new(),
            clips: Vec::new(),
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };
        let mut res_s_zw = Vec::new();
        let zw_docs = super::documents_for_bundle(
            guid,
            "Assets/ZeroW.fbx",
            &zero_w_model,
            &db,
            "CAB-zw.resS",
            &mut res_s_zw,
            None,
        );
        let zw_doc = zw_docs.iter().find(|d| d.class_id == super::MESH).unwrap();
        assert_eq!(
            zw_doc.body.get("m_MeshCompression").and_then(Value::as_i64),
            Some(0),
            "zero-weight skinned vertex must fall back to uncompressed streams"
        );
        assert!(!res_s_zw.is_empty());

        // Control 4: constant attributes (m_BitSize == 0), all-negative-Z normals
        // (m_NormalSigns m_BitSize == 0), and HDR (> 1.0) vertex colors round-trip accurately.
        let mut edge_mesh = make_rich_mesh(4300004, "ConstAndHdr");
        edge_mesh.positions = vec![[2.5, 2.5, 2.5]; 4];
        edge_mesh.normals = vec![[0.0, 0.0, -1.0]; 4];
        edge_mesh.colors = vec![
            [2.0, 0.5, 0.0, 1.0],
            [0.0, 3.0, 0.25, 1.0],
            [1.5, 1.5, 1.5, 1.0],
            [0.25, 0.0, 2.5, 0.5],
        ];
        let mut edge_settings = ModelSettings::read(&Value::Null);
        edge_settings.mesh_compression = 1;
        let edge_model = unbound_assets::ImportedModel {
            name: "EdgeModel".to_string(),
            settings: edge_settings,
            materials: Vec::new(),
            meshes: vec![edge_mesh.clone()],
            nodes: Vec::new(),
            clips: Vec::new(),
            avatar: None,
            animator: None,
            lod_group: None,
            file_order: Vec::new(),
            human_description: None,
            scale: 1.0,
            warnings: Vec::new(),
            user_properties: Vec::new(),
            animated_user_properties: Vec::new(),
            takes: Vec::new(),
            root_node_name: None,
            file_id_table: Default::default(),
            read_error: None,
        };
        let mut res_s_edge = Vec::new();
        let edge_docs = super::documents_for_bundle(
            guid,
            "Assets/Edge.fbx",
            &edge_model,
            &db,
            "CAB-edge.resS",
            &mut res_s_edge,
            None,
        );
        // Control 5: mixed compressed + uncompressed Mesh in the SAME SerializedFile.
        let mut uncomp_doc = docs_one
            .iter()
            .find(|d| d.class_id == super::MESH)
            .cloned()
            .unwrap();
        let mut comp_doc = edge_docs
            .iter()
            .find(|d| d.class_id == super::MESH)
            .cloned()
            .unwrap();
        uncomp_doc.file_id = 100;
        comp_doc.file_id = 101;
        let mixed_written = write_serialized_file("6000.0.71f1", 13, &[uncomp_doc, comp_doc], &[])
            .expect("write mixed meshes");
        let mixed_bundle = unbound_bundle::bundle::Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![
                unbound_bundle::bundle::BundleFile {
                    path: "CAB-mixed".to_string(),
                    flags: unbound_bundle::bundle::NODE_SERIALIZED,
                    data: mixed_written.bytes,
                },
                unbound_bundle::bundle::BundleFile {
                    path: "CAB-one.resS".to_string(),
                    flags: 0,
                    data: res_s_one,
                },
            ],
        };
        let (packed_mixed, crc_mixed) = mixed_bundle.write_with_compression(2, false).unwrap();
        let archive_mixed =
            unbound_assets::bundle::Archive::open_slice(&packed_mixed, crc_mixed).unwrap();
        let mixed_decoded = archive_mixed.documents("CAB-mixed").unwrap();
        let dec_uncomp = mixed_decoded.iter().find(|d| d.file_id == 100).unwrap();
        let dec_comp = mixed_decoded.iter().find(|d| d.file_id == 101).unwrap();
        let parsed_uncomp = unbound_assets::serialized_mesh::read_mesh(&dec_uncomp.body)
            .expect("uncompressed mesh in mixed file must stay intact");
        assert_eq!(parsed_uncomp.positions.len(), 4);
        assert_eq!(parsed_uncomp.positions[0], [-1.5, 0.25, 2.0]);
        assert_eq!(parsed_uncomp.indices, vec![0, 1, 2, 0, 2, 3]);

        let parsed_edge = unbound_assets::serialized_mesh::read_mesh(&dec_comp.body)
            .expect("compressed edge mesh in mixed file");
        assert_eq!(parsed_edge.positions, vec![[2.5, 2.5, 2.5]; 4]);
        for n in &parsed_edge.normals {
            assert!(
                (n[2] - (-1.0)).abs() <= 1e-3,
                "all-negative-Z normal must stay -Z (m_BitSize==0 signs), got {n:?}"
            );
        }
        assert!(
            parsed_edge.colors[1][1] > 2.9,
            "HDR vertex color (>1.0) must not be clamped to UNorm8, got {:?}",
            parsed_edge.colors[1]
        );
    }

    #[test]
    fn documents_for_bundle_reduces_humanoid_clip_curves_and_compacts_keyframes() {
        use unbound_assets::meta::FileIdSource;
        use unbound_assets::model::{
            ClipMask, ClipSettings, FileId, Key, ModelClip, ModelSettings, NodeCurves,
        };

        let sample_count = 121usize;
        let sample_rate = 30.0f32;
        let const_pos: Vec<Key<3>> = (0..sample_count)
            .map(|i| Key {
                time: i as f32 / sample_rate,
                value: [1.5, -2.0, 0.25],
            })
            .collect();
        let linear_pos: Vec<Key<3>> = (0..sample_count)
            .map(|i| {
                let t = i as f32 / sample_rate;
                Key {
                    time: t,
                    value: [t * 2.0, 0.0, -t],
                }
            })
            .collect();
        // Control: non-linear sinusoidal curve must retain enough keys to evaluate accurately.
        let wave_pos: Vec<Key<3>> = (0..sample_count)
            .map(|i| {
                let t = i as f32 / sample_rate;
                Key {
                    time: t,
                    value: [(t * std::f32::consts::TAU * 0.25).sin(), 0.0, 0.0],
                }
            })
            .collect();
        let const_rot: Vec<Key<4>> = (0..sample_count)
            .map(|i| Key {
                time: i as f32 / sample_rate,
                value: [0.0, 0.0, 0.0, 1.0],
            })
            .collect();

        let make_clip = |human_key_reduction: Option<f32>| ModelClip {
            file_id: FileId {
                id: 7400000,
                source: FileIdSource::Fixed,
            },
            name: "HumanoidIdle".to_string(),
            sample_rate,
            take_start: 0.0,
            length: (sample_count - 1) as f32 / sample_rate,
            legacy: false,
            preview: false,
            wrap_mode: 0,
            loop_time: false,
            loop_blend: false,
            cycle_offset: 0.0,
            settings: ClipSettings::default(),
            curves: vec![
                NodeCurves {
                    path: "Hips/ConstBone".to_string(),
                    positions: const_pos.clone(),
                    rotations: const_rot.clone(),
                    scales: Vec::new(),
                    position_slopes: Vec::new(),
                    rotation_slopes: Vec::new(),
                    scale_slopes: Vec::new(),
                },
                NodeCurves {
                    path: "Hips/LinearBone".to_string(),
                    positions: linear_pos.clone(),
                    rotations: Vec::new(),
                    scales: Vec::new(),
                    position_slopes: Vec::new(),
                    rotation_slopes: Vec::new(),
                    scale_slopes: Vec::new(),
                },
                NodeCurves {
                    path: "Hips/WaveBone".to_string(),
                    positions: wave_pos.clone(),
                    rotations: Vec::new(),
                    scales: Vec::new(),
                    position_slopes: Vec::new(),
                    rotation_slopes: Vec::new(),
                    scale_slopes: Vec::new(),
                },
            ],
            floats: Vec::new(),
            parameters: Vec::new(),
            events: Vec::new(),
            smooth: true,
            mask: ClipMask::None,
            human_transforms: Some(vec![
                "Hips/ConstBone".to_string(),
                "Hips/LinearBone".to_string(),
                "Hips/WaveBone".to_string(),
            ]),
            human_transform_channels: Vec::new(),
            human_key_reduction,
            human_parts_off: 0,
            human_clip_range: None,
            additive_reference: Default::default(),
        };

        let guid = unbound_yaml::Guid::parse("77777777777777777777777777777777").unwrap();
        let db = unbound_project::AssetDb::default();
        let mut settings = ModelSettings::read(&Value::Null);
        settings.animation_type = 3;

        let build_clip_doc = |reduction: Option<f32>| {
            let model = unbound_assets::ImportedModel {
                name: "HumanModel".to_string(),
                settings: settings.clone(),
                materials: Vec::new(),
                meshes: Vec::new(),
                nodes: Vec::new(),
                clips: vec![make_clip(reduction)],
                avatar: None,
                animator: None,
                lod_group: None,
                file_order: Vec::new(),
                human_description: None,
                scale: 1.0,
                warnings: Vec::new(),
                user_properties: Vec::new(),
                animated_user_properties: Vec::new(),
                takes: Vec::new(),
                root_node_name: None,
                file_id_table: Default::default(),
                read_error: None,
            };
            let mut res_s = Vec::new();
            let docs = super::documents_for_bundle(
                guid,
                "Assets/Human.fbx",
                &model,
                &db,
                "CAB-h.resS",
                &mut res_s,
                None,
            );
            docs.into_iter()
                .find(|d| d.class_id == super::ANIMATION_CLIP)
                .expect("AnimationClip doc")
        };

        let pos_curve_keys = |doc: &unbound_yaml::Document, path: &str| -> Vec<Value> {
            doc.body
                .get("m_PositionCurves")
                .and_then(Value::as_seq)
                .unwrap()
                .iter()
                .find(|c| c.get("path").and_then(Value::as_str) == Some(path))
                .and_then(|c| c.get("curve"))
                .and_then(|c| c.get("m_Curve"))
                .and_then(Value::as_seq)
                .unwrap()
                .to_vec()
        };

        let eval_hermite_x = |frames: &[Value], t: f32| -> f32 {
            let f = |v: &Value, k: &str| -> f32 {
                v.get(k)
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0.0)
            };
            let fx = |v: &Value, k: &str| -> f32 {
                v.get(k)
                    .and_then(|m| m.get("x"))
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0.0)
            };
            for pair in frames.windows(2) {
                let t0 = f(&pair[0], "time");
                let t1 = f(&pair[1], "time");
                if t >= t0 - 1e-5 && t <= t1 + 1e-5 {
                    let dt = (t1 - t0).max(1e-6);
                    let u = ((t - t0) / dt).clamp(0.0, 1.0);
                    let u2 = u * u;
                    let u3 = u2 * u;
                    let p0 = fx(&pair[0], "value");
                    let p1 = fx(&pair[1], "value");
                    let m0 = fx(&pair[0], "outSlope") * dt;
                    let m1 = fx(&pair[1], "inSlope") * dt;
                    return (2.0 * u3 - 3.0 * u2 + 1.0) * p0
                        + (u3 - 2.0 * u2 + u) * m0
                        + (-2.0 * u3 + 3.0 * u2) * p1
                        + (u3 - u2) * m1;
                }
            }
            fx(frames.last().unwrap(), "value")
        };

        // 1. Optimal / KeyframeReduction enabled (human_key_reduction = Some(0.005)):
        let reduced_doc = build_clip_doc(Some(0.005));
        let const_frames = pos_curve_keys(&reduced_doc, "Hips/ConstBone");
        let linear_frames = pos_curve_keys(&reduced_doc, "Hips/LinearBone");
        let wave_frames = pos_curve_keys(&reduced_doc, "Hips/WaveBone");
        assert_eq!(
            const_frames.len(),
            2,
            "constant curve must collapse to 2 keys"
        );
        assert!(
            linear_frames.len() <= 5,
            "collinear 121-frame curve must reduce to minimal span keys, got {}",
            linear_frames.len()
        );
        for key in &linear_pos {
            let got = eval_hermite_x(&linear_frames, key.time);
            assert!(
                (got - key.value[0]).abs() <= 1e-4,
                "linear curve drift at t={}: got {got}, want {}",
                key.time,
                key.value[0]
            );
        }
        assert!(
            wave_frames.len() > 4 && wave_frames.len() < sample_count,
            "non-collinear sine wave must keep interior keys (control), got {}",
            wave_frames.len()
        );
        // Verify compact unweighted keyframes omit constant default editor/weight fields.
        let kf0 = &wave_frames[0];
        assert!(kf0.get("inWeight").is_none());
        assert!(kf0.get("outWeight").is_none());
        assert!(kf0.get("weightedMode").is_none());
        assert!(kf0.get("tangentMode").is_none());
        assert!(kf0.get("serializedVersion").is_none());
        // Verify evaluated sine wave stays within the 0.5% reduction tolerance across all 121 sample times.
        for key in &wave_pos {
            let got = eval_hermite_x(&wave_frames, key.time);
            assert!(
                (got - key.value[0]).abs() <= 0.005,
                "wave curve drift at t={}: got {got}, want {}",
                key.time,
                key.value[0]
            );
        }

        // 2. Control: compression Off (`human_key_reduction = None`) and `Some(0.0)` collapse
        // ONLY exact constant curves and preserve all animated keyframes verbatim.
        for (label, reduction) in [("None", None), ("Some(0.0)", Some(0.0))] {
            let off_doc = build_clip_doc(reduction);
            assert_eq!(
                pos_curve_keys(&off_doc, "Hips/ConstBone").len(),
                2,
                "exact constant curve collapses losslessly when reduction is {label}"
            );
            assert_eq!(
                pos_curve_keys(&off_doc, "Hips/WaveBone").len(),
                sample_count,
                "animated curve preserves all keys when reduction is {label} (control)"
            );
        }
    }
}
