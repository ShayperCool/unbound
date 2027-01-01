//! Material caches, sampler creation, default views, and texture/buffer/program bind-group assembly.

use super::*;

pub(super) fn same_property_value(a: &owned::PropertyValue, b: &owned::PropertyValue) -> bool {
    use owned::PropertyValue::*;
    match (a, b) {
        (Float(x), Float(y)) => x.to_bits() == y.to_bits(),
        (Int(x), Int(y)) => x == y,
        (Buffer(x), Buffer(y)) => x == y,
        (Vector(x), Vector(y)) => x.iter().zip(y).all(|(p, q)| p.to_bits() == q.to_bits()),
        (Matrix(x), Matrix(y)) => x.iter().zip(y).all(|(p, q)| p.to_bits() == q.to_bits()),
        (Texture { handle: hx, st: sx }, Texture { handle: hy, st: sy }) => {
            hx == hy && sx.iter().zip(sy).all(|(p, q)| p.to_bits() == q.to_bits())
        }
        (
            Image {
                handle: hx,
                mip: mx,
            },
            Image {
                handle: hy,
                mip: my,
            },
        ) => hx == hy && mx == my,
        (
            Array {
                components: cx,
                data: dx,
            },
            Array {
                components: cy,
                data: dy,
            },
        ) => {
            cx == cy
                && (Arc::ptr_eq(dx, dy)
                    || (dx.len() == dy.len()
                        && dx
                            .iter()
                            .zip(dy.iter())
                            .all(|(p, q)| p.to_bits() == q.to_bits())))
        }
        _ => false,
    }
}
/// What multiplies a draw's vertex colors: its color, or for a renderer's color of the vertices
/// that color as vertex color bytes (each channel clamped to 0..1, times 255, rounded half up;
/// matches the Unity 6000.0.71f1 Editor, tests/projects/vertexcolors), or nothing for a
/// renderer's color of the constants alone.
pub(super) fn vertex_tint(tint: commands::DrawTint, color: [f32; 4]) -> [f32; 4] {
    match tint {
        commands::DrawTint::None => color,
        // NaN gives byte 0, as the managed side's conversion does.
        commands::DrawTint::Vertices => color.map(|c| {
            if c.is_nan() {
                0.0
            } else {
                (c.clamp(0.0, 1.0) * 255.0 + 0.5).floor() / 255.0
            }
        }),
        commands::DrawTint::Constant => [1.0; 4],
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct DrawUniform {
    pub(super) model: [f32; 16],
    pub(super) view: [f32; 16],
    pub(super) proj: [f32; 16],
    pub(super) color: [f32; 4],
    pub(super) screen: [f32; 4],
    pub(super) misc: [f32; 4],
    pub(super) pad: [f32; 4],
}

/// Idle frame retention window for cached program texture and buffer bind groups.
pub(super) const PROGRAM_BINDING_IDLE_FRAMES: u64 = 8;

/// Canonical tag for a ShaderLab texture default name, disambiguating unbound/fallback slots in
/// [`TextureGroupKey`].
pub(super) fn default_texture_tag(default: &str) -> u8 {
    match default {
        "white" => 1,
        "black" => 2,
        "unbound-unassigned" => 3,
        "gray" | "grey" => 4,
        "linearGray" | "linearGrey" => 5,
        "bump" => 6,
        "red" => 7,
        "unity_NHxRoughness" => 8,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct TextureSlotKey {
    /// Effective raw handle (depth-element bit included), or 0 when unbound or unreadable as float.
    pub(super) raw: u64,
    /// Texture generation (0 when unbound/missing; `default_tag` disambiguates).
    pub(super) generation: u64,
    /// Default texture tag used when unbound/missing or falling back.
    pub(super) default_tag: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct TextureGroupKey {
    pub(super) program: u32,
    pub(super) space: i32,
    pub(super) slots: Vec<TextureSlotKey>,
}

pub(super) struct TextureGroupLookup<'a> {
    pub(super) program: u32,
    pub(super) space: i32,
    pub(super) slots: &'a [TextureSlotKey],
}

impl std::hash::Hash for TextureGroupLookup<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.program.hash(state);
        self.space.hash(state);
        self.slots.hash(state);
    }
}

impl hashbrown::Equivalent<TextureGroupKey> for TextureGroupLookup<'_> {
    fn equivalent(&self, key: &TextureGroupKey) -> bool {
        key.program == self.program && key.space == self.space && key.slots.as_slice() == self.slots
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct BufferSlotKey {
    /// Buffer or storage-texture handle (0 when unbound -> `empty_storage`).
    pub(super) handle: u64,
    /// Whether this slot binds the buffer's hidden counter instead of its data buffer.
    pub(super) counter: bool,
    /// Whether this slot binds a storage texture view (`storage_views[0]`) rather than a buffer.
    pub(super) texture: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct BufferGroupKey {
    pub(super) program: u32,
    pub(super) slots: Vec<BufferSlotKey>,
}

pub(super) struct BufferGroupLookup<'a> {
    pub(super) program: u32,
    pub(super) slots: &'a [BufferSlotKey],
}

impl std::hash::Hash for BufferGroupLookup<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.program.hash(state);
        self.slots.hash(state);
    }
}

impl hashbrown::Equivalent<BufferGroupKey> for BufferGroupLookup<'_> {
    fn equivalent(&self, key: &BufferGroupKey) -> bool {
        key.program == self.program && key.slots.as_slice() == self.slots
    }
}

/// Cached position of a global texture property inside `UnityRenderer::globals`: globals are only
/// ever appended or updated in place, so a found slot keeps its name and an absence holds while
/// `globals.len()` stays unchanged. High 32 bits = last seen `globals.len()`, low 32 bits = `idx + 1`
/// or `0` when absent.
#[derive(Default)]
pub(super) struct GlobalTexSlot(pub(super) std::sync::atomic::AtomicU64);

impl GlobalTexSlot {
    #[inline]
    pub(super) fn find_handle(
        &self,
        globals: &[(PropName, owned::PropertyValue)],
        index: &owned::NameIndex,
        name: PropName,
    ) -> u64 {
        use std::sync::atomic::Ordering::Relaxed;
        let packed = self.0.load(Relaxed);
        let (length, at) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
        if at > 0 {
            if let Some((n, value)) = globals.get(at - 1)
                && *n == name
            {
                return match value {
                    owned::PropertyValue::Texture { handle, .. } => *handle,
                    _ => 0,
                };
            }
        } else if length == globals.len() {
            return 0;
        }
        let found = index.find_position(globals, name);
        let slot = found.map_or(0, |i| i as u64 + 1);
        self.0.store(
            ((globals.len() as u64) << 32) | (slot & 0xffff_ffff),
            Relaxed,
        );
        found.map_or(0, |i| match globals[i].1 {
            owned::PropertyValue::Texture { handle, .. } => handle,
            _ => 0,
        })
    }
}

/// Precomputed per-slot metadata for one `(GpuMaterial, program_id)` pair so steady-state
/// `program_bind_group` calls skip repeated `ResolvedMaterial` property/declaration lookups.
pub(super) struct MaterialTextureSlot {
    pub(super) name: PropName,
    pub(super) material_handle: u64,
    pub(super) default_tag: u8,
    pub(super) default_name: Arc<str>,
    pub(super) declares: bool,
    pub(super) is_2d: bool,
    pub(super) is_main_2d: bool,
    pub(super) dim: unbound_shaders::TextureDim,
    pub(super) slot: unbound_shaders::TextureSlot,
    pub(super) global_slot: GlobalTexSlot,
}

pub(super) struct MaterialTexturePlan {
    pub(super) slots: Vec<MaterialTextureSlot>,
    pub(super) any_uncacheable: bool,
    pub(super) any_global_texture: bool,
}

impl MaterialTexturePlan {
    pub(super) fn build(
        resolved: &ResolvedMaterial,
        program: &unbound_shaders::Compiled,
        texture_names: &[PropName],
    ) -> Self {
        let mut slots = Vec::with_capacity(program.textures.len());
        let mut any_uncacheable = false;
        for (k, name) in program.textures.iter().enumerate() {
            let (material_handle, default) = resolved.texture_ref(name);
            let dim = program
                .texture_dims
                .get(k)
                .copied()
                .unwrap_or(unbound_shaders::TextureDim::D2);
            let slot = program.texture_slots.get(k).copied().unwrap_or_default();
            if slot.multisampled || slot.integer() {
                any_uncacheable = true;
            }
            let is_2d = dim == unbound_shaders::TextureDim::D2;
            slots.push(MaterialTextureSlot {
                name: texture_names
                    .get(k)
                    .copied()
                    .unwrap_or_else(|| PropName::intern(name)),
                material_handle,
                default_tag: default_texture_tag(default),
                default_name: Arc::from(default),
                declares: resolved.declares(name),
                is_2d,
                is_main_2d: is_2d && name == "_MainTex",
                dim,
                slot,
                global_slot: GlobalTexSlot::default(),
            });
        }
        let any_global_texture = slots.iter().any(|s| s.material_handle == 0 && !s.declares);
        Self {
            slots,
            any_uncacheable,
            any_global_texture,
        }
    }
}

/// Summary extracted from a single scan of a draw's per-draw `properties` (`MaterialPropertyBlock`,
/// per-renderer overrides, or mesh-instancing limits).
#[derive(Clone, Copy, Default)]
pub(super) struct DrawPropertySummary {
    /// `Some(handle)` when `_MainTex` appeared in `properties` (last wins; `Some(0)` if the last
    /// entry was a non-texture or handle 0), `None` if `_MainTex` did not appear.
    pub(super) main_tex_override: Option<u64>,
    pub(super) has_texture_override: bool,
    pub(super) has_buffer_override: bool,
    pub(super) has_other_buffer_override: bool,
    pub(super) dots_data_buffer: u64,
    pub(super) dots_indirect_vis_buffer: u64,
    pub(super) has_mesh_batch_limits: bool,
    pub(super) mesh_batch_limits: Option<[f32; 4]>,
}

/// The texture a draw reads by `name`: its own property of that name (the last), else the
/// material's; 0 when that property is not a texture (whatever it is, a draw's own property of the
/// name hides the material's).
pub(super) fn layered_texture(
    overrides: &[(PropName, owned::PropertyValue)],
    material: &owned::Material,
    name: PropName,
) -> u64 {
    let value = overrides
        .iter()
        .rev()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v)
        .or_else(|| material.get_texture_prop(name));
    match value {
        Some(owned::PropertyValue::Texture { handle, .. }) => *handle,
        _ => 0,
    }
}

#[inline]
pub(super) fn main_tex_prop() -> PropName {
    static PROP: std::sync::OnceLock<PropName> = std::sync::OnceLock::new();
    *PROP.get_or_init(|| PropName::intern("_MainTex"))
}

#[inline]
pub(super) fn mesh_batch_limits_prop() -> PropName {
    static PROP: std::sync::OnceLock<PropName> = std::sync::OnceLock::new();
    *PROP.get_or_init(|| PropName::intern("<MeshInstanceBatchLimits>"))
}

#[inline]
pub(super) fn dots_instance_data_prop() -> PropName {
    static PROP: std::sync::OnceLock<PropName> = std::sync::OnceLock::new();
    *PROP.get_or_init(|| PropName::intern(DOTS_INSTANCE_DATA))
}

#[inline]
pub(super) fn dots_indirect_vis_prop() -> PropName {
    static PROP: std::sync::OnceLock<PropName> = std::sync::OnceLock::new();
    *PROP.get_or_init(|| PropName::intern(crate::dots::INDIRECT_VISIBILITY_BUFFER))
}

pub(super) fn scan_draw_properties(
    properties: &[(PropName, owned::PropertyValue)],
) -> DrawPropertySummary {
    if properties.is_empty() {
        return DrawPropertySummary {
            main_tex_override: None,
            has_texture_override: false,
            has_buffer_override: false,
            has_other_buffer_override: false,
            dots_data_buffer: 0,
            dots_indirect_vis_buffer: 0,
            has_mesh_batch_limits: false,
            mesh_batch_limits: None,
        };
    }
    let main_tex = main_tex_prop();
    let batch_limits = mesh_batch_limits_prop();
    let dots_data = dots_instance_data_prop();
    let dots_ind_vis = dots_indirect_vis_prop();
    let mut main_tex_override = None;
    let mut has_texture_override = false;
    let mut has_buffer_override = false;
    let mut has_other_buffer_override = false;
    let mut dots_data_buffer = 0u64;
    let mut dots_indirect_vis_buffer = 0u64;
    let mut has_mesh_batch_limits = false;
    let mut mesh_batch_limits = None;
    for &(name, ref value) in properties {
        match value {
            owned::PropertyValue::Texture { handle, .. } => {
                has_texture_override = true;
                if name == main_tex {
                    main_tex_override = Some(*handle);
                }
            }
            owned::PropertyValue::Buffer(h) => {
                has_buffer_override = true;
                if name == dots_data {
                    dots_data_buffer = *h;
                } else if name == dots_ind_vis {
                    dots_indirect_vis_buffer = *h;
                } else {
                    has_other_buffer_override = true;
                }
                if name == main_tex {
                    main_tex_override = Some(0);
                }
            }
            owned::PropertyValue::Vector(v) if name == batch_limits => {
                has_mesh_batch_limits = true;
                if mesh_batch_limits.is_none() {
                    mesh_batch_limits = Some(*v);
                }
            }
            _ => {
                if name == main_tex {
                    main_tex_override = Some(0);
                } else if name == batch_limits {
                    has_mesh_batch_limits = true;
                } else if name == dots_data {
                    dots_data_buffer = 0;
                    has_other_buffer_override = true;
                } else if name == dots_ind_vis {
                    dots_indirect_vis_buffer = 0;
                    has_other_buffer_override = true;
                }
            }
        }
    }
    DrawPropertySummary {
        main_tex_override,
        has_texture_override,
        has_buffer_override,
        has_other_buffer_override,
        dots_data_buffer,
        dots_indirect_vis_buffer,
        has_mesh_batch_limits,
        mesh_batch_limits,
    }
}

pub(super) fn ensure_zero_extra(
    device: &wgpu::Device,
    slot: &mut Option<wgpu::Buffer>,
    vertices: u32,
) {
    let stride = size_of::<resources::ExtraVertex>() as u64;
    let size = (u64::from(vertices) * stride).max(stride);
    if let Some(b) = slot.as_ref()
        && b.size() >= size
    {
        return;
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound zero extra vertices"),
        size: size.next_power_of_two(),
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    *slot = Some(buffer);
}

pub(super) fn ensure_zero_uv(
    device: &wgpu::Device,
    slot: &mut Option<wgpu::Buffer>,
    vertices: u32,
) {
    let stride = size_of::<resources::Uv0Vertex>() as u64;
    let size = (u64::from(vertices) * stride).max(stride);
    if let Some(b) = slot.as_ref()
        && b.size() >= size
    {
        return;
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound zero uv vertices"),
        size: size.next_power_of_two(),
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    *slot = Some(buffer);
}

pub(super) fn ensure_white_color(
    device: &wgpu::Device,
    slot: &mut Option<wgpu::Buffer>,
    vertices: u32,
) {
    let stride = size_of::<resources::ColorVertex>() as u64;
    let count = u64::from(vertices).max(1).next_power_of_two();
    let size = count * stride;
    if let Some(b) = slot.as_ref()
        && b.size() >= size
    {
        return;
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound white color vertices"),
        size,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: true,
    });
    {
        let mut mapped = buffer
            .slice(0..size)
            .get_mapped_range_mut()
            .expect("white color buffer mapped_at_creation");
        const STRIP: usize = 512;
        let strip = [resources::ColorVertex { color: [1.0; 4] }; STRIP];
        let strip_bytes: &[u8] = bytemuck::cast_slice(&strip);
        let mut off = 0usize;
        let total = size as usize;
        while off < total {
            let chunk = (total - off).min(strip_bytes.len());
            mapped
                .slice(off..off + chunk)
                .copy_from_slice(&strip_bytes[..chunk]);
            off += chunk;
        }
    }
    buffer.unmap();
    *slot = Some(buffer);
}

pub(super) fn ensure_default_nt(
    device: &wgpu::Device,
    slot: &mut Option<wgpu::Buffer>,
    vertices: u32,
) {
    let stride = size_of::<resources::NormalTangentVertex>() as u64;
    let count = u64::from(vertices).max(1).next_power_of_two();
    let size = (count * stride).next_multiple_of(4);
    if let Some(b) = slot.as_ref()
        && b.size() >= size
    {
        return;
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound default normal tangent vertices"),
        size,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: true,
    });
    {
        let mut mapped = buffer
            .slice(0..size)
            .get_mapped_range_mut()
            .expect("default nt buffer mapped_at_creation");
        const STRIP: usize = 512;
        let strip = [resources::NormalTangentVertex {
            normal: [0.0, 0.0, -1.0],
            tangent: [1.0, 0.0, 0.0, 1.0],
        }; STRIP];
        let strip_bytes: &[u8] = bytemuck::cast_slice(&strip);
        let mut off = 0usize;
        let total = (count * stride) as usize;
        while off < total {
            let chunk = (total - off).min(strip_bytes.len());
            mapped
                .slice(off..off + chunk)
                .copy_from_slice(&strip_bytes[..chunk]);
            off += chunk;
        }
        if (size as usize) > total {
            mapped.slice(total..size as usize).fill(0);
        }
    }
    buffer.unmap();
    *slot = Some(buffer);
}

/// Ensures shared default GPU vertex buffers are allocated and sized for any optional streams
/// required by `stream_mask` that are omitted from `vertex_sections`. Because these buffers only
/// ever grow monotonically and hold constant defaults, `encode` borrows them directly from
/// `self.resources` without cloning `wgpu::Buffer` handles into every `PlannedDraw`.
#[inline]
pub(super) fn ensure_default_vertex_buffers(
    device: &wgpu::Device,
    zero_uv: &mut Option<wgpu::Buffer>,
    default_nt: &mut Option<wgpu::Buffer>,
    white_color: &mut Option<wgpu::Buffer>,
    zero_extra: &mut Option<wgpu::Buffer>,
    stream_mask: u8,
    mesh: &resources::GpuMeshBuffers,
) {
    let missing = stream_mask & !mesh.present_stream_mask;
    if missing == 0 {
        return;
    }
    ensure_default_vertex_buffers_slow(
        device,
        zero_uv,
        default_nt,
        white_color,
        zero_extra,
        missing,
        mesh.sections.vertices,
    );
}

#[cold]
fn ensure_default_vertex_buffers_slow(
    device: &wgpu::Device,
    zero_uv: &mut Option<wgpu::Buffer>,
    default_nt: &mut Option<wgpu::Buffer>,
    white_color: &mut Option<wgpu::Buffer>,
    zero_extra: &mut Option<wgpu::Buffer>,
    missing: u8,
    vertices: u32,
) {
    const UV_MASK: u8 = resources::VERTEX_STREAM_UV0
        | resources::VERTEX_STREAM_UV1
        | resources::VERTEX_STREAM_UV2
        | resources::VERTEX_STREAM_UV3;
    if missing & UV_MASK != 0 {
        ensure_zero_uv(device, zero_uv, vertices);
    }
    if missing & resources::VERTEX_STREAM_NT != 0 {
        ensure_default_nt(device, default_nt, vertices);
    }
    if missing & resources::VERTEX_STREAM_COLOR != 0 {
        ensure_white_color(device, white_color, vertices);
    }
    if missing & resources::VERTEX_STREAM_EXTRA != 0 {
        ensure_zero_extra(device, zero_extra, vertices);
    }
}

pub(super) fn push_draw_color_uniform_parts(
    uniforms: &mut Vec<DrawUniform>,
    white_draw_uniform: &mut Option<u32>,
    draw_color_uniforms: &mut HashMap<[u32; 4], u32>,
    color: [f32; 4],
) -> u32 {
    const WHITE_BITS: [u32; 4] = [
        1.0f32.to_bits(),
        1.0f32.to_bits(),
        1.0f32.to_bits(),
        1.0f32.to_bits(),
    ];
    let bits = color.map(f32::to_bits);
    if bits == WHITE_BITS {
        if let Some(offset) = *white_draw_uniform {
            return offset;
        }
        uniforms.push(DrawUniform {
            color,
            ..Zeroable::zeroed()
        });
        let offset = ((uniforms.len() - 1) as u64 * DRAW_SLOT) as u32;
        *white_draw_uniform = Some(offset);
        return offset;
    }
    if let Some(&offset) = draw_color_uniforms.get(&bits) {
        return offset;
    }
    uniforms.push(DrawUniform {
        color,
        ..Zeroable::zeroed()
    });
    let offset = ((uniforms.len() - 1) as u64 * DRAW_SLOT) as u32;
    draw_color_uniforms.insert(bits, offset);
    offset
}

/// Maximum cached override variants in [`GpuMaterial::fast_texture_bgs`] per material.
pub(super) const MAX_FAST_TEXTURE_BGS_PER_MATERIAL: usize = 32;

#[inline]
pub(super) fn texture_overrides_hash(
    overrides: &[(PropName, owned::PropertyValue)],
    has_texture_override: bool,
    main_override: u64,
) -> u64 {
    if !has_texture_override && main_override == 0 {
        return 0;
    }
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    main_override.hash(&mut h);
    if has_texture_override {
        for (name, v) in overrides {
            if let owned::PropertyValue::Texture { handle, .. } = *v {
                name.hash(&mut h);
                handle.hash(&mut h);
            }
        }
    }
    h.finish()
}

#[inline]
pub(super) fn texture_overrides_match(
    overrides: &[(PropName, owned::PropertyValue)],
    has_texture_override: bool,
    expected: &[(PropName, u64)],
) -> bool {
    if !has_texture_override {
        return expected.is_empty();
    }
    let mut i = 0usize;
    for (name, v) in overrides {
        if let owned::PropertyValue::Texture { handle, .. } = *v {
            if expected.get(i) != Some(&(*name, handle)) {
                return false;
            }
            i += 1;
        }
    }
    i == expected.len()
}

/// Fast-path cached group-1 texture bind group on [`GpuMaterial`] when every slot takes the pure
/// color path (supporting both unoverridden draws and repeated per-draw texture/main overrides).
pub(super) struct FastTextureBindGroup {
    pub(super) space: i32,
    pub(super) main_override: u64,
    pub(super) global_textures_revision: u64,
    pub(super) texture_group_epoch: u64,
    pub(super) target_generation: u64,
    /// True when at least one bound handle is a render target (may alias the active target).
    pub(super) any_render_target: bool,
    pub(super) pending_batch: u64,
    pub(super) last_frame: u64,
    pub(super) override_textures: Box<[(PropName, u64)]>,
    pub(super) bound_handles: Vec<u64>,
    pub(super) bg: wgpu::BindGroup,
}

/// Fast-path cached group-3 storage-buffer bind group for read-only programs without per-draw or
/// per-material buffer overrides or storage textures.
pub(super) struct FastBufferBindGroup {
    pub(super) global_buffers_revision: u64,
    pub(super) buffer_group_epoch: u64,
    pub(super) pending_batch: u64,
    pub(super) last_frame: u64,
    /// True when no slot used `empty_storage`, or all missing slots have already emitted their
    /// `warn_once` diagnostic (not suppressed by `unread`).
    pub(super) missing_warned: bool,
    pub(super) bound_handles: Vec<u64>,
    pub(super) bg: wgpu::BindGroup,
}

#[inline]
pub(super) fn pack_variant_flags(linear: bool, mode: InstancingMode, multisampled: bool) -> u8 {
    let mode_bits = match mode {
        InstancingMode::None => 0u8,
        InstancingMode::MeshReplay => 1u8,
        InstancingMode::Dots => 2u8,
        InstancingMode::GpuBatch => 3u8,
    };
    u8::from(linear) | (mode_bits << 1) | (u8::from(multisampled) << 3)
}

/// Target attachment properties that affect a graphics pipeline key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct TargetFormatKey {
    pub(super) format: Option<wgpu::TextureFormat>,
    pub(super) depth: Option<wgpu::TextureFormat>,
    pub(super) samples: u32,
    pub(super) extra: [Option<wgpu::TextureFormat>; 7],
    pub(super) packed: [wgpu::MetalPackedFormat; 8],
    pub(super) alpha_one_mask: u8,
}

/// Maximum entries retained in one material's O(1) SRP cache map (covers shadow, depth/normals,
/// forward, per-object lightmap/reflection-probe overrides, and mirrored windings without
/// thrashing on shared scene materials).
pub(super) const SRP_CACHE_MAX_ENTRIES: usize = 256;

/// Compact pipeline-only warm key for O(1) steady-state `precompile_batch` skipping across both
/// SRP and multi-pass / Built-in RP materials (excludes texture/buffer overrides so one entry
/// covers all objects sharing a material+pass+target format).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PrecompileWarmKey {
    pub(super) depth_bias: [u32; 2],
    pub(super) pass: i32,
    pub(super) pass_tags_id: u32,
    pub(super) keyword_set: u32,
    pub(super) target_format_id: u32,
    pub(super) packed_flags: u32,
}

#[inline]
pub(super) fn pack_warm_flags(
    state_flags: u8,
    color_space: i32,
    instancing_mode: InstancingMode,
    topology: resources::Topology,
    index16: bool,
    color_unorm8: bool,
    winding_flip: bool,
) -> u32 {
    let mode_bits = match instancing_mode {
        InstancingMode::None => 0u32,
        InstancingMode::MeshReplay => 1u32,
        InstancingMode::GpuBatch => 2u32,
        InstancingMode::Dots => 3u32,
    };
    let topo_bits = match topology {
        resources::Topology::Triangles => 0u32,
        resources::Topology::Lines => 1u32,
        resources::Topology::LineStrip => 2u32,
        resources::Topology::Points => 3u32,
    };
    u32::from(state_flags)
        | (u32::from(color_space != 0) << 4)
        | (mode_bits << 5)
        | (topo_bits << 7)
        | (u32::from(index16) << 9)
        | (u32::from(color_unorm8) << 10)
        | (u32::from(winding_flip) << 11)
}

/// Static pipeline/material lookup key for per-material SRP cache entries (72 B, down from 152 B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct SrpCacheKey {
    pub(super) dots_data_buffer: u64,
    pub(super) dots_indirect_vis_buffer: u64,
    pub(super) state_override_hash: u64,
    pub(super) main_texture: u64,
    pub(super) texture_override_hash: u64,
    pub(super) depth_bias: [u32; 2],
    pub(super) pass: i32,
    pub(super) pass_tags_id: u32,
    pub(super) keyword_set: u32,
    pub(super) target_format_id: u32,
    pub(super) packed_flags: u32,
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn pack_srp_flags(
    state_flags: u8,
    color_space: i32,
    instancing_mode: InstancingMode,
    topology: resources::Topology,
    index16: bool,
    color_unorm8: bool,
    winding_flip: bool,
    dots_indirect: bool,
) -> u32 {
    pack_warm_flags(
        state_flags,
        color_space,
        instancing_mode,
        topology,
        index16,
        color_unorm8,
        winding_flip,
    ) | (u32::from(dots_indirect) << 12)
}

/// Per-material O(1) SRP cache with a 4-slot inline MRU array (covers alternating pass modes such
/// as `ShadowCaster`, `DepthOnly`/`DepthNormals`, `UniversalForward`/`GBuffer`, and mirrored
/// winding with zero hashing) backed by an `FxHashMap` capped at [`SRP_CACHE_MAX_ENTRIES`].
#[derive(Default)]
pub(super) struct SrpMaterialCacheMap {
    hot: [Option<(SrpCacheKey, Box<SrpMaterialCache>)>; 4],
    entries: rustc_hash::FxHashMap<SrpCacheKey, Box<SrpMaterialCache>>,
}

impl SrpMaterialCacheMap {
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.hot.iter().all(Option::is_none) && self.entries.is_empty()
    }

    #[inline]
    pub(super) fn get_mut(&mut self, key: &SrpCacheKey) -> Option<&mut SrpMaterialCache> {
        for slot in &mut self.hot {
            if let Some((k, v)) = slot.as_mut()
                && k == key
            {
                return Some(v.as_mut());
            }
        }
        self.entries.get_mut(key).map(Box::as_mut)
    }

    pub(super) fn insert(&mut self, key: SrpCacheKey, entry: Box<SrpMaterialCache>) {
        if let Some(pos) = self
            .hot
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|(k, _)| k == &key))
        {
            self.hot[pos] = Some((key, entry));
            self.hot[..=pos].rotate_right(1);
            self.entries.remove(&key);
            return;
        }
        if let Some((evicted_key, evicted_entry)) = self.hot[3].take() {
            if self.entries.len() >= SRP_CACHE_MAX_ENTRIES
                && !self.entries.contains_key(&evicted_key)
                && let Some(&oldest_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, e)| e.last_frame)
                    .map(|(k, _)| k)
            {
                self.entries.remove(&oldest_key);
            }
            self.entries.insert(evicted_key, evicted_entry);
        }
        self.hot.rotate_right(1);
        self.hot[0] = Some((key, entry));
        self.entries.remove(&key);
    }

    pub(super) fn clear(&mut self) {
        for slot in &mut self.hot {
            *slot = None;
        }
        self.entries.clear();
    }

    pub(super) fn retain(&mut self, mut keep: impl FnMut(&SrpMaterialCache) -> bool) {
        let mut write = 0usize;
        for read in 0..self.hot.len() {
            if let Some((k, v)) = self.hot[read].take()
                && keep(&v)
            {
                self.hot[write] = Some((k, v));
                write += 1;
            }
        }
        self.entries.retain(|_, v| keep(v));
    }

    #[cfg(test)]
    pub(super) fn first(&self) -> Option<&SrpMaterialCache> {
        self.hot
            .iter()
            .find_map(|slot| slot.as_ref().map(|(_, v)| v.as_ref()))
            .or_else(|| self.entries.values().next().map(Box::as_ref))
    }

    #[cfg(test)]
    pub(super) fn values(&self) -> impl Iterator<Item = &SrpMaterialCache> {
        self.hot
            .iter()
            .filter_map(|slot| slot.as_ref().map(|(_, v)| v.as_ref()))
            .chain(self.entries.values().map(Box::as_ref))
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.hot.iter().filter(|s| s.is_some()).count() + self.entries.len()
    }
}

#[inline]
pub(super) fn pack_state_flags(
    overlay: bool,
    invert_culling: bool,
    wireframe: bool,
    point_mode: bool,
) -> u8 {
    u8::from(overlay)
        | (u8::from(invert_culling) << 1)
        | (u8::from(wireframe) << 2)
        | (u8::from(point_mode) << 3)
}

#[inline]
pub(super) fn state_override_hash(ov: Option<&commands::StateOverride>) -> u64 {
    let Some(o) = ov else {
        return 0;
    };
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    #[inline(always)]
    fn mix(h: &mut u64, v: u64) {
        *h ^= v;
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    mix(&mut h, u64::from(o.mask));
    mix(
        &mut h,
        u64::from(o.offset_units as u32) | (u64::from(o.offset_factor.to_bits()) << 32),
    );
    let mut b0 = 0u64;
    for (i, &byte) in o.blend.iter().enumerate() {
        b0 |= u64::from(byte) << (i * 8);
    }
    b0 |= u64::from(o.cull) << 56;
    mix(&mut h, b0);
    let flags = u64::from(o.conservative)
        | (u64::from(o.zwrite) << 8)
        | (u64::from(o.ztest) << 16)
        | (u64::from(o.stencil_enabled) << 24)
        | (u64::from(o.stencil_ref) << 32)
        | (u64::from(o.stencil_read_mask) << 40)
        | (u64::from(o.stencil_write_mask) << 48);
    mix(&mut h, flags);
    mix(&mut h, u64::from_le_bytes(o.stencil));
    if h == 0 { 1 } else { h }
}

/// Outcome of [`UnityRenderer::try_plan_simple_srp_draw`].
pub(super) enum SimpleSrpResult {
    Hit(PlannedDraw),
    Skip,
    Miss,
}

/// Computes `DRAW_FLAG_WRITES_DEPTH`, `DRAW_FLAG_WRITES_STENCIL`, `DRAW_FLAG_BLENDED`, and
/// `DRAW_FLAG_ORDER_SENSITIVE_ZTEST` for a resolved pipeline state, matching
/// `pipelines::create_pipeline_inner` and `wgpu-core`'s read-only depth/stencil rules.
#[inline]
pub(super) fn render_state_depth_stencil_write_flags(
    state: &crate::materials::RenderState,
    depth_format: Option<wgpu::TextureFormat>,
) -> u8 {
    let mut flags = 0u8;
    if state.blend.is_some()
        || state
            .targets
            .is_some_and(|targets| targets.iter().any(|t| t.blend.is_some()))
    {
        flags |= DRAW_FLAG_BLENDED;
    }
    // Only standard depth-rejecting tests (Less=2, LEqual=4, Greater=5, GEqual=7) without
    // dynamic GUI ZTest override are order-invariant for depth-writing opaque sub-ranges.
    if state.gui_ztest || !matches!(state.ztest, 2 | 4 | 5 | 7) {
        flags |= DRAW_FLAG_ORDER_SENSITIVE_ZTEST;
    }
    let Some(fmt) = depth_format else {
        return flags;
    };
    if state.zwrite {
        flags |= DRAW_FLAG_WRITES_DEPTH;
    }
    if fmt.has_stencil_aspect()
        && let Some(st) = state.stencil
        && st.write_mask != 0
    {
        let front_writes =
            matches!(st.pass, 1..=7) || matches!(st.fail, 1..=7) || matches!(st.zfail, 1..=7);
        let back_writes = matches!(st.back[1], 1..=7)
            || matches!(st.back[2], 1..=7)
            || matches!(st.back[3], 1..=7);
        if front_writes || back_writes {
            flags |= DRAW_FLAG_WRITES_STENCIL;
        }
    }
    flags
}

/// Immutable pipeline and bind-group bundle shared across all SRP draws hitting one cache entry.
pub(super) struct SrpBindBundle {
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) material: wgpu::BindGroup,
    pub(super) texture: Option<wgpu::BindGroup>,
    pub(super) buffers: Option<wgpu::BindGroup>,
    pub(super) depth_stencil_write_flags: u8,
}

/// Owned pipeline and bind groups for non-SRP draws, boxed out-of-line so [`DrawBindings`] stays
/// 16 bytes for the 99% SRP-cached draw path.
pub(super) struct OwnedDrawBindings {
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) material: wgpu::BindGroup,
    pub(super) texture: Option<wgpu::BindGroup>,
    pub(super) buffers: Option<wgpu::BindGroup>,
}

/// Pipeline and bind groups attached to a [`PlannedDraw`].
pub(super) enum DrawBindings {
    Srp(Arc<SrpBindBundle>),
    Owned(Box<OwnedDrawBindings>),
}

/// Cached resolved single-pass material/pipeline/bind-group state for SRP Batcher deduplication
/// across draws sharing the same material and pipeline state (including across same-format shadow
/// slices and frames when no render-target feedback is involved).
pub(super) struct SrpMaterialCache {
    pub(super) pass: i32,
    pub(super) pass_tags_id: u32,
    pub(super) keyword_set: u32,
    pub(super) instancing_mode: InstancingMode,
    pub(super) dots_data_buffer: u64,
    pub(super) dots_indirect_vis_buffer: u64,
    pub(super) dots_indirect: bool,
    pub(super) state_flags: u8,
    pub(super) depth_bias: [u32; 2],
    pub(super) state_override: Option<commands::StateOverride>,
    pub(super) texture_group_epoch: u64,
    pub(super) buffer_group_epoch: u64,
    pub(super) global_textures_revision: u64,
    pub(super) global_buffers_revision: u64,
    pub(super) target_format_id: u32,
    pub(super) target_generation: u64,
    pub(super) any_render_target: bool,
    pub(super) any_global_texture: bool,
    pub(super) has_exact_global_textures: bool,
    pub(super) has_exact_global_buffers: bool,
    pub(super) can_cross_batch: bool,
    pub(super) pending_batch: u64,
    pub(super) last_frame: u64,
    pub(super) bound_texture_handles: Box<[u64]>,
    pub(super) bound_buffer_handles: Box<[u64]>,
    pub(super) global_texture_bindings: Box<[(PropName, u64)]>,
    pub(super) global_buffer_bindings: Box<[(PropName, u64)]>,
    pub(super) color_space: i32,
    pub(super) main_texture: u64,
    pub(super) texture_override_hash: u64,
    pub(super) texture_overrides: Box<[(PropName, u64)]>,
    pub(super) topology: resources::Topology,
    pub(super) index16: bool,
    pub(super) color_unorm8: bool,
    pub(super) winding_flip: bool,
    pub(super) uniform_revision: u64,
    pub(super) id: u32,
    pub(super) bindings: Arc<SrpBindBundle>,
    pub(super) block: Arc<compiled::MaterialBlock>,
    pub(super) stencil_ref: u32,
    pub(super) main_handle: u64,
    pub(super) mat_has_buffer_props: bool,
    pub(super) vertex_stream_mask: u8,
    pub(super) patch_control_points: u32,
    pub(super) declares_sprite_color: bool,
    pub(super) use_explicit_lab: bool,
}

pub(super) struct GpuMaterial {
    /// Shared: each draw holds it while it is planned (a copy per draw cost more than drawing).
    pub(super) resolved: Arc<ResolvedMaterial>,
    /// Precomputed `_MainTex` lookup from `resolved` (avoids per-draw `String` clone + lookup).
    pub(super) main_tex_handle: u64,
    pub(super) main_tex_default: Arc<str>,
    pub(super) declares_main_tex: bool,
    /// Whether `resolved.material` contains any `PropertyValue::Buffer` entry.
    pub(super) has_buffer_props: bool,
    /// Whether any pass of `resolved` performs a `GrabPass` (requires a copyable offscreen screen
    /// texture rather than direct-to-swapchain rendering).
    pub(super) has_grab_pass: bool,
    /// Cached `resolved.all` pass indices matching `UnityRenderer::pass_tags` at `pass_tags_id`.
    pub(super) tagged_passes: Option<(u32, Vec<usize>)>,
    /// Interned `pass_tags_id` values confirmed to match zero passes on this material so
    /// `try_plan_srp_cache_hit` can skip 0-pass tagged draws immediately without falling into `plan_draw`.
    pub(super) empty_tagged_passes: Vec<u32>,
    /// Precomputed per-slot texture plans per compiled program id.
    pub(super) texture_plans: rustc_hash::FxHashMap<u32, Arc<MaterialTexturePlan>>,
    /// Per-(program, override signature hash) fast texture bind group cache avoiding per-slot
    /// texture/global lookups on repeated material draws with identical global/texture/target state.
    pub(super) fast_texture_bgs: rustc_hash::FxHashMap<(u32, u64), FastTextureBindGroup>,
    /// Per-material multi-pass SRP fast-path cache (1-slot MRU + O(1) hash map).
    pub(super) srp_cache: SrpMaterialCacheMap,
    /// 4-slot inline warm-frame cache for `precompile_batch` (covers shadow, depth, forward,
    /// and mirrored windings in O(1) without scanning `srp_cache` or hashing `PipelineKey`).
    pub(super) precompile_warm: [Option<PrecompileWarmKey>; 4],
    pub(super) precompile_warm_cursor: u8,
    /// Last OR'd `vertex_stream_mask` published to `resources.material_stream_masks` (`None` until
    /// observed or after `UpdateMaterial` invalidation).
    pub(super) published_stream_mask: Option<u8>,
    /// 1-entry inline cache for the common no-UAV variant lookup `(pass_index, keyword_set, flags)`.
    pub(super) last_variant: Option<((usize, u32, u8), (Option<u32>, bool))>,
    /// Compact variant map when no random-write UAV textures are bound (`uav_textures == [0; 8]`),
    /// avoiding hashing/comparing `[Option<TextureFormat>; 8]` on every draw.
    pub(super) variants_no_uav: rustc_hash::FxHashMap<(usize, u32, u8), (Option<u32>, bool)>,
    /// Variant map when active random-write storage texture formats are bound at UAV registers `0..8`.
    pub(super) variants: rustc_hash::FxHashMap<
        (
            usize,
            u32,
            bool,
            InstancingMode,
            bool,
            [Option<wgpu::TextureFormat>; 8],
        ),
        (Option<u32>, bool),
    >,
    /// Its uniform block per program variant (see `CompiledPrograms::material_block`).
    pub(super) blocks: rustc_hash::FxHashMap<u32, Arc<compiled::MaterialBlock>>,
    /// Monotonic revision bumped on every uniform-only `update_same_shader` so preserved
    /// `srp_cache` entries lazily refresh `resolved` and `block` without re-planning pipelines
    /// or bind groups.
    pub(super) uniform_revision: u64,
}

impl GpuMaterial {
    pub(super) fn new(resolved: ResolvedMaterial) -> Self {
        let (main_tex_handle, main_default) = resolved.texture_ref("_MainTex");
        let main_tex_default = Arc::from(main_default);
        let declares_main_tex = resolved.declares("_MainTex");
        let has_buffer_props = resolved
            .material
            .properties
            .iter()
            .any(|(_, v)| matches!(v, owned::PropertyValue::Buffer(_)));
        let has_grab_pass = resolved.passes.iter().any(|p| p.grab.is_some())
            || resolved
                .all
                .iter()
                .any(|p| p.as_ref().is_ok_and(|p| p.grab.is_some()))
            || resolved.explicit_all.as_ref().is_some_and(|(_, passes)| {
                passes
                    .iter()
                    .any(|p| p.as_ref().is_ok_and(|p| p.grab.is_some()))
            });
        Self {
            resolved: Arc::new(resolved),
            main_tex_handle,
            main_tex_default,
            declares_main_tex,
            has_buffer_props,
            has_grab_pass,
            tagged_passes: None,
            empty_tagged_passes: Vec::new(),
            texture_plans: Default::default(),
            fast_texture_bgs: Default::default(),
            srp_cache: Default::default(),
            precompile_warm: [None; 4],
            precompile_warm_cursor: 0,
            published_stream_mask: None,
            last_variant: None,
            variants_no_uav: Default::default(),
            variants: Default::default(),
            blocks: Default::default(),
            uniform_revision: 0,
        }
    }

    #[inline]
    pub(super) fn record_precompile_warm(&mut self, key: PrecompileWarmKey) {
        if self.precompile_warm.contains(&Some(key)) {
            return;
        }
        let slot = usize::from(self.precompile_warm_cursor) & 3;
        self.precompile_warm[slot] = Some(key);
        self.precompile_warm_cursor = self.precompile_warm_cursor.wrapping_add(1);
    }

    /// Updates this material in place for a snapshot with the same shader selection string.
    /// Returns `true` when the update was uniform-only (preserving `srp_cache`, `precompile_warm`,
    /// bind groups, and `published_stream_mask`), or `false` when structural caches were cleared.
    pub(super) fn update_same_shader(&mut self, material: owned::Material) -> bool {
        self.blocks.clear();
        let resolved = Arc::make_mut(&mut self.resolved);
        let diff = resolved.update_same_shader_in_place(material);
        self.uniform_revision = self.uniform_revision.wrapping_add(1);
        if diff.is_uniform_only() {
            return true;
        }
        self.srp_cache = Default::default();
        self.precompile_warm = [None; 4];
        self.precompile_warm_cursor = 0;
        self.tagged_passes = None;
        self.empty_tagged_passes.clear();
        self.published_stream_mask = None;
        self.main_tex_handle = resolved.texture_ref("_MainTex").0;
        self.has_buffer_props = resolved
            .material
            .properties
            .iter()
            .any(|(_, v)| matches!(v, owned::PropertyValue::Buffer(_)));
        if !diff.keywords_same {
            self.last_variant = None;
            self.variants_no_uav.clear();
            self.variants.clear();
        }
        if !diff.textures_same {
            self.texture_plans.clear();
            self.fast_texture_bgs.clear();
        }
        false
    }
}

impl UnityRenderer {
    /// Drops cached program texture bind groups referencing `handle`.
    pub(super) fn evict_texture_groups(&mut self, handle: u64) {
        self.shaders.stencil_views.remove(&handle);
        self.evict_texture_groups_matching(|h| h == handle);
    }

    /// A single pass over all graphics binding tables for one or many changed textures.
    pub(super) fn evict_texture_groups_matching(&mut self, changed: impl Fn(u64) -> bool) {
        self.shaders.texture_group_epoch = self.shaders.texture_group_epoch.wrapping_add(1).max(1);
        self.shaders.program_texture_groups.retain(|key, _| {
            !key.slots
                .iter()
                .any(|slot| changed(handle::split(slot.raw).0))
        });
        for mat in self.resources.materials.values_mut() {
            #[cfg(test)]
            {
                self.frame.perf.texture_eviction_material_visits += 1;
            }
            mat.fast_texture_bgs
                .retain(|_, entry| !entry.bound_handles.iter().copied().any(&changed));
            mat.srp_cache.retain(|c| {
                c.can_cross_batch && !c.bound_texture_handles.iter().copied().any(&changed)
            });
        }
        self.shaders.program_buffer_groups.retain(|key, _| {
            !key.slots
                .iter()
                .any(|slot| slot.texture && changed(slot.handle))
        });
    }

    /// Drops cached program storage-buffer bind groups referencing `handle`.
    pub(super) fn evict_buffer_groups(&mut self, handle: u64) {
        self.shaders.buffer_group_epoch = self.shaders.buffer_group_epoch.wrapping_add(1).max(1);
        self.shaders
            .fast_buffer_bgs
            .retain(|_, entry| !entry.bound_handles.contains(&handle));
        for mat in self.resources.materials.values_mut() {
            mat.srp_cache.retain(|c| {
                c.bindings.buffers.is_none()
                    || (c.can_cross_batch && !c.bound_buffer_handles.contains(&handle))
            });
        }
        self.shaders.program_buffer_groups.retain(|key, _| {
            !key.slots
                .iter()
                .any(|slot| !slot.texture && slot.handle == handle)
        });
    }

    /// A texture's anisotropic level under the global setting.
    pub(super) fn effective_aniso(&self, level: i32) -> i32 {
        effective_aniso(self.resources.anisotropy, level)
    }

    /// A texture's mip bias (`Texture.mipMapBias`) as the bits of its sampler key: the
    /// sampler's own LOD bias, which keeps implicit and explicit gradients. Each device's
    /// backend has its Editor's anisotropic transition as it is (tests/projects/samplerbias,
    /// both devices). None where the device ignores the bias (`DeviceConventions::mip_bias`).
    pub(super) fn sampler_lod_bias(&self, handle: u64) -> u32 {
        let bias = self
            .resources
            .texture_mip_biases
            .get(&handle)
            .copied()
            .unwrap_or(0.0);
        if bias == 0.0 || !self.gpu.conventions.mip_bias {
            0
        } else {
            bias.to_bits()
        }
    }

    pub(super) fn sampler(&mut self, key: SamplerKey) -> wgpu::Sampler {
        let device = &self.gpu.device;
        let reversed_z = self.gpu.conventions.reversed_z;
        let strict = self.gpu.vulkan_strict_shadow_compare;
        // Bias can change continuously. Bind groups own these samplers; keeping every bias
        // in this renderer cache would prevent their release. HAL deduplicates live samplers.
        if key.lod_bias_bits != 0 {
            return resources::create_sampler(device, key, reversed_z, strict);
        }
        self.resources
            .samplers
            .entry(key)
            .or_insert_with(|| resources::create_sampler(device, key, reversed_z, strict))
            .clone()
    }

    /// Whether the current target draws into the texture `t` (stored at `handle`): its color, a
    /// further color, or, a depth-only target, its depth.
    #[inline]
    pub(super) fn drawn_into_entry(&self, handle: u64, t: &GpuTexture) -> bool {
        let Some(target) = &self.state.target else {
            return false;
        };
        // A depth-only target draws into its depth, with no color texture to compare.
        if t.depth_only && self.targets.target_handles.0 == handle {
            return true;
        }
        if target
            .texture
            .as_ref()
            .is_some_and(|(x, ..)| *x == t.texture)
        {
            return true;
        }
        target
            .extra
            .iter()
            .any(|e| e.texture.as_ref().is_some_and(|(x, ..)| *x == t.texture))
    }

    /// Whether the current target draws into a texture (its color or a further color).
    pub(super) fn drawn_into(&self, handle: u64) -> bool {
        let Some(t) = self.resources.textures.get(&handle) else {
            return false;
        };
        self.drawn_into_entry(handle, t)
    }

    /// The view a draw samples a texture it draws into through: a copy made right before the
    /// draw (sampling the texture itself would read and write it in one pass, which the device
    /// refuses), so the draw reads what the texture held before it, as the Editor does
    /// (OpenGLCore, 6000.0.71f1: tests/projects/textureformats `feedback.*`). None, warned
    /// once, for a layered or depth-only texture, whose slot then reads its default.
    pub(super) fn feedback_view(&mut self, handle: u64, space: i32) -> Option<wgpu::TextureView> {
        let t = self.resources.textures.get(&handle)?;
        if t.layers > 1 || t.volume || t.format == 5 {
            self.warn_once(WarnKey::One(WarnKind::Feedback, handle), || {
                format!("a draw samples the layered or depth-only render texture {handle} it draws into: the slot reads its default")
            });
            return None;
        }
        let (source, srgb, native_packed, alpha_only) = (
            t.texture.clone(),
            t.srgb_view.is_some(),
            t.native_packed,
            t.alpha_only,
        );
        // The copy's sRGB view takes the source's channel order (a screen camera's stand-in is
        // stored blue first where the screen is).
        let srgb_format = source.format().add_srgb_suffix();
        let fits = self
            .targets
            .feedback_copies
            .get(&handle)
            .is_some_and(|(c, p, _)| {
                c.size() == source.size()
                    && c.format() == source.format()
                    && c.mip_level_count() == source.mip_level_count()
                    && *p == native_packed
            });
        if !fits {
            let srgb_formats = [srgb_format];
            let allow_srgb = srgb && self.gpu.view_formats_supported;
            let desc = wgpu::TextureDescriptor {
                label: Some("unbound feedback copy"),
                size: source.size(),
                mip_level_count: source.mip_level_count(),
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: source.format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: if allow_srgb { &srgb_formats } else { &[] },
            };
            let copy = if native_packed != wgpu::MetalPackedFormat::None {
                self.gpu
                    .device
                    .create_texture_metal_packed(&desc, native_packed)
                    .unwrap_or_else(|| self.gpu.device.create_texture(&desc))
            } else {
                self.gpu.device.create_texture(&desc)
            };
            self.targets
                .feedback_copies
                .insert(handle, (copy, native_packed, self.frame.frame_number));
        } else if let Some(entry) = self.targets.feedback_copies.get_mut(&handle) {
            entry.2 = self.frame.frame_number;
        }
        let copy = self.targets.feedback_copies[&handle].0.clone();
        for mip in 0..source.mip_level_count() {
            self.batch.pre_copies.push(Copy {
                channels: None,
                source: source.clone(),
                source_mip: mip,
                source_origin: wgpu::Origin3d::ZERO,
                destination: copy.clone(),
                destination_mip: mip,
                destination_origin: wgpu::Origin3d::ZERO,
                size: source
                    .size()
                    .mip_level_size(mip, wgpu::TextureDimension::D2),
            });
        }
        Some(resources::create_sampled_view(
            &copy,
            wgpu::TextureViewDescriptor {
                format: (srgb && self.gpu.view_formats_supported && space == 1)
                    .then_some(srgb_format),
                ..Default::default()
            },
            alpha_only,
        ))
    }

    /// Whether a float slot cannot read a texture: an integer one, which it reads as its default
    /// (warned once; Unity leaves what it reads undefined).
    pub(super) fn unreadable_as_float(&mut self, handle: u64, name: &str) -> bool {
        let integer = self
            .resources
            .textures
            .get(&handle)
            .is_some_and(|t| resources::is_integer(t.texture.format()));
        if integer {
            let name = name.to_string();
            self.warn_once(
                WarnKey::Named(WarnKind::IntAsFloat, handle, PropName::intern(&name)),
                || {
                format!("texture `{name}` samples floats from the integer render texture {handle}: it reads its default")
            });
        }
        integer
    }

    pub(super) fn default_texture(&self, default: &str, space: i32) -> &GpuTexture {
        let table = if space == 1 {
            self.resources
                .defaults_srgb
                .as_ref()
                .unwrap_or(&self.resources.defaults)
        } else {
            &self.resources.defaults
        };
        table.get(default).unwrap_or_else(|| &table["white"])
    }

    pub(super) fn texture_or_default(&self, handle: u64, default: &str, space: i32) -> &GpuTexture {
        self.resources
            .textures
            .get(&handle)
            .unwrap_or_else(|| self.default_texture(default, space))
    }

    /// The main-texture bind group of a texture handle (or default), cached on the texture; a
    /// depth element's (render protocol 6) reads the texture's depth copy.
    pub(super) fn main_bind_group(
        &mut self,
        handle: u64,
        default: &str,
        space: i32,
    ) -> (wgpu::BindGroup, bool) {
        let slot = space.clamp(0, 1) as usize;
        let (base, element) = handle::split_element(handle);
        if element == handle::Element::Stencil {
            return self.main_bind_group(0, default, space);
        }
        let depth_element = element == handle::Element::Depth;
        if !depth_element
            && self
                .resources
                .textures
                .get(&base)
                .is_some_and(|t| t.format == 5 && t.native_depth.is_some())
        {
            self.depth_element_view(base);
        }
        if depth_element {
            self.fill_depth_copy(base);
            let Some(view) = self.depth_element_view(base) else {
                return self.main_bind_group(0, default, space);
            };
            let t = &self.resources.textures[&base];
            let generation = t.generation;
            if let Some((g, bg)) = self.shaders.depth_main_groups.get(&(base, slot))
                && *g == generation
            {
                return (bg.clone(), false);
            }
            let mut key = t.sampler_key;
            key.aniso = self.effective_aniso(key.aniso);
            key.lod_bias_bits = self.sampler_lod_bias(base);
            let sampler = self.sampler(key);
            if cfg!(test) || crate::stage_profile::is_enabled() {
                self.frame.perf.bg_creates += 1;
            }
            let bg = self
                .gpu
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("unbound main texture depth element"),
                    layout: &self.shaders.pipelines.texture_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&sampler),
                        },
                    ],
                });
            self.shaders
                .depth_main_groups
                .insert((base, slot), (generation, bg.clone()));
            return (bg, false);
        }
        // The legacy slot is a 2D texture: a cube `_MainTex` (Hidden/CubeBlur, Hidden/CubeCopy)
        // reaches its shader through the named binding only.
        if self
            .resources
            .textures
            .get(&handle)
            .is_some_and(|t| t.cube || t.cube_array)
            || self.unreadable_as_float(handle, "_MainTex")
        {
            return self.main_bind_group(0, default, space);
        }
        if self.drawn_into(handle) {
            let Some(view) = self.feedback_view(handle, space) else {
                return self.main_bind_group(0, default, space);
            };
            let t = &self.resources.textures[&handle];
            let (mut key, alpha_only) = (t.sampler_key, t.alpha_only);
            key.aniso = self.effective_aniso(key.aniso);
            key.lod_bias_bits = self.sampler_lod_bias(handle);
            let sampler = self.sampler(key);
            if cfg!(test) || crate::stage_profile::is_enabled() {
                self.frame.perf.bg_creates += 1;
            }
            let bg = self
                .gpu
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("unbound main texture feedback copy"),
                    layout: &self.shaders.pipelines.texture_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&sampler),
                        },
                    ],
                });
            return (bg, alpha_only);
        }
        self.fill_depth_copy(handle);
        let mut key = {
            let t = self.texture_or_default(handle, default, space);
            if let Some(bg) = &t.bind_groups[slot] {
                return (bg.clone(), t.alpha_only);
            }
            t.sampler_key
        };
        // The legacy main-texture binding follows the same global policy as a named 2D
        // texture binding.
        key.aniso = self.effective_aniso(key.aniso);
        key.lod_bias_bits = self.sampler_lod_bias(handle);
        let sampler = self.sampler(key);
        let layout = self.shaders.pipelines.texture_layout.clone();
        let device = self.gpu.device.clone();
        let use_default = !self.resources.textures.contains_key(&handle);
        let t = if use_default {
            let table = if space == 1 {
                self.resources
                    .defaults_srgb
                    .as_mut()
                    .unwrap_or(&mut self.resources.defaults)
            } else {
                &mut self.resources.defaults
            };
            let name = if table.contains_key(default) {
                default
            } else {
                "white"
            };
            table.get_mut(name).unwrap()
        } else {
            self.resources.textures.get_mut(&handle).unwrap()
        };
        let view = self
            .targets
            .resolve_history
            .get(&t.texture)
            .map_or(t.view_for(space), |history| history.view_for(space));
        if cfg!(test) || crate::stage_profile::is_enabled() {
            self.frame.perf.bg_creates += 1;
        }
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("unbound main texture"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        t.bind_groups[slot] = Some(bg.clone());
        (bg, t.alpha_only)
    }

    /// A default texture of a dimension other than 2D (all texels the default's color).
    pub(super) fn dim_default(
        &mut self,
        dim: unbound_shaders::TextureDim,
        default: &str,
    ) -> wgpu::TextureView {
        let key = (dim, default.to_string());
        if let Some(v) = self.resources.dim_defaults.get(&key) {
            return v.clone();
        }
        use unbound_shaders::TextureDim;
        let rgba: [u8; 4] = match default {
            "white" => [255, 255, 255, 255],
            "black" => [0, 0, 0, 0],
            "bump" => [127, 127, 255, 255],
            "red" => [255, 0, 0, 0],
            "unbound-unassigned" => [128, 128, 128, 128],
            _ => [127, 127, 127, 127],
        };
        let (layers, dimension) = match dim {
            TextureDim::Cube | TextureDim::CubeArray => (6, wgpu::TextureDimension::D2),
            TextureDim::D3 => (1, wgpu::TextureDimension::D3),
            _ => (1, wgpu::TextureDimension::D2),
        };
        let device = &self.gpu.device;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound default texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let data: Vec<u8> = (0..layers).flat_map(|_| rgba).collect();
        self.gpu.queue.write_texture(
            texture.as_image_copy(),
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: layers,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(compiled::view_dimension(dim)),
            ..Default::default()
        });
        self.resources.dim_defaults.insert(key, view.clone());
        view
    }

    /// The textures (group 1) of a material's pass drawn with program `id`, cached on the
    /// material. A texture property takes the material's texture, else the global one
    /// (`Shader.SetGlobalTexture`), else the property's default.
    /// A program's buffers: a random write target at a written buffer's register, else by name
    /// the draw's or material's (`material` has the draw's properties over the material's), else
    /// a global one; a hidden counter block its buffer's counter; zeros (with a warning) for one
    /// nothing set (`unread`, a buffer the draw does not read, without one). Err (warned once)
    /// when a hidden counter's buffer is not set or has no counter: the pass is not drawn, as
    /// such a dispatch is not run.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn buffer_bind_group(
        &mut self,
        id: u32,
        shader: &str,
        overrides: &[(PropName, owned::PropertyValue)],
        has_buf_override: bool,
        mat_has_buffer_props: bool,
        material: &owned::Material,
        unread: Option<&str>,
    ) -> Result<Option<wgpu::BindGroup>, ()> {
        if self.shaders.compiled.buffer_layout(id).is_none() {
            return Ok(None);
        }
        if !has_buf_override
            && !mat_has_buffer_props
            && let Some(fast) = self.shaders.fast_buffer_bgs.get_mut(&id)
            && fast.global_buffers_revision == self.shader_state.global_buffers_revision
            && fast.buffer_group_epoch == self.shaders.buffer_group_epoch
            && (fast.missing_warned || unread.is_some())
        {
            fast.last_frame = self.frame.frame_number;
            if fast.pending_batch != self.batch.batch_id {
                fast.pending_batch = self.batch.batch_id;
                for &h in &fast.bound_handles {
                    self.batch.pending_buffer_handles.insert(h);
                }
            }
            return Ok(Some(fast.bg.clone()));
        }
        let program = self.shaders.compiled.program(id).clone();
        let globals_index = &self.shader_state.globals_index;
        let global_buffers = &self.shader_state.global_buffers;
        let rwt = self.shader_state.known_props.random_write_targets;
        // The buffer bound to a slot: a random write target at its UAV register (a global the
        // managed Graphics.SetRandomWriteTarget sets; cleared to no buffer, 0) first, a released
        // one binding nothing; else one of its name.
        let handle_of = |b: &unbound_shaders::BufferSlot, prop_name: PropName| {
            let target = b.register.and_then(|r| {
                let key = match rwt.get(r as usize) {
                    Some(&k) => k,
                    None => {
                        let key = format!("{RANDOM_WRITE_TARGET}{r}");
                        PropName::try_get(&key)?
                    }
                };
                global_buffers.get(&key).copied().filter(|&h| h != 0)
            });
            target.or_else(|| {
                if has_buf_override
                    && let Some(h) = overrides.iter().rev().find_map(|(n, v)| match v {
                        owned::PropertyValue::Buffer(h) if *n == prop_name => Some(*h),
                        _ => None,
                    })
                {
                    return Some(h);
                }
                if mat_has_buffer_props
                    && let Some(owned::PropertyValue::Buffer(h)) =
                        material.get_buffer_prop(prop_name)
                {
                    return Some(*h);
                }
                global_buffers.get(&prop_name).copied()
            })
        };

        self.batch.buffer_slot_scratch.clear();
        let mut any_missing = false;
        let mut any_writable = false;
        for (k, b) in program.buffers.iter().enumerate() {
            let prop_name = self.shaders.compiled.buffer_names(id)[k];
            let direct = handle_of(b, prop_name);
            if !b.read_only {
                any_writable = true;
                if let Some(buffer) = direct.and_then(|h| self.resources.buffers.get_mut(&h)) {
                    buffer.revision = buffer.revision.wrapping_add(1);
                }
            }
            // glslang's hidden counter of an Append or Counter buffer (`<name>@count`) binds
            // that buffer's counter.
            if let Some(owner) = b.name.strip_suffix(compute::COUNTER_SUFFIX) {
                let owner_handle = program
                    .buffers
                    .iter()
                    .enumerate()
                    .find(|(_, o)| o.name == owner)
                    .and_then(|(ok, o)| handle_of(o, self.shaders.compiled.buffer_names(id)[ok]));
                let has_counter = owner_handle
                    .and_then(|h| self.resources.buffers.get_mut(&h))
                    .is_some_and(|g| {
                        g.counter_used |= g.counter.is_some();
                        g.counter.is_some()
                    });
                if !has_counter {
                    self.warn_once(
                        WarnKey::NamedTwo(
                            WarnKind::DrawCount,
                            PropName::intern(shader),
                            PropName::intern(owner),
                        ),
                        || {
                        format!(
                            "shader `{shader}` uses the counter of buffer `{owner}`, which is not set or not an Append or Counter buffer: the draw is skipped"
                        )
                    });
                    return Err(());
                }
                self.batch.buffer_slot_scratch.push(BufferSlotKey {
                    handle: owner_handle.unwrap(),
                    counter: true,
                    texture: false,
                });
            } else if let Some(h) = direct.filter(|h| self.resources.buffers.contains_key(h)) {
                self.batch.buffer_slot_scratch.push(BufferSlotKey {
                    handle: h,
                    counter: false,
                    texture: false,
                });
            } else {
                any_missing = true;
                self.batch.buffer_slot_scratch.push(BufferSlotKey {
                    handle: 0,
                    counter: false,
                    texture: false,
                });
            }
        }
        for st in &program.storage_textures {
            let tex_handle = match self.shader_state.uav_textures.get(st.register as usize) {
                Some(&h) => (h != 0).then_some(h),
                None => {
                    let key = format!("{RANDOM_WRITE_TARGET}{}", st.register);
                    PropName::try_get(&key).and_then(|k| {
                        match globals_index.find(&self.shader_state.globals, k) {
                            Some(owned::PropertyValue::Texture { handle, .. }) if *handle != 0 => {
                                Some(*handle)
                            }
                            _ => None,
                        }
                    })
                }
            };
            let valid = tex_handle
                .and_then(|h| self.resources.textures.get(&h))
                .is_some_and(|t| {
                    let dim = if t.volume {
                        unbound_shaders::TextureDim::D3
                    } else if t.layers > 1 {
                        unbound_shaders::TextureDim::D2Array
                    } else {
                        unbound_shaders::TextureDim::D2
                    };
                    !t.storage_views.is_empty()
                        && dim == st.dim
                        && compute::storage_format_name(t.texture.format())
                            == Some(st.format.as_str())
                });
            if !valid {
                self.warn_once(
                    WarnKey::NamedTwo(
                        WarnKind::DrawUavTex,
                        PropName::intern(shader),
                        PropName::intern(&st.name),
                    ),
                    || {
                    format!(
                        "shader `{shader}` writes storage texture `{}` (u{}, format {}), which has no matching random-write render texture bound: the draw is skipped",
                        st.name, st.register, st.format
                    )
                });
                return Err(());
            }
            self.batch.buffer_slot_scratch.push(BufferSlotKey {
                handle: tex_handle.unwrap(),
                counter: false,
                texture: true,
            });
        }

        for slot in &self.batch.buffer_slot_scratch {
            if slot.handle != 0 {
                if slot.texture {
                    self.batch.pending_texture_handles.insert(slot.handle);
                } else {
                    self.batch.pending_buffer_handles.insert(slot.handle);
                }
            }
        }

        let can_fast_cache = !any_writable
            && !has_buf_override
            && !mat_has_buffer_props
            && program.storage_textures.is_empty();
        {
            let lookup = BufferGroupLookup {
                program: id,
                slots: &self.batch.buffer_slot_scratch,
            };
            if let Some((last_frame, missing_warned, group)) =
                self.shaders.program_buffer_groups.get_mut(&lookup)
            {
                *last_frame = self.frame.frame_number;
                let needs_warn = any_missing && !*missing_warned && unread.is_none();
                let group = group.clone();
                let mut now_warned = *missing_warned;
                if needs_warn {
                    *missing_warned = true;
                    now_warned = true;
                    for (k, b) in program.buffers.iter().enumerate() {
                        let slot = self.batch.buffer_slot_scratch[k];
                        if !slot.counter && slot.handle == 0 {
                            let name = &b.name;
                            self.warn_once(
                WarnKey::NamedTwo(
                    WarnKind::DrawBuf,
                    PropName::intern(shader),
                    PropName::intern(name),
                ),
                || {
                                format!(
                                    "shader `{shader}` reads buffer `{name}`, which nothing set: it reads zeros"
                                )
                            });
                        }
                    }
                }
                if can_fast_cache {
                    let mut bound_handles: Vec<u64> = self
                        .batch
                        .buffer_slot_scratch
                        .iter()
                        .filter_map(|s| (s.handle != 0 && !s.texture).then_some(s.handle))
                        .collect();
                    bound_handles.sort_unstable();
                    bound_handles.dedup();
                    self.shaders.fast_buffer_bgs.insert(
                        id,
                        FastBufferBindGroup {
                            global_buffers_revision: self.shader_state.global_buffers_revision,
                            buffer_group_epoch: self.shaders.buffer_group_epoch,
                            pending_batch: self.batch.batch_id,
                            last_frame: self.frame.frame_number,
                            missing_warned: now_warned,
                            bound_handles,
                            bg: group.clone(),
                        },
                    );
                }
                return Ok(Some(group));
            }
        }

        if any_missing && self.resources.empty_storage.is_none() {
            self.resources.empty_storage =
                Some(self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("unbound empty storage"),
                    size: 256,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                }));
        }
        let slot_keys = self.batch.buffer_slot_scratch.clone();
        let mut missing = Vec::new();
        let buf_count = program.buffers.len();
        let mut bound: Vec<wgpu::Buffer> = Vec::with_capacity(buf_count);
        for (slot, b) in slot_keys[..buf_count].iter().zip(&program.buffers) {
            let buffer = if slot.counter {
                self.resources.buffers[&slot.handle].counter.clone()
            } else if slot.handle != 0 {
                Some(self.resources.buffers[&slot.handle].buffer.clone())
            } else {
                None
            };
            bound.push(buffer.unwrap_or_else(|| {
                missing.push(b.name.clone());
                self.resources.empty_storage.clone().unwrap()
            }));
        }
        let mut entries: Vec<wgpu::BindGroupEntry<'_>> = bound
            .iter()
            .enumerate()
            .map(|(k, buffer)| wgpu::BindGroupEntry {
                binding: k as u32,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        for (j, slot) in slot_keys[buf_count..].iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: (buf_count + j) as u32,
                resource: wgpu::BindingResource::TextureView(
                    &self.resources.textures[&slot.handle].storage_views[0],
                ),
            });
        }
        if cfg!(test) || crate::stage_profile::is_enabled() {
            self.frame.perf.bg_creates += 1;
        }
        let group = self
            .gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("unbound draw buffers"),
                layout: self.shaders.compiled.buffer_layout(id).ok_or(())?,
                entries: &entries,
            });
        let mut suppressed_warning = false;
        for name in missing {
            if unread == Some(name.as_ref()) {
                suppressed_warning = true;
                continue;
            }
            self.warn_once(
                WarnKey::NamedTwo(
                    WarnKind::DrawBuf,
                    PropName::intern(shader),
                    PropName::intern(&name),
                ),
                || {
                    format!(
                        "shader `{shader}` reads buffer `{name}`, which nothing set: it reads zeros"
                    )
                },
            );
        }
        let missing_warned = !suppressed_warning;

        if can_fast_cache {
            let mut bound_handles: Vec<u64> = slot_keys
                .iter()
                .filter_map(|s| (s.handle != 0 && !s.texture).then_some(s.handle))
                .collect();
            bound_handles.sort_unstable();
            bound_handles.dedup();
            self.shaders.fast_buffer_bgs.insert(
                id,
                FastBufferBindGroup {
                    global_buffers_revision: self.shader_state.global_buffers_revision,
                    buffer_group_epoch: self.shaders.buffer_group_epoch,
                    pending_batch: self.batch.batch_id,
                    last_frame: self.frame.frame_number,
                    missing_warned,
                    bound_handles,
                    bg: group.clone(),
                },
            );
        }
        self.shaders.program_buffer_groups.insert(
            BufferGroupKey {
                program: id,
                slots: slot_keys,
            },
            (self.frame.frame_number, missing_warned, group.clone()),
        );
        Ok(Some(group))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn cache_fast_texture_bg(
        &mut self,
        handle: u64,
        id: u32,
        override_hash: u64,
        main_override: u64,
        overrides: &[(PropName, owned::PropertyValue)],
        override_indices: &[usize],
        space: i32,
        slots: &[TextureSlotKey],
        bg: wgpu::BindGroup,
    ) {
        let key = (id, override_hash);
        if let Some(mat) = self.resources.materials.get(&handle)
            && mat.fast_texture_bgs.len() >= MAX_FAST_TEXTURE_BGS_PER_MATERIAL
            && !mat.fast_texture_bgs.contains_key(&key)
        {
            return;
        }
        let mut bound_handles: Vec<u64> = slots
            .iter()
            .filter_map(|s| {
                let plain = handle::split(s.raw).0;
                (plain != 0).then_some(plain)
            })
            .collect();
        bound_handles.sort_unstable();
        bound_handles.dedup();
        let any_render_target = bound_handles.iter().any(|h| {
            self.resources
                .textures
                .get(h)
                .is_some_and(|t| t.render_target || t.depth_only)
        });
        let override_textures: Box<[(PropName, u64)]> = if override_indices.is_empty() {
            Box::new([])
        } else {
            override_indices
                .iter()
                .filter_map(|&idx| {
                    let (name, v) = overrides.get(idx)?;
                    if let owned::PropertyValue::Texture { handle: h, .. } = *v {
                        Some((*name, h))
                    } else {
                        None
                    }
                })
                .collect()
        };
        let Some(mat) = self.resources.materials.get_mut(&handle) else {
            return;
        };
        mat.fast_texture_bgs.insert(
            key,
            FastTextureBindGroup {
                space,
                main_override,
                global_textures_revision: self.shader_state.global_textures_revision,
                texture_group_epoch: self.shaders.texture_group_epoch,
                target_generation: self.targets.target_generation,
                any_render_target,
                pending_batch: self.batch.batch_id,
                last_frame: self.frame.frame_number,
                override_textures,
                bound_handles,
                bg,
            },
        );
    }

    pub(super) fn program_bind_group(
        &mut self,
        handle: u64,
        id: u32,
        space: i32,
        overrides: &[(PropName, owned::PropertyValue)],
        has_texture_override: bool,
        main_override: u64,
    ) -> Option<wgpu::BindGroup> {
        let override_hash = texture_overrides_hash(overrides, has_texture_override, main_override);
        if let Some(mat) = self.resources.materials.get_mut(&handle)
            && let Some(fast) = mat.fast_texture_bgs.get_mut(&(id, override_hash))
            && fast.space == space
            && fast.main_override == main_override
            && fast.global_textures_revision == self.shader_state.global_textures_revision
            && fast.texture_group_epoch == self.shaders.texture_group_epoch
            && (!fast.any_render_target
                || (fast.target_generation == self.targets.target_generation
                    && fast.bound_handles.iter().all(|h| {
                        self.resources
                            .textures
                            .get(h)
                            .is_none_or(|t| !(t.depth_copy.is_some() && t.depth_copy_dirty))
                    })))
            && texture_overrides_match(overrides, has_texture_override, &fast.override_textures)
        {
            fast.last_frame = self.frame.frame_number;
            if fast.pending_batch != self.batch.batch_id {
                fast.pending_batch = self.batch.batch_id;
                for &h in &fast.bound_handles {
                    self.batch.pending_texture_handles.insert(h);
                }
            }
            return Some(fast.bg.clone());
        }
        let program = self.shaders.compiled.program(id).clone();
        let plan = {
            let mat = self.resources.materials.get_mut(&handle)?;
            if let Some(p) = mat.texture_plans.get(&id) {
                p.clone()
            } else {
                let built = Arc::new(MaterialTexturePlan::build(
                    &mat.resolved,
                    &program,
                    self.shaders.compiled.texture_names(id),
                ));
                mat.texture_plans.insert(id, built.clone());
                built
            }
        };
        let is_2d = |dim: unbound_shaders::TextureDim| dim == unbound_shaders::TextureDim::D2;

        // Collect only the texture overrides once when the draw actually has any.
        self.batch.texture_override_scratch.clear();
        if has_texture_override {
            for (idx, (_, v)) in overrides.iter().enumerate() {
                if matches!(v, owned::PropertyValue::Texture { .. }) {
                    self.batch.texture_override_scratch.push(idx);
                }
            }
        }
        let has_overrides = !self.batch.texture_override_scratch.is_empty();

        self.batch.texture_slot_scratch.clear();
        let mut cached = !plan.any_uncacheable;
        let mut all_pure_fast = !plan.any_uncacheable;
        for (k, entry) in plan.slots.iter().enumerate() {
            let mut raw_h = entry.material_handle;
            if has_overrides {
                for &idx in &self.batch.texture_override_scratch {
                    if overrides[idx].0 == entry.name
                        && let owned::PropertyValue::Texture { handle: h, .. } = overrides[idx].1
                    {
                        raw_h = h;
                        break;
                    }
                }
            }
            if raw_h == 0 && !entry.declares {
                raw_h = entry.global_slot.find_handle(
                    &self.shader_state.globals,
                    &self.shader_state.globals_index,
                    entry.name,
                );
            }
            // Typed 2D _MainTex slots use the program layout, but still receive a
            // renderer's main texture (a sprite's, for example).
            if entry.is_main_2d && main_override != 0 {
                raw_h = main_override;
            }
            if raw_h == 0 {
                // Handle 0 is never a GPU texture; all built-in defaults have generation 0.
                debug_assert!(!self.resources.textures.contains_key(&0));
                self.batch.texture_slot_scratch.push(TextureSlotKey {
                    raw: 0,
                    generation: 0,
                    default_tag: entry.default_tag,
                });
                continue;
            }
            let (mut base, element) = handle::split_element(raw_h);
            let depth = element == handle::Element::Depth;
            let stencil = element == handle::Element::Stencil;
            let slot = entry.slot;
            let dim = entry.dim;
            let needs_depth_copy_check =
                entry.is_2d && !slot.comparison && !slot.depth() && !slot.multisampled;

            // Fast path: single `self.resources.textures` lookup for ordinary color textures and
            // depth-only / depth-element textures whose float-sampled depth copy already exists.
            // When `t.depth_copy_dirty` is true, the bind group view itself is unchanged; schedule
            // the depth-copy refresh via `depth_reads` while preserving `all_pure_fast` so the
            // first post-shadow material still populates `fast_texture_bgs` and cross-batch
            // `srp_cache`.
            let fast_depth_element = element == handle::Element::Depth
                && !slot.multisampled
                && slot.sample == SampleKind::Float
                && entry.is_2d;
            if (element == handle::Element::Default || fast_depth_element)
                && let Some(t) = self.resources.textures.get(&base)
                && t.native_depth.is_none()
                && (!(fast_depth_element || (needs_depth_copy_check && t.format == 5))
                    || t.depth_copy.as_ref().is_some_and(|copy| {
                        fast_depth_element
                            || !resources::depth_copy_fills_color()
                            || resources::filled_depth_copy(copy.texture().format())
                    }))
                && (fast_depth_element
                    || !(!slot.integer() && resources::is_integer(t.texture.format())))
            {
                let needs_copy_refresh = (fast_depth_element
                    || (needs_depth_copy_check && t.format == 5))
                    && t.depth_copy_dirty;
                if self.drawn_into_entry(base, t) {
                    cached = false;
                    all_pure_fast = false;
                }
                self.batch.texture_slot_scratch.push(TextureSlotKey {
                    raw: raw_h,
                    generation: t.generation,
                    default_tag: entry.default_tag,
                });
                if needs_copy_refresh {
                    self.batch.depth_reads.insert(base, true);
                }
                continue;
            }
            all_pure_fast = false;

            let name = &program.textures[k];
            // A handle may name the texture's depth element (render protocol 6): its view comes
            // from the depth copy, brought up to date for this draw even when cached.
            if !slot.multisampled
                && self
                    .resources
                    .textures
                    .get(&base)
                    .is_some_and(|t| t.native_depth.is_some())
            {
                if !depth && self.resources.textures[&base].format == 5 {
                    self.depth_element_view(base);
                } else if depth || slot.depth() {
                    self.batch.depth_reads.entry(base).or_insert(false);
                }
            }
            if !slot.multisampled && depth {
                if slot.sample == SampleKind::Float && entry.is_2d {
                    self.depth_element_view(base);
                } else if !(slot.depth() && entry.is_2d) {
                    let name = name.clone();
                    self.warn_once(
                        WarnKey::Named(WarnKind::DepthElementSlot, id as u64, PropName::intern(&name)),
                        || {
                        format!(
                            "texture `{name}` samples a render texture's depth element, which its slot ({:?}, {dim:?}) cannot read; the slot reads its default",
                            slot.sample
                        )
                    });
                }
            }
            if !slot.integer() && !depth && !stencil && self.unreadable_as_float(base, name) {
                base = 0;
                if !slot.multisampled {
                    raw_h = 0;
                }
            }
            // A depth-only texture a slot reads outside a comparison reads its filled copy.
            if needs_depth_copy_check {
                self.fill_depth_copy(base);
            }
            // A texture the target draws into is read through a copy made for this draw.
            if self.drawn_into(base) {
                cached = false;
            }
            let generation = if entry.is_2d {
                self.texture_or_default(base, &entry.default_name, space)
                    .generation
            } else {
                self.resources
                    .textures
                    .get(&base)
                    .map_or(0, |t| t.generation)
            };
            self.batch.texture_slot_scratch.push(TextureSlotKey {
                raw: raw_h,
                generation,
                default_tag: entry.default_tag,
            });
        }

        for slot in &self.batch.texture_slot_scratch {
            let plain = handle::split(slot.raw).0;
            if plain != 0 {
                self.batch.pending_texture_handles.insert(plain);
            }
        }

        if cached {
            let lookup = TextureGroupLookup {
                program: id,
                space,
                slots: &self.batch.texture_slot_scratch,
            };
            if let Some((last_frame, bg)) = self.shaders.program_texture_groups.get_mut(&lookup) {
                *last_frame = self.frame.frame_number;
                let bg = bg.clone();
                if all_pure_fast {
                    let slots = std::mem::take(&mut self.batch.texture_slot_scratch);
                    let ov_idx = std::mem::take(&mut self.batch.texture_override_scratch);
                    self.cache_fast_texture_bg(
                        handle,
                        id,
                        override_hash,
                        main_override,
                        overrides,
                        &ov_idx,
                        space,
                        &slots,
                        bg.clone(),
                    );
                    self.batch.texture_override_scratch = ov_idx;
                    self.batch.texture_slot_scratch = slots;
                }
                return Some(bg);
            }
        }

        let slot_keys = self.batch.texture_slot_scratch.clone();
        let count = slot_keys.len();
        let mut views = Vec::with_capacity(count);
        let mut samplers = Vec::with_capacity(count);
        for (k, slot_key) in slot_keys.iter().enumerate() {
            let raw_h = slot_key.raw;
            let (mut h, element) = handle::split_element(raw_h);
            let depth_element = element == handle::Element::Depth;
            let stencil_element = element == handle::Element::Stencil;
            let name = &program.textures[k];
            let entry = &plan.slots[k];
            let default = &entry.default_name;
            let dim = entry.dim;
            let slot = entry.slot;
            if slot.multisampled && !slot.integer() && !depth_element && !stencil_element {
                let is_int = self
                    .resources
                    .textures
                    .get(&h)
                    .is_some_and(|t| resources::is_integer(t.texture.format()));
                if is_int {
                    h = 0;
                }
            }

            // A sampler is the texture's, or the state its name spells where the program could
            // not pair it with one texture (samples through inline samplers use their texture's
            // own sampler: `unbound_shaders`' samplers module); comparison samplers compare
            // less-or-equal (Unity's shadow maps, without reversed depth).
            let mut key = match slot.inline {
                Some(inline) => resources::SamplerKey::inline(inline),
                None if is_2d(dim) => self.texture_or_default(h, default, space).sampler_key,
                None => self
                    .resources
                    .textures
                    .get(&h)
                    .map_or(resources::SamplerKey::LINEAR_CLAMP, |t| t.sampler_key),
            };
            // The global setting is every 2D and 2D array texture's, render textures included
            // (tests/projects/samplerbias `--target-control`; a render texture's own level is 0
            // where its depth buffer turns anisotropy off: managed
            // RenderTexture.SamplerAnisoLevel); shadow maps compare and cubemaps keep their own
            // level (measured, tests/projects/urp's reflection under ForceEnable).
            let planar = is_2d(dim) || dim == unbound_shaders::TextureDim::D2Array;
            if slot.inline.is_none() && !slot.comparison && planar {
                key.aniso = self.effective_aniso(key.aniso);
            }
            if slot.comparison {
                let state = self
                    .resources
                    .textures
                    .get(&h)
                    .filter(|t| t.depth_texture.is_some())
                    .and_then(|t| t.depth_compare);
                key.compare = resources::depth_comparison_mode(
                    state,
                    slot.inline.is_some(),
                    self.gpu.stored_depth_reads,
                );
                if state == Some(false)
                    && slot.inline.is_none()
                    && self.gpu.warn_stored_depth_fallback
                {
                    self.warn_once(
                        WarnKey::Tag(WarnKind::StoredDepthCompare),
                        resources::stored_depth_warning,
                    );
                }
            }
            if slot.inline.is_none() {
                key.lod_bias_bits = self.sampler_lod_bias(h);
            }

            if slot.multisampled {
                let resolved = if stencil_element && slot.sample == SampleKind::Uint && is_2d(dim) {
                    self.stencil_element_view(h, true)
                } else {
                    self.multisampled_view(raw_h, dim, slot.sample, space)
                };
                let Some(view) = resolved.filter(|_| !self.drawn_into(h)) else {
                    let name = name.clone();
                    self.warn_once(
                        WarnKey::NamedPair(
                            WarnKind::MultisampledSlot,
                            id as u64,
                            PropName::intern(&name),
                            h,
                        ),
                        || format!(
                        "multisampled texture `{name}` requires a compatible 2D bindTextureMS render texture distinct from the draw target: the draw is skipped"));
                    return None;
                };
                samplers.push(self.sampler(resources::SamplerKey {
                    filter: 0,
                    aniso: 1,
                    compare: 0,
                    ..key
                }));
                views.push(view);
            } else if slot.integer() {
                // Integer slots read stencil views when bound with StencilElement, or integer
                // textures / bit-copied float values otherwise.
                let signed = slot.sample == SampleKind::Sint;
                let texture = self.resources.textures.get(&h);
                let integer_view = if stencil_element && !signed && is_2d(dim) {
                    self.stencil_element_view(h, false)
                } else if dim == unbound_shaders::TextureDim::D2Array
                    && texture.is_none()
                    && !depth_element
                    && !stencil_element
                {
                    Some(self.integer_array_default(signed, space))
                } else if !is_2d(dim)
                    || depth_element
                    || stencil_element
                    || texture.is_some_and(|t| t.layers > 1 || t.volume)
                {
                    let name = name.clone();
                    self.warn_once(
                        WarnKey::NamedPair(
                            WarnKind::IntegerSlot,
                            id as u64,
                            PropName::intern(&name),
                            h,
                        ),
                        || {
                        format!("integer texture `{name}` ({dim:?}) of a shader is bound to texture {h}, whose shape or element it cannot read: the draw is skipped")
                    });
                    return None;
                } else if let Some(t) = texture {
                    let format = t.texture.format();
                    if resources::is_integer(format) {
                        let same = format.sample_type(None, None)
                            == Some(if signed {
                                wgpu::TextureSampleType::Sint
                            } else {
                                wgpu::TextureSampleType::Uint
                            });
                        let view = (same && !self.drawn_into(h)).then(|| t.view.clone());
                        match view {
                            Some(view) => Some(view),
                            None if same => self.feedback_view(h, space),
                            None => {
                                let name = name.clone();
                                self.warn_once(
                                    WarnKey::NamedPair(
                                        WarnKind::IntSign,
                                        id as u64,
                                        PropName::intern(&name),
                                        h,
                                    ),
                                    || {
                                    format!("integer texture `{name}` reads the {format:?} render texture {h} of the other signedness: it reads zeros")
                                });
                                None
                            }
                        }
                    } else {
                        // The sampled view's size: the mips a mipmap limit keeps.
                        let (width, height, source) = (
                            (t.width >> t.mip_base).max(1),
                            (t.height >> t.mip_base).max(1),
                            self.sampled_texture_view(t, space),
                        );
                        let fits = self
                            .shaders
                            .bit_views
                            .get(&(h, signed))
                            .is_some_and(|(w, hh, _)| *w == width && *hh == height);
                        if !fits {
                            let view = self
                                .gpu
                                .device
                                .create_texture(&wgpu::TextureDescriptor {
                                    label: Some("unbound integer bits"),
                                    size: wgpu::Extent3d {
                                        width,
                                        height,
                                        depth_or_array_layers: 1,
                                    },
                                    mip_level_count: 1,
                                    sample_count: 1,
                                    dimension: wgpu::TextureDimension::D2,
                                    format: if signed {
                                        wgpu::TextureFormat::Rgba32Sint
                                    } else {
                                        wgpu::TextureFormat::Rgba32Uint
                                    },
                                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                                        | wgpu::TextureUsages::TEXTURE_BINDING,
                                    view_formats: &[],
                                })
                                .create_view(&wgpu::TextureViewDescriptor::default());
                            self.shaders
                                .bit_views
                                .insert((h, signed), (width, height, view));
                        }
                        let target = self.shaders.bit_views[&(h, signed)].2.clone();
                        self.batch.pre_draw.push(DepthCopy {
                            depth: source,
                            target: target.clone(),
                            kind: if signed {
                                CopyKind::SintBits
                            } else {
                                CopyKind::UintBits
                            },
                        });
                        Some(target)
                    }
                } else {
                    None
                };
                // Integers are read unfiltered.
                samplers.push(self.sampler(resources::SamplerKey {
                    filter: 0,
                    wrap_u: 1,
                    wrap_v: 1,
                    wrap_w: 0,
                    aniso: 1,
                    compare: 0,
                    lod_bias_bits: 0,
                    base_level_only: false,
                }));
                let view = match integer_view {
                    Some(view) => view,
                    None => self.integer_default(signed),
                };
                views.push(view);
            } else if depth_element && slot.sample == SampleKind::Float && is_2d(dim) {
                samplers.push(self.sampler(key));
                let view = match self.depth_element_view(h) {
                    Some(view) => view,
                    None => self
                        .texture_or_default(0, default, space)
                        .view_for(space)
                        .clone(),
                };
                views.push(view);
            } else if (depth_element && !slot.depth()) || stencil_element {
                // A depth or stencil element the slot or the texture cannot provide: the slot's default.
                samplers.push(self.sampler(key));
                views.push(match is_2d(dim) {
                    true => self
                        .texture_or_default(0, default, space)
                        .view_for(space)
                        .clone(),
                    false => self.dim_default(dim, default),
                });
            } else if slot.depth() {
                samplers.push(self.sampler(key));
                // The texture's depth when its shape is the slot's, else a far-plane default.
                let cube_slot = dim == unbound_shaders::TextureDim::Cube;
                let view = self
                    .resources
                    .textures
                    .get(&h)
                    .filter(|t| t.cube == cube_slot)
                    .and_then(|t| {
                        let v = t
                            .depth_sample
                            .clone()
                            .or_else(|| t.native_depth.as_ref().map(|r| r.sample.clone()))?;
                        Some((t.depth_texture.clone(), v))
                    });
                let view = match view {
                    Some((depth_tex, v)) => {
                        if let Some(dt) = depth_tex {
                            self.shaders.depth_textures_sampled.insert(dt);
                        }
                        v
                    }
                    None => self.depth_default(cube_slot),
                };
                views.push(view);
            } else if is_2d(dim) && self.drawn_into(h) {
                samplers.push(self.sampler(key));
                let view = match self.feedback_view(h, space) {
                    Some(view) => view,
                    None => self
                        .texture_or_default(0, default, space)
                        .view_for(space)
                        .clone(),
                };
                views.push(view);
            } else if is_2d(dim) {
                samplers.push(self.sampler(key));
                views.push(
                    self.sampled_texture_view(self.texture_or_default(h, default, space), space),
                );
            } else if self.drawn_into(h) {
                samplers.push(self.sampler(key));
                let name = name.clone();
                self.warn_once(
                    WarnKey::NamedPair(
                        WarnKind::FeedbackDim,
                        id as u64,
                        PropName::intern(&name),
                        h,
                    ),
                    || {
                    format!("texture `{name}` ({dim:?}) samples render texture {h} while drawing into it: it reads its default")
                });
                views.push(self.dim_default(dim, default));
            } else {
                samplers.push(self.sampler(key));
                // A cubemap bound to a cube slot, a 3D texture to a 3D slot, a 2D texture (of
                // any layers) to an array slot; anything else reads the slot's default.
                use unbound_shaders::TextureDim;
                let bound = self.resources.textures.get(&h).and_then(|t| match dim {
                    TextureDim::Cube if t.cube => Some(self.sampled_texture_view(t, space)),
                    TextureDim::CubeArray if t.cube_array => {
                        Some(self.sampled_texture_view(t, space))
                    }
                    TextureDim::D3 if t.volume => Some(self.sampled_texture_view(t, space)),
                    TextureDim::D2Array if !t.cube && !t.volume => {
                        if let Some(view) = self.resolved_array_view(t, space) {
                            return Some(view);
                        }
                        if t.array && t.layers > 1 {
                            return Some(self.sampled_texture_view(t, space));
                        }
                        let srgb = space == 1 && t.srgb_view.is_some();
                        let format = srgb.then_some(t.texture.format().add_srgb_suffix());
                        Some(resources::create_sampled_view(
                            &t.texture,
                            wgpu::TextureViewDescriptor {
                                format,
                                dimension: Some(wgpu::TextureViewDimension::D2Array),
                                usage: resources::view_usage(&t.texture, format),
                                base_mip_level: t.mip_base,
                                ..Default::default()
                            },
                            t.alpha_only,
                        ))
                    }
                    _ => None,
                });
                match bound {
                    Some(view) => views.push(view),
                    None => views.push(self.dim_default(dim, default)),
                }
            }
        }
        let mut entries = Vec::with_capacity(2 * count + program.texture_aliases.len());
        for (k, (view, sampler)) in views.iter().zip(&samplers).enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: 2 * k as u32,
                resource: wgpu::BindingResource::TextureView(view),
            });
            // Only the samplers the program samples through are bindings of its layout.
            let slot = program.texture_slots.get(k).copied().unwrap_or_default();
            if !slot.sampler {
                continue;
            }
            entries.push(wgpu::BindGroupEntry {
                binding: 2 * k as u32 + 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            });
        }
        // A further variable of a texture shows what its slot does.
        for (j, &slot) in program.texture_aliases.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: (2 * views.len() + j) as u32,
                resource: wgpu::BindingResource::TextureView(&views[slot as usize]),
            });
        }
        if cfg!(test) || crate::stage_profile::is_enabled() {
            self.frame.perf.bg_creates += 1;
        }
        let bg = self
            .gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("unbound program textures"),
                layout: self.shaders.compiled.texture_layout(id),
                entries: &entries,
            });

        if cached {
            if all_pure_fast {
                let ov_idx = std::mem::take(&mut self.batch.texture_override_scratch);
                self.cache_fast_texture_bg(
                    handle,
                    id,
                    override_hash,
                    main_override,
                    overrides,
                    &ov_idx,
                    space,
                    &slot_keys,
                    bg.clone(),
                );
                self.batch.texture_override_scratch = ov_idx;
            }
            self.shaders.program_texture_groups.insert(
                TextureGroupKey {
                    program: id,
                    space,
                    slots: slot_keys,
                },
                (self.frame.frame_number, bg.clone()),
            );
        }
        Some(bg)
    }

    /// What an integer-texel array slot with nothing bound reads: the bits of Unity's default
    /// array texture, one gray texel (8-bit 128, sampled through an sRGB view in a Linear color
    /// space project, as the default textures are), read as a float texture's bits are (by the
    /// same copy); zeros outside it (measured on OpenGL Core and Vulkan: tests/projects/rtdepth
    /// controls ctl.uintArray). Made once; the 1x1 copy runs before every draw that reads it,
    /// as the copies of bound textures do.
    pub(super) fn integer_array_default(&mut self, signed: bool, space: i32) -> wgpu::TextureView {
        /// The default array texture's gray (measured: ctl.uintArray's alpha, 128/255).
        const GRAY: u8 = 128;
        let key = (signed, space == 1);
        let kind = if signed {
            CopyKind::SintBits
        } else {
            CopyKind::UintBits
        };
        if let Some((source, target, view)) = self.resources.integer_array_defaults.get(&key) {
            let (source, target, view) = (source.clone(), target.clone(), view.clone());
            self.batch.pre_draw.push(DepthCopy {
                depth: source,
                target,
                kind,
            });
            return view;
        }
        let one = wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        };
        let gray_format = if !self.gpu.view_formats_supported && key.1 {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let gray = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound default array gray"),
            size: one,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: gray_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: if self.gpu.view_formats_supported {
                &[wgpu::TextureFormat::Rgba8UnormSrgb]
            } else {
                &[]
            },
        });
        self.gpu.queue.write_texture(
            gray.as_image_copy(),
            &[GRAY; 4],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            one,
        );
        let source = gray.create_view(&wgpu::TextureViewDescriptor {
            format: (self.gpu.view_formats_supported && key.1)
                .then_some(wgpu::TextureFormat::Rgba8UnormSrgb),
            ..Default::default()
        });
        let bits = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound integer array default"),
            size: one,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if signed {
                wgpu::TextureFormat::Rgba32Sint
            } else {
                wgpu::TextureFormat::Rgba32Uint
            },
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let target = bits.create_view(&wgpu::TextureViewDescriptor::default());
        self.batch.pre_draw.push(DepthCopy {
            depth: source.clone(),
            target: target.clone(),
            kind,
        });
        let view = bits.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        self.resources
            .integer_array_defaults
            .insert(key, (source, target, view.clone()));
        view
    }

    /// Zeros for an integer-texel slot (signed or unsigned).
    pub(super) fn integer_default(&mut self, signed: bool) -> wgpu::TextureView {
        if let Some(view) = &self.resources.integer_defaults[signed as usize] {
            return view.clone();
        }
        let format = if signed {
            wgpu::TextureFormat::Rgba32Sint
        } else {
            wgpu::TextureFormat::Rgba32Uint
        };
        // New textures are zeroed.
        let view = self
            .gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("unbound integer default"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.resources.integer_defaults[signed as usize] = Some(view.clone());
        view
    }

    /// A 1x1 depth texture at the far plane (1): what an unbound depth texture reads, so that
    /// comparisons against it pass (an absent shadow map shadows nothing).
    pub(super) fn depth_default(&mut self, cube: bool) -> wgpu::TextureView {
        if let Some(view) = &self.resources.depth_default[cube as usize] {
            return view.clone();
        }
        let layers = if cube { 6 } else { 1 };
        // Cleared to the far depth of the device.
        let far = self.gpu.conventions.depth(1.0);
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound default depth"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        for layer in 0..layers {
            let face = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            });
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound default depth clear"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &face,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(far),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        self.gpu.queue.submit([encoder.finish()]);
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(if cube {
                wgpu::TextureViewDimension::Cube
            } else {
                wgpu::TextureViewDimension::D2
            }),
            ..Default::default()
        });
        self.resources.depth_default[cube as usize] = Some(view.clone());
        view
    }

    /// The error shader's program.
    pub(super) fn error_program(&mut self) -> unbound_shaders::Program {
        if let Some(p) = &self.shaders.error_program {
            return p.clone();
        }
        let lab = self.shaders.resolver.error_shader();
        let material = owned::Material {
            shader: lab.name.clone(),
            ..Default::default()
        };
        let program = self
            .shaders
            .resolver
            .resolve(&material)
            .passes
            .first()
            .map(|p| p.program.clone())
            .expect("the error shader has a pass");
        self.shaders.error_program = Some(program.clone());
        program
    }

    pub(super) fn push_uniform(&mut self, u: DrawUniform) -> u32 {
        self.batch.uniforms.push(u);
        ((self.batch.uniforms.len() - 1) as u64 * DRAW_SLOT) as u32
    }

    /// Deduplicates the `@group(0) @binding(1)` per-draw uniform slot for compiled programs, which
    /// only read its `color` field (vertex tint). Cuts thousands of redundant 256-byte slots down
    /// to one slot per distinct vertex tint color per submission.
    pub(super) fn push_draw_color_uniform(&mut self, color: [f32; 4]) -> u32 {
        push_draw_color_uniform_parts(
            &mut self.batch.uniforms,
            &mut self.batch.white_draw_uniform,
            &mut self.batch.draw_color_uniforms,
            color,
        )
    }

    /// Sets the global texture `name` (0: none, the slots read their defaults).
    pub(super) fn set_global_texture(&mut self, name: &str, handle: u64) {
        let key = PropName::intern(name);
        if let Some(r) = random_write_target_register(name) {
            self.shader_state.uav_textures[r] = handle;
        }
        let value = owned::PropertyValue::Texture {
            handle,
            st: [1.0, 1.0, 0.0, 0.0],
        };
        let globals = Arc::make_mut(&mut self.shader_state.globals);
        match self.shader_state.globals_index.position(globals, key) {
            Some(i) => {
                if !same_property_value(&globals[i].1, &value) {
                    let old_is_buf = matches!(globals[i].1, owned::PropertyValue::Buffer(_));
                    globals[i].1 = value;
                    self.shader_state.globals_revision =
                        self.shader_state.globals_revision.wrapping_add(1);
                    self.shader_state.global_textures_revision =
                        self.shader_state.global_textures_revision.wrapping_add(1);
                    if old_is_buf {
                        self.shader_state.global_buffers.remove(&key);
                        self.shader_state.global_buffers_revision =
                            self.shader_state.global_buffers_revision.wrapping_add(1);
                        self.refresh_has_global_shadow_buffer();
                    }
                }
            }
            None => {
                globals.push((key, value));
                self.shader_state.globals_revision =
                    self.shader_state.globals_revision.wrapping_add(1);
                self.shader_state.global_textures_revision =
                    self.shader_state.global_textures_revision.wrapping_add(1);
            }
        }
    }
}
