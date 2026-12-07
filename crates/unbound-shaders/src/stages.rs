//! Multi-stage SPIR-V graphics shader fitting for passes that declare `#pragma geometry`,
//! `#pragma hull`, and/or `#pragma domain`.
//!
//! Ordinary vertex+fragment passes continue through [`crate::fit`] (naga -> WGSL). Passes with
//! geometry or tessellation stages compile each stage via glslang (`shaderc`) directly to SPIR-V
//! (Vulkan 1.1 SPIR-V for Vulkan, OpenGL 4.5 SPIR-V with combined image-samplers for OpenGL Core),
//! align vertex inputs, inter-stage varyings, fragment outputs, uniform blocks, textures/samplers,
//! and storage buffers to Unbound's exact pipeline layout, strip `SPV_GOOGLE_hlsl_functionality1`,
//! and attach the resulting SPIR-V blobs on [`crate::Compiled::native_stages`].

use crate::{
    BlockRange, BufferSlot, Compiled, InlineSampler, SampleKind, Scalar, StorageTextureSlot,
    TextureDim, TextureSlot, UNIFORM_BINDING_ALIGN, UNIFORM_BINDING_BYTES, Uniform, UniformBinding,
};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

const MAIN_TEXTURE: &str = "_MainTex";

// SPIR-V opcodes
const OP_NAME: u32 = 5;
const OP_MEMBER_NAME: u32 = 6;
const OP_EXTENSION: u32 = 10;
const OP_ENTRY_POINT: u32 = 15;
const OP_EXECUTION_MODE: u32 = 16;
const OP_TYPE_VOID: u32 = 19;
const OP_TYPE_BOOL: u32 = 20;
const OP_TYPE_INT: u32 = 21;
const OP_TYPE_FLOAT: u32 = 22;
const OP_TYPE_VECTOR: u32 = 23;
const OP_TYPE_MATRIX: u32 = 24;
const OP_TYPE_IMAGE: u32 = 25;
const OP_TYPE_SAMPLER: u32 = 26;
const OP_TYPE_SAMPLED_IMAGE: u32 = 27;
const OP_TYPE_ARRAY: u32 = 28;
const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
const OP_TYPE_STRUCT: u32 = 30;
const OP_TYPE_POINTER: u32 = 32;
const OP_CONSTANT: u32 = 43;
const OP_VARIABLE: u32 = 59;
const OP_DECORATE: u32 = 71;
const OP_MEMBER_DECORATE: u32 = 72;
const OP_DECORATE_STRING: u32 = 5632;
const OP_MEMBER_DECORATE_STRING: u32 = 5633;

// SPIR-V storage classes
const SC_UNIFORM_CONSTANT: u32 = 0;
const SC_INPUT: u32 = 1;
const SC_UNIFORM: u32 = 2;
const SC_OUTPUT: u32 = 3;
const SC_STORAGE_BUFFER: u32 = 12;

// SPIR-V decorations
const DEC_BLOCK: u32 = 2;
const DEC_BUFFER_BLOCK: u32 = 3;
const DEC_ARRAY_STRIDE: u32 = 6;
const DEC_MATRIX_STRIDE: u32 = 7;
const DEC_BUILTIN: u32 = 11;
const DEC_FLAT: u32 = 14;
const DEC_PATCH: u32 = 15;
const DEC_NON_WRITABLE: u32 = 24;
const DEC_LOCATION: u32 = 30;
const DEC_BINDING: u32 = 33;
const DEC_DESCRIPTOR_SET: u32 = 34;
const DEC_OFFSET: u32 = 35;
const DEC_HLSL_SEMANTIC: u32 = 5635;

const BUILTIN_VERTEX_ID: u32 = 5;
const BUILTIN_INSTANCE_ID: u32 = 6;
const BUILTIN_TESS_COORD: u32 = 13;
const BUILTIN_FRAG_DEPTH: u32 = 22;
const BUILTIN_VERTEX_INDEX: u32 = 42;
const BUILTIN_INSTANCE_INDEX: u32 = 43;
// SPIR-V ExecutionMode enum values (verified against SPIR-V 1.6 core grammar).
const EXEC_MODE_SPACING_EQUAL: u32 = 1;
const EXEC_MODE_SPACING_FRACTIONAL_EVEN: u32 = 2;
const EXEC_MODE_SPACING_FRACTIONAL_ODD: u32 = 3;
const EXEC_MODE_VERTEX_ORDER_CW: u32 = 4;
const EXEC_MODE_VERTEX_ORDER_CCW: u32 = 5;
const EXEC_MODE_POINT_MODE: u32 = 10;
const EXEC_MODE_TRIANGLES: u32 = 22;
const EXEC_MODE_QUADS: u32 = 24;
const EXEC_MODE_ISOLINES: u32 = 25;
const EXEC_MODE_OUTPUT_VERTICES: u32 = 26;

fn is_tess_eval_exec_mode(mode: u32) -> bool {
    matches!(
        mode,
        EXEC_MODE_SPACING_EQUAL
            | EXEC_MODE_SPACING_FRACTIONAL_EVEN
            | EXEC_MODE_SPACING_FRACTIONAL_ODD
            | EXEC_MODE_VERTEX_ORDER_CW
            | EXEC_MODE_VERTEX_ORDER_CCW
            | EXEC_MODE_POINT_MODE
            | EXEC_MODE_TRIANGLES
            | EXEC_MODE_QUADS
            | EXEC_MODE_ISOLINES
    )
}

/// One compiled SPIR-V graphics stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeSpirv {
    pub words: Vec<u32>,
    pub entry_point: String,
    /// OpenGL-only (`GL_ARB_gl_spirv`): `(word_index, group, binding)` of every `OpDecorate <id>
    /// Binding <n>` operand word in `words` to remap onto the OpenGL layout's flat resource slot.
    #[serde(default)]
    pub gl_binding_remaps: Vec<(usize, u32, u32)>,
}

/// Complete multi-stage SPIR-V payload stored inside [`Compiled::native_stages`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeStages {
    pub vertex: NativeSpirv,
    pub hull: Option<NativeSpirv>,
    pub domain: Option<NativeSpirv>,
    pub geometry: Option<NativeSpirv>,
    pub fragment: NativeSpirv,
    /// Input patch control point count when tessellation stages (`hull` + `domain`) are active;
    /// 0 for non-tessellated pipelines.
    pub patch_control_points: u32,
    /// OpenGL-only: `(tex_group, tex_binding, samp_group, samp_binding)` pairs used to populate
    /// `sampler_map[tex_slot] = Some(samp_slot)`.
    #[serde(default)]
    pub gl_sampler_pairs: Vec<(u32, u32, u32, u32)>,
}

/// Stage kind in pipeline order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StageKind {
    Vertex,
    Hull,
    Domain,
    Geometry,
    Fragment,
}

impl StageKind {
    /// Whether non-Patch `Input` variables of this stage are wrapped in a per-vertex array
    /// (`InputPatch<T, N>` in hull, `OutputPatch<T, N>` in domain, primitive array in geometry).
    fn array_inputs(self) -> bool {
        matches!(self, Self::Hull | Self::Domain | Self::Geometry)
    }

    /// Whether non-Patch `Output` variables of this stage are wrapped in a per-vertex array
    /// (`OutputPatch<T, N>` in hull).
    fn array_outputs(self) -> bool {
        matches!(self, Self::Hull)
    }
}

#[derive(Debug, Clone)]
enum SpvType {
    Void,
    Bool,
    Int {
        signed: bool,
    },
    Float,
    Vector {
        elem: u32,
        count: u32,
    },
    Matrix {
        col: u32,
        cols: u32,
    },
    Image {
        sampled_ty: u32,
        dim: u32,
        depth: u32,
        arrayed: u32,
        ms: u32,
        sampled: u32,
        format: u32,
    },
    Sampler,
    SampledImage {
        image_ty: u32,
    },
    Array {
        elem: u32,
        len_id: u32,
    },
    RuntimeArray,
    Struct {
        members: Vec<u32>,
    },
    Pointer {
        pointee: u32,
    },
}

struct ParsedStage {
    kind: StageKind,
    entry_point: String,
    words: Vec<u32>,
    names: HashMap<u32, String>,
    member_names: HashMap<(u32, u32), String>,
    semantics: HashMap<u32, String>,
    types: HashMap<u32, SpvType>,
    constants: HashMap<u32, u32>,
    variables: Vec<(u32, u32, u32)>, // (var_id, ptr_ty, storage_class)
    block_structs: HashSet<u32>,
    buffer_block_structs: HashSet<u32>,
    non_writable: HashSet<u32>,
    member_non_writable: HashSet<(u32, u32)>,
    builtins: HashMap<u32, u32>,
    member_builtins: HashMap<(u32, u32), u32>,
    patches: HashSet<u32>,
    locations: HashMap<u32, u32>,
    member_offsets: HashMap<(u32, u32), u32>,
    array_strides: HashMap<u32, u32>,
    member_matrix_strides: HashMap<(u32, u32), u32>,
    entry_point_id: u32,
    exec_modes: Vec<u32>,
    output_vertices: Option<u32>,
    // Rewrite tables populated during fitting:
    strip_exec_modes: HashSet<u32>,
    add_exec_modes: Vec<u32>,
    new_locations: HashMap<u32, u32>,
    new_builtins: HashMap<u32, u32>,
    add_flat: HashSet<u32>,
    /// Top-level UBO block struct_id -> byte offset delta to add to every direct member Offset.
    struct_offset_delta: HashMap<u32, u32>,
    /// Resource variable id -> (group, binding).
    resource_bindings: HashMap<u32, (u32, u32)>,
}

fn decode_str(words: &[u32]) -> String {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

impl ParsedStage {
    fn parse(kind: StageKind, entry_point: String, words: Vec<u32>) -> Result<Self> {
        let list = crate::fit::instructions(&words)?;
        let mut s = ParsedStage {
            kind,
            entry_point,
            words: Vec::new(),
            names: HashMap::new(),
            member_names: HashMap::new(),
            semantics: HashMap::new(),
            types: HashMap::new(),
            constants: HashMap::new(),
            variables: Vec::new(),
            block_structs: HashSet::new(),
            buffer_block_structs: HashSet::new(),
            non_writable: HashSet::new(),
            member_non_writable: HashSet::new(),
            builtins: HashMap::new(),
            member_builtins: HashMap::new(),
            patches: HashSet::new(),
            locations: HashMap::new(),
            member_offsets: HashMap::new(),
            array_strides: HashMap::new(),
            member_matrix_strides: HashMap::new(),
            entry_point_id: 0,
            exec_modes: Vec::new(),
            output_vertices: None,
            strip_exec_modes: HashSet::new(),
            add_exec_modes: Vec::new(),
            new_locations: HashMap::new(),
            new_builtins: HashMap::new(),
            add_flat: HashSet::new(),
            struct_offset_delta: HashMap::new(),
            resource_bindings: HashMap::new(),
        };
        for &(at, count) in &list {
            let inst = &words[at..at + count];
            let op = inst[0] & 0xffff;
            match op {
                OP_NAME if count >= 3 => {
                    s.names.insert(inst[1], decode_str(&inst[2..]));
                }
                OP_MEMBER_NAME if count >= 4 => {
                    s.member_names
                        .insert((inst[1], inst[2]), decode_str(&inst[3..]));
                }
                OP_ENTRY_POINT if count >= 4 => {
                    s.entry_point_id = inst[2];
                }
                OP_EXECUTION_MODE if count >= 3 => {
                    s.exec_modes.push(inst[2]);
                    if count >= 4 && inst[2] == EXEC_MODE_OUTPUT_VERTICES {
                        s.output_vertices = Some(inst[3]);
                    }
                }
                OP_DECORATE_STRING if count >= 4 && inst[2] == DEC_HLSL_SEMANTIC => {
                    s.semantics
                        .insert(inst[1], decode_str(&inst[3..]).to_ascii_uppercase());
                }
                OP_DECORATE if count >= 3 => match inst[2] {
                    DEC_BLOCK => {
                        s.block_structs.insert(inst[1]);
                    }
                    DEC_BUFFER_BLOCK => {
                        s.buffer_block_structs.insert(inst[1]);
                    }
                    DEC_NON_WRITABLE => {
                        s.non_writable.insert(inst[1]);
                    }
                    DEC_PATCH => {
                        s.patches.insert(inst[1]);
                    }
                    DEC_BUILTIN if count >= 4 => {
                        s.builtins.insert(inst[1], inst[3]);
                    }
                    DEC_LOCATION if count >= 4 => {
                        s.locations.insert(inst[1], inst[3]);
                    }
                    DEC_ARRAY_STRIDE if count >= 4 => {
                        s.array_strides.insert(inst[1], inst[3]);
                    }
                    _ => {}
                },
                OP_MEMBER_DECORATE if count >= 4 => match inst[3] {
                    DEC_OFFSET if count >= 5 => {
                        s.member_offsets.insert((inst[1], inst[2]), inst[4]);
                    }
                    DEC_BUILTIN if count >= 5 => {
                        s.member_builtins.insert((inst[1], inst[2]), inst[4]);
                    }
                    DEC_NON_WRITABLE => {
                        s.member_non_writable.insert((inst[1], inst[2]));
                    }
                    DEC_MATRIX_STRIDE if count >= 5 => {
                        s.member_matrix_strides.insert((inst[1], inst[2]), inst[4]);
                    }
                    _ => {}
                },
                OP_TYPE_VOID if count >= 2 => {
                    s.types.insert(inst[1], SpvType::Void);
                }
                OP_TYPE_BOOL if count >= 2 => {
                    s.types.insert(inst[1], SpvType::Bool);
                }
                OP_TYPE_INT if count >= 4 => {
                    s.types.insert(
                        inst[1],
                        SpvType::Int {
                            signed: inst[3] != 0,
                        },
                    );
                }
                OP_TYPE_FLOAT if count >= 3 => {
                    s.types.insert(inst[1], SpvType::Float);
                }
                OP_TYPE_VECTOR if count >= 4 => {
                    s.types.insert(
                        inst[1],
                        SpvType::Vector {
                            elem: inst[2],
                            count: inst[3],
                        },
                    );
                }
                OP_TYPE_MATRIX if count >= 4 => {
                    s.types.insert(
                        inst[1],
                        SpvType::Matrix {
                            col: inst[2],
                            cols: inst[3],
                        },
                    );
                }
                OP_TYPE_IMAGE if count >= 9 => {
                    s.types.insert(
                        inst[1],
                        SpvType::Image {
                            sampled_ty: inst[2],
                            dim: inst[3],
                            depth: inst[4],
                            arrayed: inst[5],
                            ms: inst[6],
                            sampled: inst[7],
                            format: inst[8],
                        },
                    );
                }
                OP_TYPE_SAMPLER if count >= 2 => {
                    s.types.insert(inst[1], SpvType::Sampler);
                }
                OP_TYPE_SAMPLED_IMAGE if count >= 3 => {
                    s.types
                        .insert(inst[1], SpvType::SampledImage { image_ty: inst[2] });
                }
                OP_TYPE_ARRAY if count >= 4 => {
                    s.types.insert(
                        inst[1],
                        SpvType::Array {
                            elem: inst[2],
                            len_id: inst[3],
                        },
                    );
                }
                OP_TYPE_RUNTIME_ARRAY if count >= 3 => {
                    s.types.insert(inst[1], SpvType::RuntimeArray);
                }
                OP_TYPE_STRUCT if count >= 2 => {
                    s.types.insert(
                        inst[1],
                        SpvType::Struct {
                            members: inst[2..].to_vec(),
                        },
                    );
                }
                OP_TYPE_POINTER if count >= 4 => {
                    s.types
                        .insert(inst[1], SpvType::Pointer { pointee: inst[3] });
                }
                OP_CONSTANT if count >= 4 => {
                    s.constants.insert(inst[2], inst[3]);
                }
                OP_VARIABLE if count >= 4 => {
                    s.variables.push((inst[2], inst[1], inst[3]));
                }
                _ => {}
            }
        }
        s.words = words;
        Ok(s)
    }

    fn pointee(&self, ptr_ty: u32) -> Option<u32> {
        match self.types.get(&ptr_ty) {
            Some(SpvType::Pointer { pointee, .. }) => Some(*pointee),
            _ => None,
        }
    }

    /// True if `var_id` is a BuiltIn variable or a BuiltIn block struct (or array thereof, such
    /// as `gl_in[]` / `gl_out[]`).
    fn is_builtin_var(&self, var_id: u32, ptr_ty: u32) -> bool {
        if self.builtins.contains_key(&var_id) {
            return true;
        }
        let Some(mut ty) = self.pointee(ptr_ty) else {
            return false;
        };
        if let Some(SpvType::Array { elem, .. }) = self.types.get(&ty) {
            ty = *elem;
        }
        if let Some(SpvType::Struct { members }) = self.types.get(&ty) {
            return (0..members.len() as u32).any(|m| self.member_builtins.contains_key(&(ty, m)));
        }
        false
    }

    /// True if the underlying scalar type of a varying is signed or unsigned integer (needs `Flat`
    /// in fragment shader inputs).
    fn is_integer_var(&self, ptr_ty: u32) -> bool {
        let Some(mut ty) = self.pointee(ptr_ty) else {
            return false;
        };
        loop {
            match self.types.get(&ty) {
                Some(SpvType::Array { elem, .. }) | Some(SpvType::Vector { elem, .. }) => {
                    ty = *elem;
                }
                Some(SpvType::Int { .. }) => return true,
                _ => return false,
            }
        }
    }

    /// Number of consecutive `Location` slots occupied by a varying variable.
    fn varying_slots(&self, ptr_ty: u32, unwrap_outer_array: bool) -> u32 {
        let Some(mut ty) = self.pointee(ptr_ty) else {
            return 1;
        };
        if unwrap_outer_array && let Some(SpvType::Array { elem, .. }) = self.types.get(&ty) {
            ty = *elem;
        }
        self.type_slots(ty).max(1)
    }

    fn type_slots(&self, ty: u32) -> u32 {
        match self.types.get(&ty) {
            Some(SpvType::Matrix { cols, .. }) => *cols,
            Some(SpvType::Array { elem, len_id }) => {
                let len = self.constants.get(len_id).copied().unwrap_or(1);
                self.type_slots(*elem) * len
            }
            Some(SpvType::Struct { members }) => members.iter().map(|&m| self.type_slots(m)).sum(),
            _ => 1,
        }
    }

    /// Scalar kind of a fragment output variable (Float, Sint, Uint).
    fn output_scalar(&self, ptr_ty: u32) -> Scalar {
        let Some(mut ty) = self.pointee(ptr_ty) else {
            return Scalar::Float;
        };
        if let Some(SpvType::Vector { elem, .. }) = self.types.get(&ty) {
            ty = *elem;
        }
        match self.types.get(&ty) {
            Some(SpvType::Int { signed: true, .. }) => Scalar::Int,
            Some(SpvType::Int { signed: false, .. }) => Scalar::Uint,
            _ => Scalar::Float,
        }
    }

    /// Byte size and uniform metadata of a UBO struct member type.
    fn describe_uniform_type(
        &self,
        ty: u32,
        struct_id: u32,
        member_idx: u32,
    ) -> Option<(Scalar, u32, u32, u32, u32, u32)> {
        // Returns (scalar, rows, columns, count, stride, total_byte_size)
        match self.types.get(&ty)? {
            SpvType::Float => Some((Scalar::Float, 1, 1, 1, 0, 4)),
            SpvType::Int { signed } => Some((
                if *signed { Scalar::Int } else { Scalar::Uint },
                1,
                1,
                1,
                0,
                4,
            )),
            SpvType::Bool => Some((Scalar::Uint, 1, 1, 1, 0, 4)),
            SpvType::Vector { elem, count } => {
                let scalar = match self.types.get(elem)? {
                    SpvType::Float => Scalar::Float,
                    SpvType::Int { signed: true } => Scalar::Int,
                    SpvType::Int { signed: false } | SpvType::Bool => Scalar::Uint,
                    _ => return None,
                };
                Some((scalar, *count, 1, 1, 0, *count * 4))
            }
            SpvType::Matrix { col, cols } => {
                let (scalar, rows) = match self.types.get(col)? {
                    SpvType::Vector { elem, count } => {
                        let s = match self.types.get(elem)? {
                            SpvType::Float => Scalar::Float,
                            SpvType::Int { signed: true } => Scalar::Int,
                            _ => Scalar::Uint,
                        };
                        (s, *count)
                    }
                    _ => return None,
                };
                let mat_stride = self
                    .member_matrix_strides
                    .get(&(struct_id, member_idx))
                    .copied()
                    .unwrap_or(16);
                Some((scalar, rows, *cols, 1, 0, mat_stride * *cols))
            }
            SpvType::Array { elem, len_id } => {
                let count = self.constants.get(len_id).copied().unwrap_or(1);
                let (scalar, rows, cols, _, _, elem_size) =
                    self.describe_uniform_type(*elem, struct_id, member_idx)?;
                let stride = self
                    .array_strides
                    .get(&ty)
                    .copied()
                    .unwrap_or_else(|| elem_size.div_ceil(16) * 16);
                Some((scalar, rows, cols, count, stride, stride * count))
            }
            _ => None,
        }
    }

    fn type_byte_size(&self, ty: u32) -> u32 {
        match self.types.get(&ty) {
            Some(SpvType::Float | SpvType::Int { .. } | SpvType::Bool) => 4,
            Some(SpvType::Vector { count, .. }) => count * 4,
            Some(SpvType::Matrix { cols, .. }) => cols * 16,
            Some(SpvType::Array { elem, len_id }) => {
                let len = self.constants.get(len_id).copied().unwrap_or(1);
                let stride = self
                    .array_strides
                    .get(&ty)
                    .copied()
                    .unwrap_or_else(|| self.type_byte_size(*elem).div_ceil(16) * 16);
                stride * len
            }
            Some(SpvType::Struct { members }) => {
                let mut max_end = 0u32;
                for (m, &m_ty) in members.iter().enumerate() {
                    let off = self
                        .member_offsets
                        .get(&(ty, m as u32))
                        .copied()
                        .unwrap_or(max_end);
                    max_end = max_end.max(off + self.type_byte_size(m_ty));
                }
                max_end.div_ceil(16) * 16
            }
            _ => 16,
        }
    }

    /// Emits rewritten SPIR-V binary: strips `SPV_GOOGLE_hlsl_functionality1` and string
    /// decorations, applies Location/BuiltIn/Flat/Offset/DescriptorSet/Binding updates, and
    /// collects OpenGL `gl_binding_remaps` when `opengl_mode` is true.
    fn emit(&self, opengl_mode: bool) -> Result<NativeSpirv> {
        let list = crate::fit::instructions(&self.words)?;
        let mut out: Vec<u32> = Vec::with_capacity(self.words.len() + 64);
        out.extend_from_slice(&self.words[..5]);

        let mut inserted_decs = false;
        let mut inserted_exec_modes = false;
        let mut emitted_locations: HashSet<u32> = HashSet::new();
        let mut emitted_builtins: HashSet<u32> = HashSet::new();
        let mut emitted_sets: HashSet<u32> = HashSet::new();
        let mut emitted_bindings: HashSet<u32> = HashSet::new();
        let mut emitted_flats: HashSet<u32> = HashSet::new();
        let mut gl_binding_remaps: Vec<(usize, u32, u32)> = Vec::new();

        let is_type_or_const_or_var = |op: u32| (19..=59).contains(&op) || op == 54;

        for &(at, count) in &list {
            let inst = &self.words[at..at + count];
            let op = inst[0] & 0xffff;

            // Strip SPV_GOOGLE_hlsl_functionality1 extension & string decorations.
            if op == OP_EXTENSION && decode_str(&inst[1..]) == "SPV_GOOGLE_hlsl_functionality1" {
                continue;
            }
            if op == OP_DECORATE_STRING || op == OP_MEMBER_DECORATE_STRING {
                continue;
            }
            if op == OP_EXECUTION_MODE && count >= 3 && self.strip_exec_modes.contains(&inst[2]) {
                continue;
            }
            if op == OP_ENTRY_POINT && !inserted_exec_modes && !self.add_exec_modes.is_empty() {
                out.extend_from_slice(inst);
                inserted_exec_modes = true;
                let ep = if self.entry_point_id != 0 {
                    self.entry_point_id
                } else if count >= 3 {
                    inst[2]
                } else {
                    0
                };
                if ep != 0 {
                    for &mode in &self.add_exec_modes {
                        out.extend_from_slice(&[(3 << 16) | OP_EXECUTION_MODE, ep, mode]);
                    }
                }
                continue;
            }

            // Before the first type/constant/global/function section, emit any missing decorations.
            if !inserted_decs && is_type_or_const_or_var(op) {
                inserted_decs = true;
                for (&id, &loc) in &self.new_locations {
                    if !emitted_locations.contains(&id) {
                        out.extend_from_slice(&[(4 << 16) | OP_DECORATE, id, DEC_LOCATION, loc]);
                    }
                }
                for (&id, &bi) in &self.new_builtins {
                    if !emitted_builtins.contains(&id) {
                        out.extend_from_slice(&[(4 << 16) | OP_DECORATE, id, DEC_BUILTIN, bi]);
                    }
                }
                for &id in &self.add_flat {
                    if !emitted_flats.contains(&id) {
                        out.extend_from_slice(&[(3 << 16) | OP_DECORATE, id, DEC_FLAT]);
                    }
                }
                for (&id, &(group, binding)) in &self.resource_bindings {
                    if !opengl_mode && !emitted_sets.contains(&id) {
                        out.extend_from_slice(&[
                            (4 << 16) | OP_DECORATE,
                            id,
                            DEC_DESCRIPTOR_SET,
                            group,
                        ]);
                    }
                    if !emitted_bindings.contains(&id) {
                        let word_idx = out.len() + 3;
                        out.extend_from_slice(&[(4 << 16) | OP_DECORATE, id, DEC_BINDING, binding]);
                        if opengl_mode {
                            gl_binding_remaps.push((word_idx, group, binding));
                        }
                    }
                }
            }

            if op == OP_DECORATE && count >= 3 {
                let id = inst[1];
                let dec = inst[2];
                match dec {
                    DEC_LOCATION if count >= 4 => {
                        if self.new_builtins.contains_key(&id) {
                            // Replaced with BuiltIn (e.g. DX9 DEPTH -> FragDepth).
                            continue;
                        }
                        let loc = self.new_locations.get(&id).copied().unwrap_or(inst[3]);
                        emitted_locations.insert(id);
                        out.extend_from_slice(&[(4 << 16) | OP_DECORATE, id, DEC_LOCATION, loc]);
                        continue;
                    }
                    DEC_BUILTIN if count >= 4 => {
                        let bi = self.new_builtins.get(&id).copied().unwrap_or(inst[3]);
                        emitted_builtins.insert(id);
                        out.extend_from_slice(&[(4 << 16) | OP_DECORATE, id, DEC_BUILTIN, bi]);
                        continue;
                    }
                    DEC_FLAT => {
                        emitted_flats.insert(id);
                    }
                    DEC_PATCH => {
                        // glslang's HLSL frontend erroneously decorates SV_DomainLocation
                        // (`BuiltIn TessCoord`) with `Patch`, which breaks Vulkan tessellation
                        // codegen on NVIDIA (TessCoord is per-vertex, not per-patch).
                        if self.builtins.get(&id) == Some(&BUILTIN_TESS_COORD) {
                            continue;
                        }
                    }
                    DEC_DESCRIPTOR_SET if count >= 4 => {
                        if opengl_mode {
                            // OpenGL SPIR-V forbids DescriptorSet decorations.
                            continue;
                        }
                        if let Some(&(group, _)) = self.resource_bindings.get(&id) {
                            emitted_sets.insert(id);
                            out.extend_from_slice(&[
                                (4 << 16) | OP_DECORATE,
                                id,
                                DEC_DESCRIPTOR_SET,
                                group,
                            ]);
                            continue;
                        }
                    }
                    DEC_BINDING if count >= 4 => {
                        if let Some(&(group, binding)) = self.resource_bindings.get(&id) {
                            emitted_bindings.insert(id);
                            let word_idx = out.len() + 3;
                            out.extend_from_slice(&[
                                (4 << 16) | OP_DECORATE,
                                id,
                                DEC_BINDING,
                                binding,
                            ]);
                            if opengl_mode {
                                gl_binding_remaps.push((word_idx, group, binding));
                            }
                            continue;
                        }
                    }
                    _ => {}
                }
            }

            if op == OP_MEMBER_DECORATE
                && count >= 5
                && inst[3] == DEC_OFFSET
                && let Some(&delta) = self.struct_offset_delta.get(&inst[1])
                && delta != 0
            {
                let mut patched = inst.to_vec();
                patched[4] += delta;
                out.extend_from_slice(&patched);
                continue;
            }

            out.extend_from_slice(inst);
        }

        Ok(NativeSpirv {
            words: out,
            entry_point: self.entry_point.clone(),
            gl_binding_remaps,
        })
    }
}

/// Normalizes an HLSL semantic for matching across stages (`TEXCOORD` -> `TEXCOORD0`, etc.).
fn normalize_semantic(sem: &str) -> String {
    let s = sem.trim().to_ascii_uppercase();
    if s.ends_with(|c: char| c.is_ascii_digit()) {
        s
    } else if matches!(
        s.as_str(),
        "POSITION"
            | "NORMAL"
            | "TANGENT"
            | "BINORMAL"
            | "COLOR"
            | "TEXCOORD"
            | "BLENDWEIGHT"
            | "BLENDINDICES"
            | "PSIZE"
            | "FOG"
            | "TESSFACTOR"
            | "INTERNALTESSPOS"
            | "SV_TARGET"
    ) {
        format!("{s}0")
    } else {
        s
    }
}

/// Vertex buffer location for a vertex input HLSL semantic (matches [`crate::fit`]).
fn vertex_input_location(sem: &str) -> Option<u32> {
    match normalize_semantic(sem).as_str() {
        "POSITION0" => Some(0),
        "NORMAL0" => Some(1),
        "TANGENT0" => Some(2),
        "COLOR0" => Some(3),
        s => s
            .strip_prefix("TEXCOORD")
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|&n| n < 8)
            .map(|n| 4 + n),
    }
}

/// Parses `N` from `InputPatch<..., N>` in a hull shader source.
fn parse_input_patch_count(source: &str) -> Option<u32> {
    let bytes = source.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = source[pos..].find("InputPatch") {
        let start = pos + rel;
        let before_ok =
            start == 0 || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
        let after = start + "InputPatch".len();
        pos = after;
        if !before_ok {
            continue;
        }
        let rest = source[after..].trim_start();
        let Some(inner) = rest.strip_prefix('<') else {
            continue;
        };
        let mut depth = 1i32;
        let mut last_comma = None;
        let mut end = None;
        for (i, ch) in inner.char_indices() {
            match ch {
                '<' => depth += 1,
                '>' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                ',' if depth == 1 => last_comma = Some(i),
                _ => {}
            }
        }
        if let (Some(comma), Some(end)) = (last_comma, end) {
            let num = inner[comma + 1..end].trim();
            if let Ok(n) = num.parse::<u32>()
                && (1..=32).contains(&n)
            {
                return Some(n);
            }
        }
    }
    None
}

fn spv_texture_dim(name: &str, dim: u32, arrayed: u32) -> Result<TextureDim> {
    // SPIR-V Dim: 0=1D, 1=2D, 2=3D, 3=Cube
    match (dim, arrayed != 0) {
        (0 | 1, false) => Ok(TextureDim::D2),
        (0 | 1, true) => Ok(TextureDim::D2Array),
        (2, false) => Ok(TextureDim::D3),
        (3, false) => Ok(TextureDim::Cube),
        (3, true) => Ok(TextureDim::CubeArray),
        _ => bail!("texture `{name}` has unsupported SPIR-V dimension ({dim}, arrayed={arrayed})"),
    }
}

fn slot_property(name: &str, is_sampler: bool) -> Option<String> {
    if !is_sampler {
        return Some(name.strip_suffix(".t").unwrap_or(name).to_string());
    }
    if let Some(tex) = name.strip_suffix(".s")
        && !tex.is_empty()
    {
        return Some(tex.to_string());
    }
    if let Some(tex) = name.strip_prefix("sampler")
        && !tex.is_empty()
    {
        return Some(tex.to_string());
    }
    if InlineSampler::from_name(name).is_some() {
        return Some(name.to_string());
    }
    None
}

/// Parses HLSL hull shader tessellation attributes (`[domain(...)]`, `[partitioning(...)]`,
/// `[outputtopology(...)]`) into SPIR-V `OpExecutionMode` values for the domain shader.
fn parse_hull_tess_modes(source: &str) -> (Option<u32>, Option<u32>, Option<u32>) {
    let find_attr = |attr: &str| -> Option<String> {
        let mut pos = 0;
        while let Some(rel) = source[pos..].find(attr) {
            let start = pos + rel + attr.len();
            pos = start;
            let rest = source[start..].trim_start();
            let Some(rest) = rest.strip_prefix('(') else {
                continue;
            };
            let rest = rest.trim_start();
            let Some(rest) = rest.strip_prefix('"') else {
                continue;
            };
            if let Some(end) = rest.find('"') {
                return Some(rest[..end].to_ascii_lowercase());
            }
        }
        None
    };
    let domain = match find_attr("domain").as_deref() {
        Some("tri") => Some(EXEC_MODE_TRIANGLES),
        Some("quad") => Some(EXEC_MODE_QUADS),
        Some("isoline") => Some(EXEC_MODE_ISOLINES),
        _ => None,
    };
    let spacing = match find_attr("partitioning").as_deref() {
        Some("integer") | Some("pow2") => Some(EXEC_MODE_SPACING_EQUAL),
        Some("fractional_even") => Some(EXEC_MODE_SPACING_FRACTIONAL_EVEN),
        Some("fractional_odd") => Some(EXEC_MODE_SPACING_FRACTIONAL_ODD),
        _ => None,
    };
    let winding = match find_attr("outputtopology").as_deref() {
        Some("triangle_cw") => Some(EXEC_MODE_VERTEX_ORDER_CW),
        Some("triangle_ccw") => Some(EXEC_MODE_VERTEX_ORDER_CCW),
        Some("point") => Some(EXEC_MODE_POINT_MODE),
        _ => None,
    };
    (domain, spacing, winding)
}

fn storage_format_name(spv_fmt: u32) -> &'static str {
    // SPIR-V ImageFormat
    match spv_fmt {
        1 => "rgba32f",
        2 => "rgba16f",
        3 => "r32f",
        4 => "rgba8",
        5 => "rgba8snorm",
        6 => "rg32f",
        7 => "rg16f",
        9 => "r16f",
        10 => "rgba16",
        12 => "rg16",
        13 => "rg8",
        14 => "r16",
        15 => "r8",
        21 => "rgba32i",
        22 => "rgba16i",
        23 => "rgba8i",
        24 => "r32i",
        25 => "rg32i",
        26 => "rg16i",
        27 => "rg8i",
        28 => "r16i",
        29 => "r8i",
        30 => "rgba32ui",
        31 => "rgba16ui",
        32 => "rgba8ui",
        33 => "r32ui",
        35 => "rg32ui",
        36 => "rg16ui",
        37 => "rg8ui",
        38 => "r16ui",
        39 => "r8ui",
        _ => "rgba8",
    }
}

/// Aligns and fits a multi-stage SPIR-V shader program (VS + optional HS/DS/GS + FS) to
/// Unbound's renderer interface and produces a [`Compiled`] record with `native_stages: Some(...)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fit_stages(
    vertex: (&[u32], &str),
    hull: Option<(&[u32], &str, &str)>, // (spv, entry, preprocessed_source)
    domain: Option<(&[u32], &str)>,
    geometry: Option<(&[u32], &str)>,
    fragment: (&[u32], &str),
    uav_registers: &HashMap<String, u32>,
    uav_texture_formats: &[(u32, String)],
    named_samplers: Option<unbound_graphics::NamedSamplers>,
    opengl_shading_language: bool,
) -> Result<Compiled> {
    if hull.is_some() != domain.is_some() {
        bail!("tessellation requires both #pragma hull and #pragma domain");
    }

    let own = |words: &[u32]| -> Result<Vec<u32>> {
        if !opengl_shading_language && named_samplers.is_none() {
            crate::samplers::own_samplers(words)
        } else {
            Ok(words.to_vec())
        }
    };

    let mut stages: Vec<ParsedStage> = Vec::with_capacity(5);
    stages.push(ParsedStage::parse(
        StageKind::Vertex,
        vertex.1.to_string(),
        own(vertex.0)?,
    )?);
    let hull_source = hull.map(|(_, _, src)| src);
    if let Some((spv, entry, _)) = hull {
        stages.push(ParsedStage::parse(
            StageKind::Hull,
            entry.to_string(),
            own(spv)?,
        )?);
    }
    if let Some((spv, entry)) = domain {
        stages.push(ParsedStage::parse(
            StageKind::Domain,
            entry.to_string(),
            own(spv)?,
        )?);
    }
    if let Some((spv, entry)) = geometry {
        stages.push(ParsedStage::parse(
            StageKind::Geometry,
            entry.to_string(),
            own(spv)?,
        )?);
    }
    stages.push(ParsedStage::parse(
        StageKind::Fragment,
        fragment.1.to_string(),
        own(fragment.0)?,
    )?);

    // 1) Patch control points & tessellation execution modes (Hull -> Domain).
    // In HLSL, `[partitioning(...)]` and `[outputtopology(...)]` live on the hull shader, while
    // SPIR-V requires Spacing*/VertexOrder*/Triangles/Quads/Isolines on the domain (tessellation
    // evaluation) shader and forbids them on the hull (tessellation control) shader.
    if let (Some(hs_idx), Some(ds_idx)) = (
        stages.iter().position(|s| s.kind == StageKind::Hull),
        stages.iter().position(|s| s.kind == StageKind::Domain),
    ) {
        let mut hs_domain = None;
        let mut hs_spacing = None;
        let mut hs_winding = None;
        let hs_modes = stages[hs_idx].exec_modes.clone();
        for m in hs_modes {
            if is_tess_eval_exec_mode(m) {
                stages[hs_idx].strip_exec_modes.insert(m);
            }
            match m {
                EXEC_MODE_TRIANGLES | EXEC_MODE_QUADS | EXEC_MODE_ISOLINES => hs_domain = Some(m),
                EXEC_MODE_SPACING_EQUAL
                | EXEC_MODE_SPACING_FRACTIONAL_EVEN
                | EXEC_MODE_SPACING_FRACTIONAL_ODD => hs_spacing = Some(m),
                EXEC_MODE_VERTEX_ORDER_CW | EXEC_MODE_VERTEX_ORDER_CCW | EXEC_MODE_POINT_MODE => {
                    hs_winding = Some(m)
                }
                _ => {}
            }
        }
        if let Some(src) = hull_source {
            let (d, sp, w) = parse_hull_tess_modes(src);
            hs_domain = hs_domain.or(d);
            hs_spacing = hs_spacing.or(sp);
            hs_winding = hs_winding.or(w);
        }
        let ds = &mut stages[ds_idx];
        let has_domain = ds.exec_modes.iter().any(|&m| {
            matches!(
                m,
                EXEC_MODE_TRIANGLES | EXEC_MODE_QUADS | EXEC_MODE_ISOLINES
            )
        });
        let has_spacing = ds.exec_modes.iter().any(|&m| {
            matches!(
                m,
                EXEC_MODE_SPACING_EQUAL
                    | EXEC_MODE_SPACING_FRACTIONAL_EVEN
                    | EXEC_MODE_SPACING_FRACTIONAL_ODD
            )
        });
        let has_winding = ds.exec_modes.iter().any(|&m| {
            matches!(
                m,
                EXEC_MODE_VERTEX_ORDER_CW | EXEC_MODE_VERTEX_ORDER_CCW | EXEC_MODE_POINT_MODE
            )
        });
        // Hull attributes override any default tessellation modes glslang emitted on Domain
        // (e.g., standalone Domain compiles emit SpacingEqual + VertexOrderCw by default).
        if let Some(m) = hs_domain {
            ds.strip_exec_modes.insert(EXEC_MODE_TRIANGLES);
            ds.strip_exec_modes.insert(EXEC_MODE_QUADS);
            ds.strip_exec_modes.insert(EXEC_MODE_ISOLINES);
            ds.add_exec_modes.push(m);
        } else if !has_domain {
            ds.add_exec_modes.push(EXEC_MODE_TRIANGLES);
        }
        if let Some(m) = hs_spacing {
            ds.strip_exec_modes.insert(EXEC_MODE_SPACING_EQUAL);
            ds.strip_exec_modes
                .insert(EXEC_MODE_SPACING_FRACTIONAL_EVEN);
            ds.strip_exec_modes.insert(EXEC_MODE_SPACING_FRACTIONAL_ODD);
            ds.add_exec_modes.push(m);
        } else if !has_spacing {
            ds.add_exec_modes.push(EXEC_MODE_SPACING_EQUAL);
        }
        // On OpenGL Core, render targets keep unflipped projection Y (bottom-up) while
        // `pipelines.rs` sets `FrontFace::Ccw` for Unity's CW front faces, so OpenGL tessellation
        // requires inverted `VertexOrderCw` <-> `VertexOrderCcw`. On Vulkan, `GL.GetGPUProjectionMatrix`
        // negates row 1 (flipping Y once before wgpu's negative-height viewport), so `VertexOrderCw`
        // directly produces front-facing `VK_FRONT_FACE_COUNTER_CLOCKWISE` triangles.
        let map_winding = |m: u32| -> u32 {
            if !opengl_shading_language {
                return m;
            }
            match m {
                EXEC_MODE_VERTEX_ORDER_CW => EXEC_MODE_VERTEX_ORDER_CCW,
                EXEC_MODE_VERTEX_ORDER_CCW => EXEC_MODE_VERTEX_ORDER_CW,
                other => other,
            }
        };
        if let Some(m) = hs_winding {
            ds.strip_exec_modes.insert(EXEC_MODE_VERTEX_ORDER_CW);
            ds.strip_exec_modes.insert(EXEC_MODE_VERTEX_ORDER_CCW);
            ds.strip_exec_modes.insert(EXEC_MODE_POINT_MODE);
            ds.add_exec_modes.push(map_winding(m));
        } else if !has_winding {
            ds.add_exec_modes
                .push(map_winding(EXEC_MODE_VERTEX_ORDER_CW));
        }
    }

    let patch_control_points = if let Some(hs) = stages.iter().find(|s| s.kind == StageKind::Hull) {
        hull_source
            .and_then(parse_input_patch_count)
            .or_else(|| {
                hs.variables.iter().find_map(|&(id, ptr, sc)| {
                    if sc != SC_INPUT || hs.is_builtin_var(id, ptr) || hs.patches.contains(&id) {
                        return None;
                    }
                    let ty = hs.pointee(ptr)?;
                    if let Some(SpvType::Array { len_id, .. }) = hs.types.get(&ty) {
                        hs.constants
                            .get(len_id)
                            .copied()
                            .filter(|&n| (1..=32).contains(&n))
                    } else {
                        None
                    }
                })
            })
            .or(hs.output_vertices)
            .unwrap_or(3)
    } else {
        0
    };

    // 2) Vertex input locations by HLSL semantic, plus OpenGL SPIR-V BuiltIn remapping.
    // glslang's HLSL frontend emits Vulkan's VertexIndex (42) / InstanceIndex (43) even under
    // TargetEnv::OpenGL, whereas GL_ARB_gl_spirv requires VertexId (5) / InstanceId (6).
    let mut vertex_inputs = false;
    let mut extra_vertex_inputs = false;
    {
        let vs = &mut stages[0];
        if opengl_shading_language {
            for (&id, &bi) in &vs.builtins {
                match bi {
                    BUILTIN_VERTEX_INDEX => {
                        vs.new_builtins.insert(id, BUILTIN_VERTEX_ID);
                    }
                    BUILTIN_INSTANCE_INDEX => {
                        vs.new_builtins.insert(id, BUILTIN_INSTANCE_ID);
                    }
                    _ => {}
                }
            }
        }
        let vars: Vec<_> = vs.variables.clone();
        for (id, ptr, sc) in vars {
            if sc != SC_INPUT || vs.is_builtin_var(id, ptr) {
                continue;
            }
            let Some(sem) = vs.semantics.get(&id) else {
                continue;
            };
            if let Some(loc) = vertex_input_location(sem) {
                vs.new_locations.insert(id, loc);
                vertex_inputs = true;
                if loc >= 8 {
                    extra_vertex_inputs = true;
                }
            }
        }
    }

    // 3) Inter-stage varying location alignment across adjacent stages.
    for pair in 0..stages.len() - 1 {
        let (left, right) = stages.split_at_mut(pair + 1);
        let prod = &mut left[pair];
        let cons = &mut right[0];
        let prod_arr = prod.kind.array_outputs();
        let cons_arr = cons.kind.array_inputs();
        let cons_is_frag = cons.kind == StageKind::Fragment;

        for is_patch in [false, true] {
            let mut prod_outs: Vec<(u32, u32, String)> = Vec::new();
            for &(id, ptr, sc) in &prod.variables {
                if sc != SC_OUTPUT
                    || prod.is_builtin_var(id, ptr)
                    || prod.patches.contains(&id) != is_patch
                {
                    continue;
                }
                let sem = prod
                    .semantics
                    .get(&id)
                    .map(|s| normalize_semantic(s))
                    .unwrap_or_else(|| {
                        format!("__LOC_{}", prod.locations.get(&id).copied().unwrap_or(0))
                    });
                prod_outs.push((id, ptr, sem));
            }
            let mut cons_ins: Vec<(u32, u32, String)> = Vec::new();
            for &(id, ptr, sc) in &cons.variables {
                if sc != SC_INPUT
                    || cons.is_builtin_var(id, ptr)
                    || cons.patches.contains(&id) != is_patch
                {
                    continue;
                }
                let sem = cons
                    .semantics
                    .get(&id)
                    .map(|s| normalize_semantic(s))
                    .unwrap_or_else(|| {
                        format!("__LOC_{}", cons.locations.get(&id).copied().unwrap_or(0))
                    });
                cons_ins.push((id, ptr, sem));
            }

            let mut next_loc = 0u32;
            let mut matched_prod: HashSet<u32> = HashSet::new();
            for &(cid, cptr, ref csem) in &cons_ins {
                let slots = cons.varying_slots(cptr, cons_arr && !is_patch);
                cons.new_locations.insert(cid, next_loc);
                if cons_is_frag && cons.is_integer_var(cptr) {
                    cons.add_flat.insert(cid);
                }
                if let Some(&(pid, _, _)) = prod_outs.iter().find(|(_, _, psem)| psem == csem) {
                    prod.new_locations.insert(pid, next_loc);
                    matched_prod.insert(pid);
                }
                next_loc += slots;
            }
            for &(pid, pptr, _) in &prod_outs {
                if !matched_prod.contains(&pid) {
                    let slots = prod.varying_slots(pptr, prod_arr && !is_patch);
                    prod.new_locations.insert(pid, next_loc);
                    next_loc += slots;
                }
            }
        }
    }

    // 4) Fragment outputs.
    let mut native_fragment_outputs: u8 = 0;
    let mut native_fragment_output_kinds: Vec<(u32, Scalar)> = Vec::new();
    let mut native_writes_depth = false;
    {
        let fs = stages.last_mut().unwrap();
        let vars: Vec<_> = fs.variables.clone();
        for (id, ptr, sc) in vars {
            if sc != SC_OUTPUT {
                continue;
            }
            if fs.builtins.get(&id) == Some(&BUILTIN_FRAG_DEPTH) {
                native_writes_depth = true;
                continue;
            }
            if fs.is_builtin_var(id, ptr) {
                continue;
            }
            let sem = fs.semantics.get(&id).map(String::as_str).unwrap_or("");
            if matches!(sem, "DEPTH" | "DEPTH0" | "SV_DEPTH") {
                fs.new_builtins.insert(id, BUILTIN_FRAG_DEPTH);
                native_writes_depth = true;
                continue;
            }
            let target_idx = sem
                .strip_prefix("SV_TARGET")
                .or_else(|| sem.strip_prefix("COLOR"))
                .and_then(|s| {
                    if s.is_empty() {
                        Some(0)
                    } else {
                        s.parse().ok()
                    }
                })
                .or_else(|| fs.locations.get(&id).copied())
                .unwrap_or(0);
            fs.new_locations.insert(id, target_idx);
            if target_idx < 8 {
                native_fragment_outputs |= 1u8 << target_idx;
            }
            native_fragment_output_kinds.push((target_idx, fs.output_scalar(ptr)));
        }
        native_fragment_output_kinds.sort_by_key(|&(loc, _)| loc);
    }

    // 5) Uniform buffers across all stages (packed into group 0 bindings 0, 2, 3, ...).
    // Binding 1 in group 0 is reserved for `_UnboundDraw`.
    let mut uniforms: Vec<Uniform> = Vec::new();
    let mut blocks: Vec<BlockRange> = Vec::new();
    let mut uniform_bindings: Vec<UniformBinding> = Vec::new();
    let mut cur_binding_idx: u32 = 0; // logical index: 0 -> binding 0, k>=1 -> binding k+1
    let mut cur_binding_start: u32 = 0;
    let mut cur_offset: u32 = 0;
    // Deduplicate identical (block_name, member_signatures) across stages.
    type BlockSig = (String, Vec<(String, u32, u32)>);
    let mut seen_blocks: HashMap<BlockSig, (u32, u32)> = HashMap::new(); // sig -> (group0_binding, delta_in_binding)

    for stage in &mut stages {
        let vars: Vec<_> = stage.variables.clone();
        for (var_id, ptr_ty, sc) in vars {
            if sc != SC_UNIFORM {
                continue;
            }
            let Some(struct_id) = stage.pointee(ptr_ty) else {
                continue;
            };
            if stage.buffer_block_structs.contains(&struct_id)
                || !stage.block_structs.contains(&struct_id)
            {
                continue;
            }
            let Some(SpvType::Struct { members }) = stage.types.get(&struct_id).cloned() else {
                continue;
            };
            let raw_name = stage
                .names
                .get(&var_id)
                .or_else(|| stage.names.get(&struct_id))
                .cloned()
                .unwrap_or_else(|| "$Globals".to_string());
            let block_name = if raw_name == "$Global" || raw_name.is_empty() {
                "$Globals".to_string()
            } else {
                raw_name
            };
            let mut sig_members = Vec::with_capacity(members.len());
            let mut block_size = 0u32;
            for (m_idx, &m_ty) in members.iter().enumerate() {
                let m_name = stage
                    .member_names
                    .get(&(struct_id, m_idx as u32))
                    .cloned()
                    .unwrap_or_default();
                let m_off = stage
                    .member_offsets
                    .get(&(struct_id, m_idx as u32))
                    .copied()
                    .unwrap_or(0);
                let m_sz = stage
                    .describe_uniform_type(m_ty, struct_id, m_idx as u32)
                    .map(|x| x.5)
                    .unwrap_or_else(|| stage.type_byte_size(m_ty));
                block_size = block_size.max(m_off + m_sz);
                sig_members.push((m_name, m_off, m_sz));
            }
            block_size = block_size.max(16).div_ceil(16) * 16;
            let sig = (block_name.clone(), sig_members);
            if let Some(&(g0_binding, delta)) = seen_blocks.get(&sig) {
                stage.resource_bindings.insert(var_id, (0, g0_binding));
                if delta != 0 {
                    stage.struct_offset_delta.insert(struct_id, delta);
                }
                continue;
            }

            if cur_offset - cur_binding_start + block_size > UNIFORM_BINDING_BYTES
                && cur_offset > cur_binding_start
            {
                let size = (cur_offset - cur_binding_start).div_ceil(16) * 16;
                uniform_bindings.push(UniformBinding {
                    offset: cur_binding_start,
                    size,
                });
                cur_offset = cur_offset.div_ceil(UNIFORM_BINDING_ALIGN) * UNIFORM_BINDING_ALIGN;
                cur_binding_start = cur_offset;
                cur_binding_idx += 1;
            }

            let g0_binding = if cur_binding_idx == 0 {
                0
            } else {
                cur_binding_idx + 1
            };
            let block_global_offset = cur_offset;
            let delta_in_binding = block_global_offset - cur_binding_start;
            cur_offset += block_size;

            blocks.push(BlockRange {
                name: block_name,
                offset: block_global_offset,
                size: block_size,
            });
            for (m_idx, &m_ty) in members.iter().enumerate() {
                let Some(m_name) = stage.member_names.get(&(struct_id, m_idx as u32)) else {
                    continue;
                };
                let m_off = stage
                    .member_offsets
                    .get(&(struct_id, m_idx as u32))
                    .copied()
                    .unwrap_or(0);
                if let Some((scalar, rows, columns, count, stride, _)) =
                    stage.describe_uniform_type(m_ty, struct_id, m_idx as u32)
                {
                    uniforms.push(Uniform {
                        name: m_name.clone(),
                        offset: block_global_offset + m_off,
                        scalar,
                        rows,
                        columns,
                        count,
                        stride,
                        unread: false,
                    });
                }
            }
            stage.resource_bindings.insert(var_id, (0, g0_binding));
            if delta_in_binding != 0 {
                stage
                    .struct_offset_delta
                    .insert(struct_id, delta_in_binding);
            }
            seen_blocks.insert(sig, (g0_binding, delta_in_binding));
        }
    }
    if cur_offset > cur_binding_start {
        uniform_bindings.push(UniformBinding {
            offset: cur_binding_start,
            size: (cur_offset - cur_binding_start).div_ceil(16) * 16,
        });
    }
    let uniform_size = uniform_bindings.last().map_or(0, |b| b.offset + b.size);

    // 6) Textures, samplers, storage buffers, and storage textures across all stages.
    type SlotKey = (String, bool); // (property_name, is_comparison)
    let mut tex_names: BTreeSet<SlotKey> = BTreeSet::new();
    let mut tex_dims: HashMap<SlotKey, TextureDim> = HashMap::new();
    let mut tex_slots: HashMap<SlotKey, TextureSlot> = HashMap::new();
    let mut buffers: Vec<BufferSlot> = Vec::new();
    let mut storage_textures: Vec<StorageTextureSlot> = Vec::new();
    let mut var_slot_keys: Vec<HashMap<u32, (SlotKey, bool)>> = vec![HashMap::new(); stages.len()];
    let mut var_buf_idx: Vec<HashMap<u32, u32>> = vec![HashMap::new(); stages.len()];
    let mut var_stex_idx: Vec<HashMap<u32, u32>> = vec![HashMap::new(); stages.len()];

    for (s_idx, stage) in stages.iter().enumerate() {
        for &(var_id, ptr_ty, sc) in &stage.variables {
            let Some(ty_id) = stage.pointee(ptr_ty) else {
                continue;
            };
            if sc == SC_STORAGE_BUFFER
                || (sc == SC_UNIFORM && stage.buffer_block_structs.contains(&ty_id))
            {
                let name = stage
                    .names
                    .get(&var_id)
                    .or_else(|| stage.names.get(&ty_id))
                    .cloned()
                    .unwrap_or_default();
                let mut read_only = stage.non_writable.contains(&var_id);
                if !read_only && let Some(SpvType::Struct { members }) = stage.types.get(&ty_id) {
                    read_only = !members.is_empty()
                        && (0..members.len() as u32)
                            .all(|m| stage.member_non_writable.contains(&(ty_id, m)));
                }
                let register = (!read_only)
                    .then(|| uav_registers.get(&name).copied())
                    .flatten();
                let idx = match buffers.iter().position(|b| b.name == name) {
                    Some(i) => {
                        buffers[i].read_only &= read_only;
                        buffers[i].register = buffers[i].register.or(register);
                        i as u32
                    }
                    None => {
                        let i = buffers.len() as u32;
                        buffers.push(BufferSlot {
                            name,
                            read_only,
                            register,
                        });
                        i
                    }
                };
                var_buf_idx[s_idx].insert(var_id, idx);
                continue;
            }
            if sc != SC_UNIFORM_CONSTANT {
                continue;
            }
            let var_name = stage.names.get(&var_id).cloned().unwrap_or_default();
            match stage.types.get(&ty_id).cloned() {
                Some(SpvType::Image {
                    sampled_ty,
                    dim,
                    depth,
                    arrayed,
                    ms,
                    sampled,
                    format,
                }) => {
                    if sampled == 2 {
                        // Storage texture (RWTexture*)
                        let dimension = spv_texture_dim(&var_name, dim, arrayed)?;
                        let register = uav_registers.get(&var_name).copied().unwrap_or(0);
                        let fmt = uav_texture_formats
                            .iter()
                            .find(|(r, _)| *r == register)
                            .map(|(_, f)| f.clone())
                            .unwrap_or_else(|| storage_format_name(format).to_string());
                        let write_only = false;
                        let idx = match storage_textures.iter().position(|st| st.name == var_name) {
                            Some(i) => i as u32,
                            None => {
                                let i = storage_textures.len() as u32;
                                storage_textures.push(StorageTextureSlot {
                                    name: var_name,
                                    dim: dimension,
                                    format: fmt,
                                    write_only,
                                    register,
                                });
                                i
                            }
                        };
                        var_stex_idx[s_idx].insert(var_id, idx);
                        continue;
                    }
                    let prop = slot_property(&var_name, false).unwrap_or_else(|| var_name.clone());
                    let key = (prop.clone(), depth == 1);
                    let dimension = spv_texture_dim(&prop, dim, arrayed)?;
                    let slot = tex_slots.entry(key.clone()).or_default();
                    slot.comparison = key.1;
                    slot.multisampled = ms != 0;
                    slot.sample = if depth == 1 {
                        SampleKind::Depth
                    } else {
                        match stage.types.get(&sampled_ty) {
                            Some(SpvType::Int { signed: true, .. }) => SampleKind::Sint,
                            Some(SpvType::Int { signed: false, .. }) => SampleKind::Uint,
                            _ => SampleKind::Float,
                        }
                    };
                    tex_dims.insert(key.clone(), dimension);
                    tex_names.insert(key.clone());
                    var_slot_keys[s_idx].insert(var_id, (key, false));
                }
                Some(SpvType::SampledImage { image_ty }) => {
                    // OpenGL combined image-sampler (`sampler2D`, or auto-combined `Texture2D + SamplerState`).
                    let Some(SpvType::Image {
                        sampled_ty,
                        dim,
                        depth,
                        arrayed,
                        ms,
                        ..
                    }) = stage.types.get(&image_ty).cloned()
                    else {
                        continue;
                    };
                    let stripped = var_name
                        .strip_prefix("sampler")
                        .filter(|s| !s.is_empty() && s.starts_with('_'))
                        .unwrap_or(&var_name);
                    let prop = stripped
                        .strip_suffix(".t")
                        .or_else(|| stripped.strip_suffix(".s"))
                        .unwrap_or(stripped)
                        .to_string();
                    let key = (prop.clone(), depth == 1);
                    let dimension = spv_texture_dim(&prop, dim, arrayed)?;
                    let slot = tex_slots.entry(key.clone()).or_default();
                    slot.comparison = key.1;
                    slot.multisampled = ms != 0;
                    slot.sampler = true;
                    slot.sample = if depth == 1 {
                        SampleKind::Depth
                    } else {
                        match stage.types.get(&sampled_ty) {
                            Some(SpvType::Int { signed: true, .. }) => SampleKind::Sint,
                            Some(SpvType::Int { signed: false, .. }) => SampleKind::Uint,
                            _ => SampleKind::Float,
                        }
                    };
                    tex_dims.insert(key.clone(), dimension);
                    tex_names.insert(key.clone());
                    var_slot_keys[s_idx].insert(var_id, (key, false));
                }
                Some(SpvType::Sampler) => {
                    let property = slot_property(&var_name, true).ok_or_else(|| {
                        anyhow!(
                            "sampler `{var_name}` is neither a texture's nor an inline sampler state"
                        )
                    })?;
                    let comparison = var_name.to_ascii_lowercase().contains("compare");
                    let key = (property.clone(), comparison);
                    let slot = tex_slots.entry(key.clone()).or_default();
                    slot.comparison = comparison;
                    slot.sampler = true;
                    if property == var_name {
                        slot.inline = InlineSampler::from_name(&var_name);
                    }
                    tex_names.insert(key.clone());
                    var_slot_keys[s_idx].insert(var_id, (key, true));
                }
                _ => {}
            }
        }
    }

    let main_key = (MAIN_TEXTURE.to_string(), false);
    let main_texture = tex_dims.get(&main_key).copied().unwrap_or(TextureDim::D2) == TextureDim::D2
        && tex_slots
            .get(&main_key)
            .is_some_and(|s| s.sample == SampleKind::Float && !s.multisampled && s.sampler)
        && !tex_names.contains(&(MAIN_TEXTURE.to_string(), true))
        && tex_names.remove(&main_key);
    let keys: Vec<SlotKey> = tex_names.into_iter().collect();

    let mut gl_sampler_pairs: Vec<(u32, u32, u32, u32)> = Vec::new();
    if opengl_shading_language {
        if main_texture {
            gl_sampler_pairs.push((2, 0, 2, 1));
        }
        for (k, key) in keys.iter().enumerate() {
            if tex_slots.get(key).is_some_and(|s| s.sampler) {
                gl_sampler_pairs.push((1, 2 * k as u32, 1, 2 * k as u32 + 1));
            }
        }
    }

    // Assign (group, binding) to every texture, sampler, buffer, and storage texture variable.
    let buf_count = buffers.len() as u32;
    for (s_idx, stage) in stages.iter_mut().enumerate() {
        for (&var_id, (key, is_sampler)) in &var_slot_keys[s_idx] {
            if main_texture && *key == main_key {
                stage
                    .resource_bindings
                    .insert(var_id, (2, if *is_sampler { 1 } else { 0 }));
            } else if let Some(k) = keys.iter().position(|x| x == key) {
                stage
                    .resource_bindings
                    .insert(var_id, (1, 2 * k as u32 + if *is_sampler { 1 } else { 0 }));
            }
        }
        for (&var_id, &idx) in &var_buf_idx[s_idx] {
            stage.resource_bindings.insert(var_id, (3, idx));
        }
        for (&var_id, &idx) in &var_stex_idx[s_idx] {
            stage.resource_bindings.insert(var_id, (3, buf_count + idx));
        }
    }

    // Emit rewritten SPIR-V binaries for every active stage.
    let mut emitted_vs = None;
    let mut emitted_hs = None;
    let mut emitted_ds = None;
    let mut emitted_gs = None;
    let mut emitted_fs = None;
    for stage in &stages {
        let spv = stage.emit(opengl_shading_language)?;
        match stage.kind {
            StageKind::Vertex => emitted_vs = Some(spv),
            StageKind::Hull => emitted_hs = Some(spv),
            StageKind::Domain => emitted_ds = Some(spv),
            StageKind::Geometry => emitted_gs = Some(spv),
            StageKind::Fragment => emitted_fs = Some(spv),
        }
    }

    let textures: Vec<String> = keys.iter().map(|(n, _)| n.clone()).collect();
    let texture_dims: Vec<TextureDim> = keys
        .iter()
        .map(|k| tex_dims.get(k).copied().unwrap_or(TextureDim::D2))
        .collect();
    let texture_slots: Vec<TextureSlot> = keys
        .iter()
        .map(|k| tex_slots.get(k).copied().unwrap_or_default())
        .collect();

    let native_stages = NativeStages {
        vertex: emitted_vs.expect("vertex stage"),
        hull: emitted_hs,
        domain: emitted_ds,
        geometry: emitted_gs,
        fragment: emitted_fs.expect("fragment stage"),
        patch_control_points,
        gl_sampler_pairs,
    };

    Ok(Compiled {
        vertex: String::new(),
        fragment: String::new(),
        vertex_entry: vertex.1.to_string(),
        fragment_entry: fragment.1.to_string(),
        uniforms,
        instanced_properties: Vec::new(),
        mesh_instance_stride: None,
        mesh_instance_uniform_scaling: false,
        mesh_instance_max_count: None,
        uniform_size,
        uniform_bindings,
        textures,
        texture_dims,
        main_texture,
        keywords: Vec::new(),
        texture_slots,
        texture_aliases: Vec::new(),
        blocks,
        buffers,
        storage_textures,
        extra_vertex_inputs,
        vertex_inputs,
        framebuffer_fetch: 0,
        native_stages: Some(native_stages),
        native_fragment_outputs,
        native_fragment_output_kinds,
        native_writes_depth,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_input_patch_control_point_count() {
        assert_eq!(
            parse_input_patch_count(
                "CP hull(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID)"
            ),
            Some(3)
        );
        assert_eq!(
            parse_input_patch_count("CP hull(InputPatch<MyType<float4>, 4> p)"),
            Some(4)
        );
        assert_eq!(parse_input_patch_count("void vert() {}"), None);
    }

    #[test]
    fn compiles_and_fits_geometry_and_tessellation_for_vulkan_and_opengl() {
        let geom_src = r#"
            cbuffer _Globals { float _HalfSize; float4x4 _MVP; };
            Texture2D _DataTex;
            SamplerState sampler_DataTex;
            StructuredBuffer<float4> _Colors;
            struct app { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2g { float4 pos : POSITION; float2 uv : TEXCOORD0; };
            struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };
            v2g vert(app v) { v2g o; o.pos = v.vertex; o.uv = v.uv; return o; }
            [maxvertexcount(4)]
            void geom(point v2g input[1], uint pid : SV_PrimitiveID, inout TriangleStream<g2f> stream) {
                float4 tc = _DataTex.SampleLevel(sampler_DataTex, input[0].uv, 0);
                float4 bc = _Colors[pid];
                for (int i = 0; i < 4; i++) {
                    g2f o;
                    o.pos = mul(_MVP, input[0].pos + float4(_HalfSize, 0, 0, 0));
                    o.col = tc * bc;
                    stream.Append(o);
                }
            }
            float4 frag(g2f i) : SV_Target { return i.col; }
        "#;
        let compiler = shaderc::Compiler::new().unwrap();
        for opengl in [false, true] {
            let compile = |kind: shaderc::ShaderKind, entry: &str, invert_y: bool| -> Vec<u32> {
                let mut o = shaderc::CompileOptions::new().unwrap();
                o.set_source_language(shaderc::SourceLanguage::HLSL);
                o.set_auto_bind_uniforms(true);
                o.set_auto_map_locations(true);
                o.set_hlsl_functionality1(true);
                o.set_hlsl_io_mapping(true);
                if opengl {
                    o.set_target_env(
                        shaderc::TargetEnv::OpenGL,
                        shaderc::EnvVersion::OpenGL4_5 as u32,
                    );
                    o.set_auto_combined_image_sampler(true);
                } else {
                    o.set_target_env(
                        shaderc::TargetEnv::Vulkan,
                        shaderc::EnvVersion::Vulkan1_1 as u32,
                    );
                    if invert_y {
                        o.set_invert_y(true);
                    }
                }
                compiler
                    .compile_into_spirv(geom_src, kind, "g.hlsl", entry, Some(&o))
                    .unwrap()
                    .as_binary()
                    .to_vec()
            };
            let vs = compile(shaderc::ShaderKind::Vertex, "vert", false);
            let gs = compile(shaderc::ShaderKind::Geometry, "geom", true);
            let fs = compile(shaderc::ShaderKind::Fragment, "frag", false);
            let compiled = fit_stages(
                (&vs, "vert"),
                None,
                None,
                Some((&gs, "geom")),
                (&fs, "frag"),
                &HashMap::new(),
                &[],
                None,
                opengl,
            )
            .unwrap();
            assert!(compiled.native_stages.is_some());
            assert!(compiled.vertex_inputs);
            assert_eq!(compiled.native_fragment_outputs, 1);
            assert!(compiled.uniforms.iter().any(|u| u.name == "_HalfSize"));
            assert!(compiled.uniforms.iter().any(|u| u.name == "_MVP"));
            assert!(compiled.textures.iter().any(|t| t == "_DataTex"));
            assert!(
                compiled
                    .buffers
                    .iter()
                    .any(|b| b.name == "_Colors" && b.read_only)
            );
            let ns = compiled.native_stages.unwrap();
            assert!(ns.geometry.is_some());
            assert_eq!(ns.patch_control_points, 0);
            if opengl {
                assert!(!ns.geometry.unwrap().gl_binding_remaps.is_empty());
                assert!(!ns.gl_sampler_pairs.is_empty());
            }
        }
    }

    #[test]
    fn remaps_opengl_vertex_id_and_tessellation_execution_modes_and_sampler2d() {
        let compiler = shaderc::Compiler::new().unwrap();
        let compile =
            |src: &str, kind: shaderc::ShaderKind, entry: &str, opengl: bool| -> Vec<u32> {
                let mut o = shaderc::CompileOptions::new().unwrap();
                o.set_source_language(shaderc::SourceLanguage::HLSL);
                o.set_auto_bind_uniforms(true);
                o.set_auto_map_locations(true);
                o.set_hlsl_functionality1(true);
                o.set_hlsl_io_mapping(true);
                o.set_optimization_level(shaderc::OptimizationLevel::Zero);
                if opengl {
                    o.set_target_env(
                        shaderc::TargetEnv::OpenGL,
                        shaderc::EnvVersion::OpenGL4_5 as u32,
                    );
                    o.set_auto_combined_image_sampler(true);
                } else {
                    o.set_target_env(
                        shaderc::TargetEnv::Vulkan,
                        shaderc::EnvVersion::Vulkan1_1 as u32,
                    );
                }
                compiler
                    .compile_into_spirv(src, kind, "t.hlsl", entry, Some(&o))
                    .unwrap()
                    .as_binary()
                    .to_vec()
            };

        // 1) SV_VertexID / SV_InstanceID remap to OpenGL BuiltIn VertexId (5) / InstanceId (6).
        let proc_src = r#"
            struct v2g { float4 pos : POSITION; float4 col : COLOR0; };
            struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };
            v2g vert(uint vid : SV_VertexID, uint iid : SV_InstanceID) {
                v2g o;
                o.pos = float4((float)vid, (float)iid, 0, 1);
                o.col = float4(1, 0, 0, 1);
                return o;
            }
            [maxvertexcount(3)]
            void geom(point v2g input[1], inout TriangleStream<g2f> stream) {
                g2f o; o.pos = input[0].pos; o.col = input[0].col;
                stream.Append(o); stream.Append(o); stream.Append(o);
            }
            float4 frag(g2f i) : SV_Target { return i.col; }
        "#;
        let vs_gl = compile(proc_src, shaderc::ShaderKind::Vertex, "vert", true);
        let gs_gl = compile(proc_src, shaderc::ShaderKind::Geometry, "geom", true);
        let fs_gl = compile(proc_src, shaderc::ShaderKind::Fragment, "frag", true);
        let fitted = fit_stages(
            (&vs_gl, "vert"),
            None,
            None,
            Some((&gs_gl, "geom")),
            (&fs_gl, "frag"),
            &HashMap::new(),
            &[],
            None,
            true,
        )
        .unwrap();
        let emitted_vs = ParsedStage::parse(
            StageKind::Vertex,
            "vert".into(),
            fitted.native_stages.unwrap().vertex.words,
        )
        .unwrap();
        assert!(
            emitted_vs
                .builtins
                .values()
                .any(|&b| b == BUILTIN_VERTEX_ID)
        );
        assert!(
            emitted_vs
                .builtins
                .values()
                .any(|&b| b == BUILTIN_INSTANCE_ID)
        );
        assert!(
            !emitted_vs
                .builtins
                .values()
                .any(|&b| b == BUILTIN_VERTEX_INDEX)
        );
        assert!(
            !emitted_vs
                .builtins
                .values()
                .any(|&b| b == BUILTIN_INSTANCE_INDEX)
        );

        // 2) Hull [partitioning("fractional_odd")] + [outputtopology("triangle_ccw")] override
        // Domain's default SpacingEqual / VertexOrderCw on both Vulkan and OpenGL.
        let tess_src = r#"
            struct sampler2D_f { Texture2D<float4> t; SamplerState s; };
            #define tex2Dlod(x, v) ((x).t.SampleLevel((x).s, (v).xy, (v).w))
            sampler2D_f _DispTex;
            struct CP { float4 pos : INTERNALTESSPOS; float2 uv : TEXCOORD0; };
            struct Factors { float edge[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
            struct d2f { float4 pos : SV_POSITION; float4 col : COLOR0; };
            CP vert(float4 p : POSITION, float2 uv : TEXCOORD0) { CP o; o.pos = p; o.uv = uv; return o; }
            Factors pc(InputPatch<CP, 3> p) {
                Factors f; f.edge[0]=2.5; f.edge[1]=2.5; f.edge[2]=2.5; f.inside=2.5; return f;
            }
            [domain("tri")]
            [partitioning("fractional_odd")]
            [outputtopology("triangle_ccw")]
            [patchconstantfunc("pc")]
            [outputcontrolpoints(3)]
            CP hull(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID) { return p[id]; }
            [domain("tri")]
            d2f domain(Factors f, OutputPatch<CP, 3> p, float3 b : SV_DomainLocation) {
                d2f o;
                o.pos = p[0].pos * b.x + p[1].pos * b.y + p[2].pos * b.z;
                o.col = tex2Dlod(_DispTex, float4(p[0].uv, 0, 0));
                return o;
            }
            float4 frag(d2f i) : SV_Target { return i.col; }
        "#;
        for opengl in [false, true] {
            let vs = compile(tess_src, shaderc::ShaderKind::Vertex, "vert", opengl);
            let hs = compile(tess_src, shaderc::ShaderKind::TessControl, "hull", opengl);
            let ds = compile(
                tess_src,
                shaderc::ShaderKind::TessEvaluation,
                "domain",
                opengl,
            );
            let fs = compile(tess_src, shaderc::ShaderKind::Fragment, "frag", opengl);
            let compiled = fit_stages(
                (&vs, "vert"),
                Some((&hs, "hull", tess_src)),
                Some((&ds, "domain")),
                None,
                (&fs, "frag"),
                &HashMap::new(),
                &[],
                None,
                opengl,
            )
            .unwrap();
            assert_eq!(compiled.textures, vec!["_DispTex".to_string()]);
            let ns = compiled.native_stages.unwrap();
            assert_eq!(ns.patch_control_points, 3);
            let emitted_ds =
                ParsedStage::parse(StageKind::Domain, "domain".into(), ns.domain.unwrap().words)
                    .unwrap();
            assert!(emitted_ds.exec_modes.contains(&EXEC_MODE_TRIANGLES));
            assert!(
                emitted_ds
                    .exec_modes
                    .contains(&EXEC_MODE_SPACING_FRACTIONAL_ODD)
            );
            let expected_winding = if opengl {
                EXEC_MODE_VERTEX_ORDER_CW
            } else {
                EXEC_MODE_VERTEX_ORDER_CCW
            };
            let unexpected_winding = if opengl {
                EXEC_MODE_VERTEX_ORDER_CCW
            } else {
                EXEC_MODE_VERTEX_ORDER_CW
            };
            assert!(emitted_ds.exec_modes.contains(&expected_winding));
            assert!(!emitted_ds.exec_modes.contains(&EXEC_MODE_SPACING_EQUAL));
            assert!(!emitted_ds.exec_modes.contains(&unexpected_winding));
            assert!(
                !emitted_ds
                    .patches
                    .iter()
                    .any(|id| emitted_ds.builtins.get(id) == Some(&BUILTIN_TESS_COORD))
            );
            let emitted_hs =
                ParsedStage::parse(StageKind::Hull, "hull".into(), ns.hull.unwrap().words).unwrap();
            assert!(emitted_hs.exec_modes.contains(&EXEC_MODE_OUTPUT_VERTICES));
            assert!(
                !emitted_hs
                    .exec_modes
                    .iter()
                    .any(|&m| is_tess_eval_exec_mode(m))
            );
        }
    }
}
