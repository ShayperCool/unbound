//! Uniform binding plans, override maps, device limit checks, and GPU instancing layouts.

use super::*;

/// Per-binding metadata precomputed once per compiled program for packing draw uniforms and
/// sharing both standalone bound constant buffers and pass-wide/global bindings across draws.
pub(super) struct BindingPlan {
    /// Byte offset of this binding in the program's logical uniform layout.
    pub(super) offset: u32,
    /// Byte size of this binding.
    pub(super) size: u32,
    /// If this binding holds exactly one cbuffer starting at `offset` and is not written per draw
    /// by DOTS instancing, its interned name so a constant buffer bound to it can be shared across
    /// draws.
    pub(super) standalone_block: Option<PropName>,
    /// Indices into `Compiled::blocks` lying in this binding.
    pub(super) blocks: Vec<u32>,
    /// Indices into `Compiled::uniforms` that are arrays (`stride > 0`) lying in this binding.
    pub(super) arrays: Vec<u32>,
    /// True if any uniform in this binding varies per draw (per-draw builtins, instanced
    /// properties, per-draw derived values, or DOTS instancing blocks).
    pub(super) has_per_draw_builtin: bool,
    /// True if this binding holds per-draw DOTS data (`UnityInstancingDOTS_InstanceVisibility` or
    /// `unity_DOTSInstanceData`) that varies per draw and must never be shared across draws.
    pub(super) has_per_draw_dots: bool,
    /// True if this binding contains any `UnityDOTSInstancing_*` metadata block or metadata
    /// uniform (shareable across draws sharing identical `(SharedBindingKey, props_range)`).
    pub(super) has_dots_metadata: bool,
    /// True if this binding holds solely `UnityInstancingDOTS_InstanceVisibility` and no other
    /// uniforms, allowing compact per-draw allocation sized to the active visibility prefix.
    pub(super) is_standalone_dots_visibility: bool,
    /// True if this binding holds solely a `UnityDOTSInstancing_*` metadata cbuffer and only
    /// scalar DOTS metadata uniforms, allowing submission-scoped deduplication by property range.
    pub(super) is_standalone_dots_metadata: bool,
    /// True if any uniform in this binding depends on camera/projection/screen/time state.
    pub(super) has_camera_builtin: bool,
    /// True if any uniform in this binding derives `_TexelSize` (depends on texture sizes).
    pub(super) has_texel_size: bool,
    /// True if any uniform in this binding derives `_MainTex_ST` or `_MainTex_TexelSize`.
    pub(super) has_main_tex_derived: bool,
    /// Unique stripped texture names for `_ST` / `_TexelSize` uniforms in this binding.
    pub(super) tex_derived_bases: Vec<Box<str>>,
}

/// Per-property override metadata precomputed once per compiled program so each draw override
/// resolves its affected binding mask, direct uniform target, and `_ST`/`_TexelSize` derived
/// uniform indices in a single integer-ID hash lookup without string formatting.
#[derive(Clone, Copy, Debug)]
pub(super) struct OverrideTarget {
    /// Bitmask of uniform bindings affected by an override of this property name.
    pub(super) binding_mask: u8,
    /// Bitmask of uniform bindings where this property name targets an array uniform (`stride > 0`).
    pub(super) array_binding_mask: u8,
    /// Index into `Compiled::uniforms` for a direct read non-array uniform (`u32::MAX` if none).
    pub(super) direct_uniform: u32,
    /// Index into `Compiled::uniforms` for a read `<name>_ST` uniform (`u32::MAX` if none).
    pub(super) tex_st_uniform: u32,
    /// Index into `Compiled::uniforms` for a read `<name>_TexelSize` uniform (`u32::MAX` if none).
    pub(super) tex_size_uniform: u32,
}

impl OverrideTarget {
    #[inline]
    pub(super) fn is_tex_derived_base(self) -> bool {
        self.tex_st_uniform != u32::MAX || self.tex_size_uniform != u32::MAX
    }
}

/// How a program's uniforms and cbuffers map onto its uniform bindings.
pub(super) struct ProgramBindings {
    pub(super) bindings: Vec<BindingPlan>,
    /// Interned name for each entry of `Compiled::uniforms`.
    pub(super) uniform_names: Vec<PropName>,
    /// Interned stripped texture base name for `_ST` / `_TexelSize` uniforms (`PropName::EMPTY` otherwise).
    pub(super) uniform_tex_base: Vec<PropName>,
    /// Interned name for each entry of `Compiled::blocks`.
    pub(super) block_names: Vec<PropName>,
    /// Interned name for each entry of `Compiled::textures`.
    pub(super) texture_names: Vec<PropName>,
    /// By uniform index: which binding it lies in.
    pub(super) uniform_binding: Vec<u8>,
    /// By uniform index: byte offset relative to its binding's start.
    pub(super) uniform_local_offset: Vec<u32>,
    /// Single-lookup override resolution table keyed by interned read uniform name and by stripped
    /// `_ST`/`_TexelSize` texture base name.
    pub(super) override_targets: rustc_hash::FxHashMap<PropName, OverrideTarget>,
    /// Dense `PropName::id()` lookup into `override_list` (`u16::MAX` = absent) for O(1) non-hashed
    /// lookup on the hot draw path; falls back to `override_targets` only if an ID exceeds the table.
    pub(super) override_dense: Box<[u16]>,
    pub(super) override_list: Box<[OverrideTarget]>,
    /// 512-bit prefilter over `override_targets` keys (`PropName::id() & 511`) so per-draw
    /// overrides not declared by this program are rejected without touching the hash table.
    pub(super) override_bits: [u64; 8],
    /// Upper-bound byte allocation for one draw of this program (sum of aligned binding sizes).
    pub(super) max_draw_bytes: usize,
    /// True when every DOTS metadata uniform in this program resides in a binding with
    /// `is_standalone_dots_metadata == true`.
    pub(super) all_dots_metadata_standalone: bool,
    /// True when every DOTS metadata uniform in this program resides in a binding `<
    /// MAX_UNIFORM_BINDINGS` without `has_per_draw_dots`, so all metadata can be prewritten and
    /// cached during `push_program_uniforms_with_hints`.
    pub(super) all_dots_metadata_cacheable: bool,
    /// Bitmask of uniform bindings (`< MAX_UNIFORM_BINDINGS`) containing DOTS metadata uniforms.
    pub(super) dots_metadata_mask: u8,
    /// When this program has exactly one standalone `UnityInstancingDOTS_InstanceVisibility`
    /// binding (`< MAX_UNIFORM_BINDINGS`) and no other per-draw DOTS bindings, stores its binding
    /// index so consecutive/repeated DOTS draws can reuse all other binding offsets in O(1).
    pub(super) standalone_dots_vis_binding: Option<u8>,
}

impl ProgramBindings {
    pub(super) fn of(program: &Compiled, plan: &[Source]) -> ProgramBindings {
        let mut bindings: Vec<BindingPlan> = if !program.uniform_bindings.is_empty() {
            program
                .uniform_bindings
                .iter()
                .map(|b| BindingPlan {
                    offset: b.offset,
                    size: b.size,
                    standalone_block: None,
                    blocks: Vec::new(),
                    arrays: Vec::new(),
                    has_per_draw_builtin: false,
                    has_per_draw_dots: false,
                    has_dots_metadata: false,
                    is_standalone_dots_visibility: false,
                    is_standalone_dots_metadata: false,
                    has_camera_builtin: false,
                    has_texel_size: false,
                    has_main_tex_derived: false,
                    tex_derived_bases: Vec::new(),
                })
                .collect()
        } else if program.uniform_size > 0 {
            vec![BindingPlan {
                offset: 0,
                size: program.uniform_size,
                standalone_block: None,
                blocks: Vec::new(),
                arrays: Vec::new(),
                has_per_draw_builtin: false,
                has_per_draw_dots: false,
                has_dots_metadata: false,
                is_standalone_dots_visibility: false,
                is_standalone_dots_metadata: false,
                has_camera_builtin: false,
                has_texel_size: false,
                has_main_tex_derived: false,
                tex_derived_bases: Vec::new(),
            }]
        } else {
            Vec::new()
        };

        let binding_for = |bindings: &[BindingPlan], offset: u32| -> Option<usize> {
            bindings
                .iter()
                .position(|b| offset >= b.offset && offset < b.offset + b.size)
        };

        let block_names: Vec<PropName> = program
            .blocks
            .iter()
            .map(|b| PropName::intern(&b.name))
            .collect();
        for (i, block) in program.blocks.iter().enumerate() {
            if let Some(k) = binding_for(&bindings, block.offset) {
                bindings[k].blocks.push(i as u32);
                if crate::dots::DotsLayout::is_metadata_block(&block.name) {
                    bindings[k].has_per_draw_builtin = true;
                    bindings[k].has_dots_metadata = true;
                } else if crate::dots::DotsLayout::uses_block(&block.name) {
                    bindings[k].has_per_draw_builtin = true;
                    bindings[k].has_per_draw_dots = true;
                } else if GpuInstancingLayout::uses_block(&block.name) {
                    bindings[k].has_per_draw_builtin = true;
                }
            }
        }
        for b in &mut bindings {
            if b.blocks.len() == 1 {
                let bi = b.blocks[0] as usize;
                let block = &program.blocks[bi];
                if block.offset == b.offset
                    && !crate::dots::DotsLayout::uses_block(&block.name)
                    && !GpuInstancingLayout::uses_block(&block.name)
                {
                    b.standalone_block = Some(block_names[bi]);
                }
            }
        }

        let uniform_names: Vec<PropName> = program
            .uniforms
            .iter()
            .map(|u| PropName::intern(&u.name))
            .collect();
        let uniform_tex_base: Vec<PropName> = program
            .uniforms
            .iter()
            .map(|u| {
                u.name
                    .strip_suffix("_ST")
                    .or_else(|| u.name.strip_suffix("_TexelSize"))
                    .map(PropName::intern)
                    .unwrap_or(PropName::EMPTY)
            })
            .collect();
        let texture_names: Vec<PropName> = program
            .textures
            .iter()
            .map(|t| PropName::intern(t))
            .collect();
        let mut uniform_binding = Vec::with_capacity(program.uniforms.len());
        let mut uniform_local_offset = Vec::with_capacity(program.uniforms.len());
        let mut override_targets: rustc_hash::FxHashMap<PropName, OverrideTarget> =
            Default::default();
        for (i, u) in program.uniforms.iter().enumerate() {
            let prop = uniform_names[i];
            let k = binding_for(&bindings, u.offset).unwrap_or(0);
            let local = bindings
                .get(k)
                .map_or(u.offset, |b| u.offset.saturating_sub(b.offset));
            uniform_binding.push(k as u8);
            uniform_local_offset.push(local);
            if u.unread {
                if let Some(entry) = override_targets.get_mut(&prop) {
                    entry.direct_uniform = u32::MAX;
                }
                let base_prop = uniform_tex_base[i];
                if base_prop != PropName::EMPTY
                    && let Some(entry) = override_targets.get_mut(&base_prop)
                {
                    if u.name.ends_with("_ST") {
                        entry.tex_st_uniform = u32::MAX;
                    } else {
                        entry.tex_size_uniform = u32::MAX;
                    }
                }
                continue;
            }
            let bit = if k < MAX_UNIFORM_BINDINGS {
                1u8 << k
            } else {
                0
            };
            let direct = if u.count == 1 && u.stride == 0 {
                i as u32
            } else {
                u32::MAX
            };
            let entry = override_targets.entry(prop).or_insert(OverrideTarget {
                binding_mask: 0,
                array_binding_mask: 0,
                direct_uniform: u32::MAX,
                tex_st_uniform: u32::MAX,
                tex_size_uniform: u32::MAX,
            });
            entry.binding_mask |= bit;
            if u.stride > 0 {
                entry.array_binding_mask |= bit;
            }
            entry.direct_uniform = direct;
            if let Some(b) = bindings.get_mut(k) {
                if u.stride > 0 {
                    b.arrays.push(i as u32);
                }
                if let Some(source) = plan.get(i) {
                    match source {
                        Source::Builtin { which, .. } => {
                            if which.is_per_draw() {
                                b.has_per_draw_builtin = true;
                            } else {
                                b.has_camera_builtin = true;
                            }
                        }
                        Source::Named => {}
                    }
                }
                if u.name == SPRITE_COLOR || program.instanced_properties.contains(&u.name) {
                    b.has_per_draw_builtin = true;
                }
                if crate::dots::DotsLayout::is_metadata_uniform(&u.name) {
                    b.has_per_draw_builtin = true;
                    b.has_dots_metadata = true;
                }
                if let Some(base) = u
                    .name
                    .strip_suffix("_ST")
                    .or_else(|| u.name.strip_suffix("_TexelSize"))
                {
                    let is_texel_size = u.name.ends_with("_TexelSize");
                    if is_texel_size {
                        b.has_texel_size = true;
                    }
                    if base == "_MainTex" {
                        b.has_main_tex_derived = true;
                    }
                    if !b
                        .tex_derived_bases
                        .iter()
                        .any(|existing| &**existing == base)
                    {
                        b.tex_derived_bases.push(base.into());
                    }
                    let base_entry =
                        override_targets
                            .entry(uniform_tex_base[i])
                            .or_insert(OverrideTarget {
                                binding_mask: 0,
                                array_binding_mask: 0,
                                direct_uniform: u32::MAX,
                                tex_st_uniform: u32::MAX,
                                tex_size_uniform: u32::MAX,
                            });
                    base_entry.binding_mask |= bit;
                    if is_texel_size {
                        base_entry.tex_size_uniform = i as u32;
                    } else {
                        base_entry.tex_st_uniform = i as u32;
                    }
                }
            }
        }

        let mut override_bits = [0u64; 8];
        let mut max_dense_id = 0usize;
        for &prop in override_targets.keys() {
            let id = prop.id() as usize;
            let bidx = id & 511;
            override_bits[bidx >> 6] |= 1u64 << (bidx & 63);
            if id < 8192 {
                max_dense_id = max_dense_id.max(id + 1);
            }
        }
        let mut override_list = Vec::with_capacity(override_targets.len());
        let mut override_dense = vec![u16::MAX; max_dense_id];
        if override_targets.len() < u16::MAX as usize {
            for (&prop, &target) in &override_targets {
                let id = prop.id() as usize;
                if id < override_dense.len() {
                    let idx = override_list.len() as u16;
                    override_list.push(target);
                    override_dense[id] = idx;
                }
            }
        } else {
            override_dense.clear();
        }

        for (k, b) in bindings.iter_mut().enumerate() {
            if b.blocks.len() == 1 {
                let bi = b.blocks[0] as usize;
                let block = &program.blocks[bi];
                if block.offset == b.offset && block.size == b.size {
                    if crate::dots::DotsLayout::is_visibility_block(&block.name)
                        && program.uniforms.iter().enumerate().all(|(i, u)| {
                            uniform_binding[i] as usize != k
                                || u.name == "unity_DOTSVisibleInstances"
                        })
                    {
                        b.is_standalone_dots_visibility = true;
                    } else if crate::dots::DotsLayout::is_metadata_block(&block.name)
                        && program.uniforms.iter().enumerate().all(|(i, u)| {
                            uniform_binding[i] as usize != k
                                || (u.count == 1
                                    && u.rows * u.columns == 1
                                    && crate::dots::DotsLayout::is_metadata_uniform(&u.name))
                        })
                    {
                        b.is_standalone_dots_metadata = true;
                    }
                }
            }
        }
        let all_dots_metadata_standalone = program.uniforms.iter().enumerate().all(|(i, u)| {
            if u.count == 1
                && u.rows * u.columns == 1
                && crate::dots::DotsLayout::is_metadata_uniform(&u.name)
            {
                bindings
                    .get(uniform_binding[i] as usize)
                    .is_some_and(|b| b.is_standalone_dots_metadata)
            } else {
                true
            }
        });
        let mut dots_metadata_mask = 0u8;
        for (k, b) in bindings.iter().enumerate() {
            if b.has_dots_metadata && k < MAX_UNIFORM_BINDINGS {
                dots_metadata_mask |= 1u8 << k;
            }
        }
        let all_dots_metadata_cacheable = program.uniforms.iter().enumerate().all(|(i, u)| {
            if u.count == 1
                && u.rows * u.columns == 1
                && crate::dots::DotsLayout::is_metadata_uniform(&u.name)
            {
                let k = uniform_binding[i] as usize;
                k < MAX_UNIFORM_BINDINGS && bindings.get(k).is_some_and(|b| !b.has_per_draw_dots)
            } else {
                true
            }
        });

        let mut standalone_dots_vis_binding: Option<u8> = None;
        let mut standalone_vis_valid = bindings.len() <= MAX_UNIFORM_BINDINGS;
        for (k, b) in bindings.iter().enumerate() {
            if b.is_standalone_dots_visibility {
                if standalone_dots_vis_binding.is_some() || k >= MAX_UNIFORM_BINDINGS {
                    standalone_vis_valid = false;
                } else {
                    standalone_dots_vis_binding = Some(k as u8);
                }
            } else if b.has_per_draw_dots {
                standalone_vis_valid = false;
            }
        }
        if !standalone_vis_valid {
            standalone_dots_vis_binding = None;
        }

        let max_draw_bytes = bindings
            .iter()
            .map(|b| binding_alloc_size(b.size))
            .sum::<usize>()
            .max(DRAW_SLOT as usize);

        ProgramBindings {
            bindings,
            uniform_names,
            uniform_tex_base,
            block_names,
            texture_names,
            uniform_binding,
            uniform_local_offset,
            override_targets,
            override_dense: override_dense.into_boxed_slice(),
            override_list: override_list.into_boxed_slice(),
            override_bits,
            max_draw_bytes,
            all_dots_metadata_standalone,
            all_dots_metadata_cacheable,
            dots_metadata_mask,
            standalone_dots_vis_binding,
        }
    }

    #[inline]
    pub(super) fn find_override(&self, prop: PropName) -> Option<OverrideTarget> {
        let id = prop.id() as usize;
        if let Some(&slot) = self.override_dense.get(id) {
            if slot != u16::MAX {
                return Some(self.override_list[slot as usize]);
            }
            return None;
        }
        self.override_targets.get(&prop).copied()
    }

    pub(super) fn map_offset(&self, offsets: &DrawOffsets, logical: u32) -> Option<usize> {
        let (k, b) = self
            .bindings
            .iter()
            .enumerate()
            .find(|(_, b)| logical >= b.offset && logical < b.offset + b.size)?;
        Some(offsets.offsets[k] as usize + (logical - b.offset) as usize)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GpuInstancingFieldKind {
    ObjectToWorld,
    WorldToObject,
    LightmapST,
    LightmapIndex,
    DynamicLightmapST,
    LodFade,
    RenderingLayer,
    ShAr,
    ShAg,
    ShAb,
    ShBr,
    ShBg,
    ShBb,
    ShC,
    ProbesOcclusion,
    PrevObjectToWorld,
    PrevWorldToObject,
    TerrainPatchInstanceData,
    /// User/material `UNITY_DEFINE_INSTANCED_PROP` inside `UnityInstancing_*`: uniform index in `Compiled::uniforms`.
    CustomProp(usize),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct GpuInstancingField {
    pub(super) offset: u32,
    pub(super) stride: u32,
    pub(super) count: u32,
    pub(super) kind: GpuInstancingFieldKind,
}

/// Precomputed layout of hardware GPU instancing arrays (`INSTANCING_ON` + `GPU_INSTANCING_BATCH`).
#[derive(Debug, Default)]
pub(super) struct GpuInstancingLayout {
    pub(super) base_instance_id_offset: Option<u32>,
    pub(super) instance_count_offset: Option<u32>,
    pub(super) fields: Vec<GpuInstancingField>,
    pub(super) max_count: u32,
    pub(super) has_object_to_world: bool,
    pub(super) has_terrain_patch_data: bool,
    pub(super) has_unsupported_field: bool,
}

impl GpuInstancingLayout {
    pub(super) fn uses_block(name: &str) -> bool {
        name == "UnityDrawCallInfo" || name.starts_with("UnityInstancing_")
    }

    pub(super) fn supported_for(&self, flags: u8, count: u32) -> bool {
        if self.has_unsupported_field || count == 0 || count > self.max_count {
            return false;
        }
        if flags & crate::commands::INSTANCED_BATCH_HAS_TERRAIN_PATCH_DATA != 0 {
            self.has_terrain_patch_data
        } else {
            self.has_object_to_world
        }
    }

    pub(super) fn of(program: &Compiled) -> Self {
        let mut layout = Self {
            max_count: u32::MAX,
            ..Self::default()
        };
        let inst_blocks: Vec<(u32, u32)> = program
            .blocks
            .iter()
            .filter(|b| b.name.starts_with("UnityInstancing_"))
            .map(|b| (b.offset, b.offset.saturating_add(b.size)))
            .collect();
        for (idx, u) in program.uniforms.iter().enumerate() {
            if u.unread {
                continue;
            }
            if u.name == "unity_BaseInstanceID" {
                layout.base_instance_id_offset = Some(u.offset);
                continue;
            }
            if u.name == "unity_InstanceCount" {
                layout.instance_count_offset = Some(u.offset);
                continue;
            }
            // A motion-vector shader that reads scalar `unity_MatrixPreviousM(I)` instead of
            // instanced `unity_PrevObjectToWorldArray` cannot safely share a GPU-instanced batch.
            if (u.name == "unity_MatrixPreviousM" || u.name == "unity_MatrixPreviousMI")
                && (u.count <= 1 || u.stride == 0)
            {
                layout.has_unsupported_field = true;
                continue;
            }
            if u.count <= 1 || u.stride == 0 {
                continue;
            }
            let in_inst = inst_blocks
                .iter()
                .any(|&(s, e)| u.offset >= s && u.offset < e);
            if !in_inst {
                continue;
            }
            if u.rows == 0 || u.columns == 0 {
                layout.has_unsupported_field = true;
                continue;
            }
            let (kind, expected_dims): (GpuInstancingFieldKind, Option<(u32, u32)>) = match u
                .name
                .as_str()
            {
                "unity_ObjectToWorldArray" => {
                    layout.has_object_to_world = true;
                    (GpuInstancingFieldKind::ObjectToWorld, Some((4, 4)))
                }
                "unity_WorldToObjectArray" => (GpuInstancingFieldKind::WorldToObject, Some((4, 4))),
                "unity_LightmapSTArray" => (GpuInstancingFieldKind::LightmapST, Some((4, 1))),
                "unity_LightmapIndexArray" => (GpuInstancingFieldKind::LightmapIndex, Some((4, 1))),
                "unity_DynamicLightmapSTArray" => {
                    (GpuInstancingFieldKind::DynamicLightmapST, Some((4, 1)))
                }
                "unity_LODFadeArray" => (GpuInstancingFieldKind::LodFade, Some((2, 1))),
                "unity_RenderingLayerArray" => {
                    (GpuInstancingFieldKind::RenderingLayer, Some((1, 1)))
                }
                "unity_SHArArray" => (GpuInstancingFieldKind::ShAr, Some((4, 1))),
                "unity_SHAgArray" => (GpuInstancingFieldKind::ShAg, Some((4, 1))),
                "unity_SHAbArray" => (GpuInstancingFieldKind::ShAb, Some((4, 1))),
                "unity_SHBrArray" => (GpuInstancingFieldKind::ShBr, Some((4, 1))),
                "unity_SHBgArray" => (GpuInstancingFieldKind::ShBg, Some((4, 1))),
                "unity_SHBbArray" => (GpuInstancingFieldKind::ShBb, Some((4, 1))),
                "unity_SHCArray" => (GpuInstancingFieldKind::ShC, Some((4, 1))),
                "unity_ProbesOcclusionArray" => {
                    (GpuInstancingFieldKind::ProbesOcclusion, Some((4, 1)))
                }
                "unity_PrevObjectToWorldArray" => {
                    (GpuInstancingFieldKind::PrevObjectToWorld, Some((4, 4)))
                }
                "unity_PrevWorldToObjectArray" => {
                    (GpuInstancingFieldKind::PrevWorldToObject, Some((4, 4)))
                }
                "_TerrainPatchInstanceData" => {
                    layout.has_terrain_patch_data = true;
                    (
                        GpuInstancingFieldKind::TerrainPatchInstanceData,
                        Some((4, 1)),
                    )
                }
                "unity_RendererBounds_MinArray" | "unity_RendererBounds_MaxArray" => {
                    layout.has_unsupported_field = true;
                    continue;
                }
                _ => (GpuInstancingFieldKind::CustomProp(idx), None),
            };
            if let Some((er, ec)) = expected_dims
                && (u.rows != er || u.columns != ec)
            {
                layout.has_unsupported_field = true;
                continue;
            }
            layout.max_count = layout.max_count.min(u.count);
            layout.fields.push(GpuInstancingField {
                offset: u.offset,
                stride: u.stride,
                count: u.count,
                kind,
            });
        }
        if layout.fields.is_empty() {
            layout.max_count = 0;
        }
        layout
    }
}

/// [`ProgramUniforms::offsets`] of uniform bindings at `bindings` (none: one at 0).
pub(super) fn dynamic_offsets(
    bindings: &[u32],
    draw: u32,
) -> ([u32; MAX_UNIFORM_BINDINGS + 1], usize) {
    let mut out = [0; MAX_UNIFORM_BINDINGS + 1];
    out[0] = bindings.first().copied().unwrap_or(0);
    out[1] = draw;
    for (k, &base) in bindings.iter().enumerate().skip(1) {
        out[k + 1] = base;
    }
    (out, bindings.len().max(1) + 1)
}

/// Why a device cannot bind a program's uniform bindings: one is larger than a uniform binding
/// may be (naming its cbuffers), or there are more than the device binds beside the per-draw
/// uniform.
pub(super) fn uniform_bindings_refused(
    program: &Compiled,
    limits: &wgpu::Limits,
) -> Option<String> {
    let max_size = limits.max_uniform_buffer_binding_size;
    for binding in &program.uniform_bindings {
        if u64::from(binding.size) > u64::from(max_size) {
            let end = binding.offset + binding.size;
            let names: Vec<&str> = program
                .blocks
                .iter()
                .filter(|b| b.offset >= binding.offset && b.offset < end)
                .map(|b| b.name.as_str())
                .collect();
            return Some(format!(
                "its cbuffer{} `{}` take{} {} bytes in one uniform buffer, over the device's {max_size}",
                if names.len() == 1 { "" } else { "s" },
                names.join("`, `"),
                if names.len() == 1 { "s" } else { "" },
                binding.size,
            ));
        }
    }
    let count = program.uniform_bindings.len().max(1) as u32 + 1;
    let room = limits
        .max_uniform_buffers_per_shader_stage
        .min(limits.max_dynamic_uniform_buffers_per_pipeline_layout)
        .min(MAX_UNIFORM_BINDINGS as u32 + 1);
    (count > room).then(|| {
        format!(
            "its cbuffers take {} uniform buffers of up to {} bytes with the renderer's per-draw one, over the {room} the device binds",
            count,
            unbound_shaders::UNIFORM_BINDING_BYTES
        )
    })
}

/// The textures (and samplers) of the renderer's main texture group (`main_texture_layout`: one
/// of each, both stages), which the pipeline layout of a program that reads the main texture
/// there (`Compiled::main_texture`) carries beside its own; another program's leaves it out.
pub(super) const MAIN_TEXTURE_BINDINGS: u32 = 1;
/// The uniform a renderer's own color reaches URP's sprite shaders by (see `DrawValues::sprite_color`).
pub(super) const SPRITE_COLOR: &str = "unity_SpriteColor";

/// The bindings of each kind the main texture group adds to a program's layout.
pub(super) fn main_texture_bindings(program: &Compiled) -> u32 {
    match program.main_texture {
        true => MAIN_TEXTURE_BINDINGS,
        false => 0,
    }
}

/// Exact per-stage visibility of a program's group-1 texture, sampler, and alias bindings.
///
/// Computed once when compiling a [`Compiled`] program into a [`ProgramGpu`] by scanning WGSL
/// `@group(1) @binding(N)` declarations in `program.vertex` and `program.fragment`. This serves
/// two purposes:
/// 1. Inline-sampler-only slots (`_LinearClamp`, `s_linear_clamp_sampler`, ...) have a sampler
///    binding (`2*k + 1`) in WGSL but no texture binding (`2*k`); omitting the absent texture
///    binding avoids wasting a sampled-texture slot against tight per-stage hardware limits.
/// 2. Vertex-only textures (e.g. terrain heightmaps) and fragment-only textures (e.g. splat/shadow
///    maps) get exact `VERTEX` / `FRAGMENT` visibility instead of `VERTEX_FRAGMENT`, so neither
///    stage's per-stage texture/sampler limit is charged for resources only used by the other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TextureBindingPlan {
    pub(crate) texture_vis: Vec<wgpu::ShaderStages>,
    pub(crate) sampler_vis: Vec<wgpu::ShaderStages>,
    pub(crate) alias_vis: Vec<wgpu::ShaderStages>,
}

impl TextureBindingPlan {
    pub(crate) fn for_program(program: &Compiled) -> Self {
        let slot_count = program.textures.len();
        let alias_count = program.texture_aliases.len();
        let max_binding = 2 * slot_count + alias_count;

        let use_wgsl_scan = program.native_stages.is_none()
            && (!program.vertex.is_empty() || !program.fragment.is_empty());

        if !use_wgsl_scan {
            let texture_vis = vec![wgpu::ShaderStages::VERTEX_FRAGMENT; slot_count];
            let sampler_vis = (0..slot_count)
                .map(|k| {
                    let has_sampler = program
                        .texture_slots
                        .get(k)
                        .copied()
                        .unwrap_or_default()
                        .sampler;
                    if has_sampler {
                        wgpu::ShaderStages::VERTEX_FRAGMENT
                    } else {
                        wgpu::ShaderStages::empty()
                    }
                })
                .collect();
            let alias_vis = vec![wgpu::ShaderStages::VERTEX_FRAGMENT; alias_count];
            return Self {
                texture_vis,
                sampler_vis,
                alias_vis,
            };
        }

        let vs_used = scan_wgsl_group_bindings(&program.vertex, 1, max_binding);
        let fs_used = scan_wgsl_group_bindings(&program.fragment, 1, max_binding);
        let stage_of = |binding: usize| -> wgpu::ShaderStages {
            let mut vis = wgpu::ShaderStages::empty();
            if vs_used.get(binding).copied().unwrap_or(false) {
                vis |= wgpu::ShaderStages::VERTEX;
            }
            if fs_used.get(binding).copied().unwrap_or(false) {
                vis |= wgpu::ShaderStages::FRAGMENT;
            }
            vis
        };

        let mut texture_vis = Vec::with_capacity(slot_count);
        let mut sampler_vis = Vec::with_capacity(slot_count);
        for k in 0..slot_count {
            texture_vis.push(stage_of(2 * k));
            let has_sampler = program
                .texture_slots
                .get(k)
                .copied()
                .unwrap_or_default()
                .sampler;
            sampler_vis.push(if has_sampler {
                stage_of(2 * k + 1)
            } else {
                wgpu::ShaderStages::empty()
            });
        }
        let mut alias_vis = Vec::with_capacity(alias_count);
        for j in 0..alias_count {
            alias_vis.push(stage_of(2 * slot_count + j));
        }

        Self {
            texture_vis,
            sampler_vis,
            alias_vis,
        }
    }

    /// Returns `(max_stage_sampled_textures, max_stage_samplers)` including `main_texture_layout`
    /// (`VERTEX_FRAGMENT` when `program.main_texture` is true).
    pub(crate) fn max_stage_counts(&self, program: &Compiled) -> (u32, u32) {
        let main = main_texture_bindings(program);
        let mut vs_textures = main;
        let mut fs_textures = main;
        for &vis in self.texture_vis.iter().chain(self.alias_vis.iter()) {
            if vis.contains(wgpu::ShaderStages::VERTEX) {
                vs_textures += 1;
            }
            if vis.contains(wgpu::ShaderStages::FRAGMENT) {
                fs_textures += 1;
            }
        }
        let mut vs_samplers = main;
        let mut fs_samplers = main;
        for &vis in &self.sampler_vis {
            if vis.contains(wgpu::ShaderStages::VERTEX) {
                vs_samplers += 1;
            }
            if vis.contains(wgpu::ShaderStages::FRAGMENT) {
                fs_samplers += 1;
            }
        }
        (vs_textures.max(fs_textures), vs_samplers.max(fs_samplers))
    }
}

/// Scans WGSL source for `@group(target_group)` + `@binding(N)` module-scope resource attributes
/// (in either order, skipping line/block comments) and marks `used[N] = true` for `N < max_binding`.
pub(super) fn scan_wgsl_group_bindings(
    wgsl: &str,
    target_group: u32,
    max_binding: usize,
) -> Vec<bool> {
    let mut used = vec![false; max_binding];
    if max_binding == 0 || wgsl.is_empty() {
        return used;
    }
    let bytes = wgsl.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut cur_group: Option<u32> = None;
    let mut cur_binding: Option<u32> = None;

    let parse_attr_u32 = |pos: &mut usize| -> Option<u32> {
        while *pos < len && bytes[*pos].is_ascii_whitespace() {
            *pos += 1;
        }
        if *pos >= len || bytes[*pos] != b'(' {
            return None;
        }
        *pos += 1;
        while *pos < len && bytes[*pos].is_ascii_whitespace() {
            *pos += 1;
        }
        let start = *pos;
        while *pos < len && bytes[*pos].is_ascii_digit() {
            *pos += 1;
        }
        if *pos == start {
            return None;
        }
        let val = std::str::from_utf8(&bytes[start..*pos])
            .ok()?
            .parse::<u32>()
            .ok()?;
        // Accept optional WGSL integer literal suffix (`u`/`i`) and trailing comma.
        if *pos < len && matches!(bytes[*pos], b'u' | b'i') {
            *pos += 1;
        }
        while *pos < len && bytes[*pos].is_ascii_whitespace() {
            *pos += 1;
        }
        if *pos < len && bytes[*pos] == b',' {
            *pos += 1;
            while *pos < len && bytes[*pos].is_ascii_whitespace() {
                *pos += 1;
            }
        }
        if *pos < len && bytes[*pos] == b')' {
            *pos += 1;
            Some(val)
        } else {
            None
        }
    };

    while i < len {
        // Skip `//` line comments.
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Skip `/* ... */` block comments (WGSL supports nested block comments).
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i + 1 < len && depth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        match bytes[i] {
            b';' | b'{' | b'}' => {
                cur_group = None;
                cur_binding = None;
                i += 1;
            }
            b'@' => {
                i += 1;
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let start = i;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let attr = &bytes[start..i];
                if attr == b"group" {
                    if let Some(g) = parse_attr_u32(&mut i) {
                        cur_group = Some(g);
                    }
                } else if attr == b"binding" {
                    if let Some(b) = parse_attr_u32(&mut i) {
                        cur_binding = Some(b);
                    }
                }
                if let (Some(g), Some(b)) = (cur_group, cur_binding) {
                    if g == target_group && (b as usize) < max_binding {
                        used[b as usize] = true;
                    }
                    cur_group = None;
                    cur_binding = None;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    used
}

/// Why a device cannot bind a program's textures: checks the worst-case per-stage sampled-texture,
/// storage-texture, and sampler counts against `limits`, accounting for exact per-stage WGSL
/// visibility and omitting inline-sampler-only slots whose texture binding is absent.
#[cfg(test)]
pub(super) fn texture_bindings_refused(
    program: &Compiled,
    limits: &wgpu::Limits,
) -> Option<String> {
    let plan = TextureBindingPlan::for_program(program);
    texture_bindings_refused_with_plan(program, &plan, limits)
}

pub(super) fn texture_bindings_refused_with_plan(
    program: &Compiled,
    plan: &TextureBindingPlan,
    limits: &wgpu::Limits,
) -> Option<String> {
    let (textures, samplers) = plan.max_stage_counts(program);
    if textures > limits.max_sampled_textures_per_shader_stage {
        return Some(format!(
            "it binds {textures} textures, over the {} the device binds in a stage",
            limits.max_sampled_textures_per_shader_stage
        ));
    }
    let storage_textures = program.storage_textures.len() as u32;
    if storage_textures > limits.max_storage_textures_per_shader_stage {
        return Some(format!(
            "it binds {storage_textures} storage textures, over the {} the device binds in a stage",
            limits.max_storage_textures_per_shader_stage
        ));
    }
    (samplers > limits.max_samplers_per_shader_stage).then(|| {
        format!(
            "it binds {samplers} samplers, over the {} the device binds in a stage",
            limits.max_samplers_per_shader_stage
        )
    })
}
