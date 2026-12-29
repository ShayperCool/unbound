use super::RwReadCopyOp;
use super::bindings::Bound;
use super::formats::{collect_dispatch_formats, texture_dimension, wgpu_storage_format};
use super::types::{BufferCopyOp, DispatchOp};
use crate::executor::{Op, UnityRenderer};
use crate::protocol::{PropName, commands, owned::PropertyValue};
use unbound_shaders::{TextureDim, compute::ResourceKind};

impl UnityRenderer {
    /// A property of a dispatch: its own, else the global one (via O(1) `globals_index`).
    #[inline]
    pub(super) fn dispatch_value<'a>(
        properties: &'a [(PropName, PropertyValue)],
        globals: &'a [(PropName, PropertyValue)],
        globals_index: &crate::protocol::owned::NameIndex,
        name: PropName,
    ) -> Option<&'a PropertyValue> {
        if let Some((_, v)) = properties.iter().find(|(n, _)| *n == name) {
            return Some(v);
        }
        globals_index.find(globals, name)
    }

    /// The pipeline and bindings of a dispatch, or `None` (logged) when it cannot run.
    pub(in crate::executor) fn plan_dispatch(
        &mut self,
        d: &commands::Dispatch,
        keywords: &[crate::protocol::PropName],
        properties: &[(crate::protocol::PropName, PropertyValue)],
    ) -> Option<Op> {
        if self.shader_state.globals_index_revision != self.shader_state.globals_revision {
            self.shader_state
                .globals_index
                .refresh(&self.shader_state.globals);
            self.shader_state.globals_index_revision = self.shader_state.globals_revision;
        }
        // RW textures compile in the formats of the textures bound to them.
        let mut formats = std::mem::take(&mut self.shaders.compute_bindings.formats);
        collect_dispatch_formats(&self.resources.textures, properties, &mut formats);
        let gpu = self.kernel(
            d.file.as_str(),
            d.kernel.as_str(),
            keywords,
            &formats,
            properties,
        );
        self.shaders.compute_bindings.formats = formats;
        let gpu = gpu.ok()?;
        let space = self.targets.color_space;
        let mut bound = std::mem::take(&mut self.shaders.compute_bindings.scratch);
        bound.clear();
        let mut pre_copies: Vec<RwReadCopyOp> = Vec::new();
        let mut written_shadow_buffers: Vec<(u64, u64)> = Vec::new();
        let result = (|| {
            for ((block, &block_name), &(offset_name, size_name)) in gpu
                .kernel
                .blocks
                .iter()
                .zip(&gpu.block_names)
                .zip(&gpu.constant_names)
            {
                // Bind the original GPU buffer so earlier GPU writes remain ordered and visible.
                if let Some(PropertyValue::Buffer(handle)) = Self::dispatch_value(
                    properties,
                    &self.shader_state.globals,
                    &self.shader_state.globals_index,
                    block_name,
                ) {
                    let integer = |name: PropName| match Self::dispatch_value(
                        properties,
                        &self.shader_state.globals,
                        &self.shader_state.globals_index,
                        name,
                    ) {
                        Some(PropertyValue::Int(value)) => (*value).max(0) as u64,
                        _ => 0,
                    };
                    let offset = integer(offset_name);
                    let size = integer(size_name);
                    let valid = self.resources.buffers.get(handle).filter(|b| {
                        b.buffer.usage().contains(wgpu::BufferUsages::UNIFORM)
                            && offset.is_multiple_of(
                                self.gpu.device.limits().min_uniform_buffer_offset_alignment as u64,
                            )
                            && size >= block.size.max(16) as u64
                            && offset.checked_add(size).is_some_and(|end| end <= b.size)
                    });
                    let Some(buffer) = valid else {
                        self.warn_once(
                            crate::executor::WarnKey::NamedTwo(
                                crate::executor::WarnKind::KernelConstant,
                                d.kernel,
                                PropName::intern(&block.name),
                            ),
                            || format!("kernel `{}`: constant buffer `{}` is missing, too small, unaligned or lacks Constant usage: the dispatch is skipped", d.kernel, block.name),
                        );
                        return None;
                    };
                    self.batch.pending_buffer_handles.insert(*handle);
                    bound.push((
                        block.binding,
                        Bound::Buffer(buffer.buffer.clone(), offset, wgpu::BufferSize::new(size)),
                    ));
                    continue;
                }
            }
            for (resource_index, r) in gpu.kernel.resources.iter().enumerate() {
                let value = Self::dispatch_value(
                    properties,
                    &self.shader_state.globals,
                    &self.shader_state.globals_index,
                    gpu.resource_names[resource_index],
                );
                match &r.kind {
                    ResourceKind::Buffer { .. }
                        if gpu.counter_owner_names[resource_index].is_some() =>
                    {
                        // The hidden counter of the buffer bound to the name before the suffix.
                        let owner_prop = gpu.counter_owner_names[resource_index].unwrap();
                        let owner = owner_prop.as_str();
                        let bound_to = match Self::dispatch_value(
                            properties,
                            &self.shader_state.globals,
                            &self.shader_state.globals_index,
                            owner_prop,
                        ) {
                            Some(PropertyValue::Buffer(h)) => Some(*h),
                            _ => None,
                        };
                        let counter = bound_to
                            .and_then(|h| self.resources.buffers.get_mut(&h))
                            .and_then(|b| {
                                b.counter_used |= b.counter.is_some();
                                b.counter.clone()
                            });
                        let Some(counter) = counter else {
                            self.warn_once(
                                crate::executor::WarnKey::NamedTwo(crate::executor::WarnKind::KernelCount, d.kernel, owner_prop),
                                || {
                            format!(
                                "kernel `{}` uses the counter of buffer `{owner}`, which is not set or not an Append or Counter buffer: the dispatch is skipped",
                                d.kernel
                            )
                        });
                            return None;
                        };
                        if let Some(h) = bound_to {
                            self.batch.pending_buffer_handles.insert(h);
                        }
                        bound.push((r.binding, Bound::Buffer(counter, 0, None)));
                    }
                    ResourceKind::Buffer { read_only } => {
                        let buf_handle = match value {
                            Some(PropertyValue::Buffer(h)) => Some(*h),
                            _ => None,
                        };
                        let Some(b) = buf_handle.and_then(|h| self.resources.buffers.get_mut(&h))
                        else {
                            self.warn_once(
                                crate::executor::WarnKey::NamedTwo(
                                    crate::executor::WarnKind::KernelBuf,
                                    d.kernel,
                                    gpu.resource_names[resource_index],
                                ),
                                || {
                                format!(
                                    "kernel `{}`: buffer `{}` is not set: the dispatch is skipped",
                                    d.kernel, r.name
                                )
                            });
                            return None;
                        };
                        if !read_only {
                            b.revision = b.revision.wrapping_add(1);
                            if b.shadow.is_some()
                                && let Some(h) = buf_handle
                            {
                                written_shadow_buffers.push((h, b.size));
                            }
                        }
                        let gpu_buf = b.buffer.clone();
                        if let Some(h) = buf_handle {
                            self.batch.pending_buffer_handles.insert(h);
                        }
                        bound.push((r.binding, Bound::Buffer(gpu_buf, 0, None)));
                    }
                    ResourceKind::Texture {
                        dim,
                        sample,
                        multisampled,
                    } => {
                        let raw_handle = match value {
                            Some(PropertyValue::Texture { handle, .. }) => *handle,
                            Some(PropertyValue::Image { handle, .. }) => *handle,
                            _ => 0,
                        };
                        let (handle, element) = crate::protocol::handle::split_element(raw_handle);
                        self.mark_pending_texture(handle);
                        if *multisampled {
                            let kind = match sample.as_str() {
                                "sint" => unbound_shaders::SampleKind::Sint,
                                "uint" => unbound_shaders::SampleKind::Uint,
                                "depth" => unbound_shaders::SampleKind::Depth,
                                _ => unbound_shaders::SampleKind::Float,
                            };
                            let view = if element == crate::protocol::handle::Element::Stencil
                                && sample == "uint"
                                && *dim == TextureDim::D2
                            {
                                self.stencil_element_view(handle, true)
                            } else {
                                self.multisampled_view(raw_handle, *dim, kind, space)
                            };
                            let Some(view) = view else {
                                self.warn_once(
                                    crate::executor::WarnKey::NamedTwo(
                                        crate::executor::WarnKind::KernelMultisampled,
                                        d.kernel,
                                        gpu.resource_names[resource_index],
                                    ),
                                    || format!(
                                    "kernel `{}`: multisampled texture `{}` requires a compatible 2D bindTextureMS render texture: the dispatch is skipped", d.kernel, r.name));
                                return None;
                            };
                            bound
                                .push((r.binding, Bound::View(Some(view.texture().clone()), view)));
                            continue;
                        }
                        if element == crate::protocol::handle::Element::Stencil {
                            if sample == "uint" && *dim == TextureDim::D2 {
                                let (source, view) = match self.stencil_element_view(handle, false)
                                {
                                    Some(view) => (Some(view.texture().clone()), view),
                                    None => (None, self.integer_default(false)),
                                };
                                bound.push((r.binding, Bound::View(source, view)));
                                continue;
                            }
                            let view = match sample.as_str() {
                                "sint" | "uint" if *dim == TextureDim::D2 => {
                                    self.integer_default(sample == "sint")
                                }
                                "sint" | "uint" => {
                                    self.warn_once(
                                        crate::executor::WarnKey::NamedTwo(
                                            crate::executor::WarnKind::KernelIntDim,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: missing or incompatible integer texture `{}` ({dim:?}): the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                "depth" if matches!(*dim, TextureDim::D2 | TextureDim::Cube) => {
                                    self.depth_default(*dim == TextureDim::Cube)
                                }
                                "depth" => {
                                    self.warn_once(
                                        crate::executor::WarnKey::NamedTwo(
                                            crate::executor::WarnKind::KernelDepthArray,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: depth texture `{}` ({dim:?}) has no depth texture of its shape: the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                _ => self.dim_default(*dim, "white"),
                            };
                            bound.push((r.binding, Bound::View(None, view)));
                            continue;
                        }
                        // A depth slot (compared, or read as depth): the texture's depth buffer when
                        // its shape is the slot's, else a far-plane default, as graphics programs
                        // read one (the float copy of a depth target is not a depth texture).
                        if sample == "depth" {
                            let cube_slot = *dim == TextureDim::Cube;
                            let depth = self
                                .resources
                                .textures
                                .get(&handle)
                                .filter(|t| texture_dimension(t) == *dim)
                                .and_then(|t| {
                                    Some((
                                        t.texture.clone(),
                                        t.depth_texture.clone(),
                                        t.depth_sample.clone()?,
                                    ))
                                });
                            let (source, view) = match depth {
                                Some((texture, depth_tex, view)) => {
                                    if let Some(dt) = depth_tex {
                                        self.shaders.depth_textures_sampled.insert(dt);
                                    }
                                    (Some(texture), view)
                                }
                                // The far-plane default is 2D or a cube: an array slot without a
                                // depth texture of its shape is skipped.
                                None if !matches!(*dim, TextureDim::D2 | TextureDim::Cube) => {
                                    self.warn_once(
                                        crate::executor::WarnKey::NamedTwo(
                                            crate::executor::WarnKind::KernelDepthArray,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: depth texture `{}` ({dim:?}) has no depth texture of its shape: the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                None => {
                                    if handle != 0 {
                                        self.warn_once(
                                            crate::executor::WarnKey::NamedTwoHandle(
                                                crate::executor::WarnKind::KernelDepth,
                                                d.kernel,
                                                gpu.resource_names[resource_index],
                                                handle,
                                            ),
                                            || format!("kernel `{}`: depth texture `{}` is given render texture {handle}, which has no depth buffer of the slot's shape: it reads the far plane", d.kernel, r.name),
                                        );
                                    }
                                    (None, self.depth_default(cube_slot))
                                }
                            };
                            bound.push((r.binding, Bound::View(source, view)));
                            continue;
                        }
                        if element == crate::protocol::handle::Element::Depth {
                            if sample != "sint" && sample != "uint" && *dim == TextureDim::D2 {
                                let created = self.fill_depth_copy(handle);
                                if let Some(view) = self.depth_element_view(handle) {
                                    let dirty = self
                                        .resources
                                        .textures
                                        .get(&handle)
                                        .is_some_and(|t| t.depth_copy_dirty);
                                    if created || dirty {
                                        self.batch.depth_reads.remove(&handle);
                                        if !self.batch.dispatch_fills.contains(&handle) {
                                            self.batch.dispatch_fills.push(handle);
                                        }
                                    }
                                    bound.push((
                                        r.binding,
                                        Bound::View(Some(view.texture().clone()), view),
                                    ));
                                    continue;
                                }
                            }
                            let view = match sample.as_str() {
                                "sint" | "uint" if *dim == TextureDim::D2 => {
                                    self.integer_default(sample == "sint")
                                }
                                "sint" | "uint" => {
                                    self.warn_once(
                                        crate::executor::WarnKey::NamedTwo(
                                            crate::executor::WarnKind::KernelIntDim,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: missing or incompatible integer texture `{}` ({dim:?}): the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                _ => self.dim_default(*dim, "white"),
                            };
                            bound.push((r.binding, Bound::View(None, view)));
                            continue;
                        }
                        // Integer textures are read by 2D integer slots of their signedness; any
                        // other pairing with an integer slot or texture reads the slot's default.
                        let wanted = match sample.as_str() {
                            "sint" => Some(wgpu::TextureSampleType::Sint),
                            "uint" => Some(wgpu::TextureSampleType::Uint),
                            _ => None,
                        };
                        let has = self
                            .resources
                            .textures
                            .get(&handle)
                            .and_then(|t| t.texture.format().sample_type(None, None))
                            .filter(|t| {
                                matches!(
                                    t,
                                    wgpu::TextureSampleType::Sint | wgpu::TextureSampleType::Uint
                                )
                            });
                        // A depth-only target read as floats reads its filled copy: create it if
                        // missing and queue a lazy depth copy only when depth has been modified
                        // since the last copy.
                        if wanted.is_none() && *dim == TextureDim::D2 {
                            let created = self.fill_depth_copy(handle);
                            let dirty = self.resources.textures.get(&handle).is_some_and(|t| {
                                t.format == 5 && t.depth_copy.is_some() && t.depth_copy_dirty
                            });
                            if created || dirty {
                                self.batch.depth_reads.remove(&handle);
                                if !self.batch.dispatch_fills.contains(&handle) {
                                    self.batch.dispatch_fills.push(handle);
                                }
                            }
                        }
                        let actual = self
                            .resources
                            .textures
                            .get(&handle)
                            .filter(|t| texture_dimension(t) == *dim);
                        let (source, view) = if let Some(texture) = actual.filter(|_| wanted == has)
                        {
                            let view = self.sampled_texture_view(texture, space);
                            let view_format = view.texture().format();
                            if gpu.filterable_textures[resource_index]
                                && view_format.sample_type(None, Some(self.gpu.device.features()))
                                    == Some(wgpu::TextureSampleType::Float { filterable: false })
                            {
                                self.warn_once(
                                    crate::executor::WarnKey::NamedTwoHandle(
                                        crate::executor::WarnKind::KernelUnfilterableTexture,
                                        d.kernel,
                                        gpu.resource_names[resource_index],
                                        handle,
                                    ),
                                    || format!(
                                        "kernel `{}`: texture `{}` expects a filterable float texture, but render texture {handle} has unfilterable format {view_format:?} on this device: the dispatch is skipped",
                                        d.kernel,
                                        r.name,
                                    ),
                                );
                                return None;
                            }
                            (Some(texture.texture.clone()), view)
                        } else {
                            if handle != 0 && (wanted.is_some() || has.is_some()) {
                                self.warn_once(
                                    crate::executor::WarnKey::NamedTwoHandle(
                                        crate::executor::WarnKind::KernelInt,
                                        d.kernel,
                                        gpu.resource_names[resource_index],
                                        handle,
                                    ),
                                    || format!("kernel `{}`: texture `{}` ({sample}) cannot read render texture {handle} of another texel type: it reads its default", d.kernel, r.name),
                                );
                            }
                            let view = match wanted {
                                Some(w) if *dim == TextureDim::D2 => {
                                    self.integer_default(w == wgpu::TextureSampleType::Sint)
                                }
                                Some(_) => {
                                    self.warn_once(
                                        crate::executor::WarnKey::NamedTwo(
                                            crate::executor::WarnKind::KernelIntDim,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: missing or incompatible integer texture `{}` ({dim:?}): the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                None if *dim == TextureDim::D2 => self
                                    .texture_or_default(0, "white", space)
                                    .view_for(space)
                                    .clone(),
                                None => self.dim_default(*dim, "white"),
                            };
                            (None, view)
                        };
                        bound.push((r.binding, Bound::View(source, view)));
                    }
                    ResourceKind::StorageTexture { dim, format, .. } => {
                        let (handle, mip) = match value {
                            Some(PropertyValue::Image { handle, mip }) => (*handle, *mip),
                            Some(PropertyValue::Texture { handle, .. }) => (*handle, 0),
                            _ => (0, 0),
                        };
                        self.mark_pending_texture(handle);
                        let Some(t) = self.resources.textures.get(&handle) else {
                            self.warn_once(
                                crate::executor::WarnKey::NamedTwo(
                                    crate::executor::WarnKind::KernelTex,
                                    d.kernel,
                                    gpu.resource_names[resource_index],
                                ),
                                || {
                            format!(
                                "kernel `{}`: RW texture `{}` is not set: the dispatch is skipped",
                                d.kernel, r.name
                            )
                        });
                            return None;
                        };
                        if !t.random_write {
                            self.warn_once(crate::executor::WarnKey::One(crate::executor::WarnKind::KernelUav, handle), || {
                            format!(
                                "kernel `{}` writes texture `{}`, which is not a random-write target (RenderTexture.enableRandomWrite): skipped",
                                d.kernel, r.name
                            )
                        });
                            return None;
                        }
                        let actual_fmt = t.texture.format();
                        let expected_fmt = wgpu_storage_format(format);
                        if actual_fmt.remove_srgb_suffix() != expected_fmt {
                            self.warn_once(
                                crate::executor::WarnKey::NamedTwoHandle(
                                    crate::executor::WarnKind::KernelUavDim,
                                    d.kernel,
                                    gpu.resource_names[resource_index],
                                    handle,
                                ),
                                || {
                                    format!(
                                        "kernel `{}`: RW texture `{}` format {:?} does not match storage binding {:?}: the dispatch is skipped",
                                        d.kernel, r.name, actual_fmt, expected_fmt,
                                    )
                                },
                            );
                            return None;
                        }
                        let dimension = if t.volume {
                            TextureDim::D3
                        } else if t.layers > 1 {
                            TextureDim::D2Array
                        } else {
                            TextureDim::D2
                        };
                        if mip < 0 || dimension != *dim || mip as usize >= t.storage_views.len() {
                            self.warn_once(
                                crate::executor::WarnKey::Three(
                                    crate::executor::WarnKind::KernelUavDim,
                                    handle,
                                    mip as u64,
                                    *dim as u64,
                                ),
                                || format!("kernel `{}`: RW texture `{}` has an incompatible dimension or mip {mip}: the dispatch is skipped", d.kernel, r.name),
                            );
                            return None;
                        }
                        let src_texture = t.texture.clone();
                        let src_size = t.texture.size();
                        let src_usage = t.texture.usage();
                        let storage_view = t.storage_views[mip as usize].clone();
                        bound.push((
                            r.binding,
                            Bound::View(Some(src_texture.clone()), storage_view),
                        ));
                        if let Some(em) = gpu
                            .emulated_rw
                            .iter()
                            .find(|e| e.resource_index == resource_index)
                        {
                            if !src_usage.contains(wgpu::TextureUsages::COPY_SRC) {
                                self.warn_once(
                                    crate::executor::WarnKey::NamedTwoHandle(
                                        crate::executor::WarnKind::KernelUavDim,
                                        d.kernel,
                                        gpu.resource_names[resource_index],
                                        handle,
                                    ),
                                    || {
                                        format!(
                                            "kernel `{}`: RW texture `{}` lacks COPY_SRC needed to emulate read_write storage access on this device: the dispatch is skipped",
                                            d.kernel, r.name,
                                        )
                                    },
                                );
                                return None;
                            }
                            let mip_u32 = mip as u32;
                            let mip_w = (src_size.width >> mip_u32).max(1);
                            let mip_h = (src_size.height >> mip_u32).max(1);
                            let mip_d = if *dim == TextureDim::D3 {
                                (src_size.depth_or_array_layers >> mip_u32).max(1)
                            } else {
                                src_size.depth_or_array_layers
                            };
                            let (scratch_tex, scratch_view) =
                                self.shaders.compute_bindings.acquire_rw_scratch(
                                    &self.gpu.device,
                                    &src_texture,
                                    mip_u32,
                                    mip_w,
                                    mip_h,
                                    mip_d,
                                    em.format,
                                    *dim,
                                );
                            bound.push((
                                em.read_binding,
                                Bound::View(Some(scratch_tex.clone()), scratch_view),
                            ));
                            pre_copies.push(RwReadCopyOp {
                                source: src_texture,
                                source_mip: mip_u32,
                                destination: scratch_tex,
                                extent: wgpu::Extent3d {
                                    width: mip_w,
                                    height: mip_h,
                                    depth_or_array_layers: mip_d,
                                },
                            });
                        }
                    }
                    ResourceKind::Sampler {
                        comparison,
                        unfiltered,
                        ..
                    } => {
                        let texture = gpu.sampler_texture_names[resource_index].and_then(
                            |(tex_name, alt_name)| match Self::dispatch_value(
                                properties,
                                &self.shader_state.globals,
                                &self.shader_state.globals_index,
                                tex_name,
                            )
                            .or_else(|| {
                                Self::dispatch_value(
                                    properties,
                                    &self.shader_state.globals,
                                    &self.shader_state.globals_index,
                                    alt_name,
                                )
                            }) {
                                Some(
                                    PropertyValue::Texture { handle, .. }
                                    | PropertyValue::Image { handle, .. },
                                ) => self
                                    .resources
                                    .textures
                                    .get(&crate::protocol::handle::split(*handle).0),
                                _ => None,
                            },
                        );
                        let source = texture.map(|texture| texture.texture.clone());
                        let key = texture
                            .map(|texture| texture.sampler_key)
                            .unwrap_or_else(|| {
                                gpu.sampler_defaults[resource_index].expect("sampler fallback")
                            });
                        // A comparison sampler compares less-or-equal through the texture's state,
                        // as a graphics program's does (mirrored with a reversed depth buffer).
                        let key = if *comparison {
                            let state = texture
                                .filter(|t| t.depth_texture.is_some())
                                .and_then(|t| t.depth_compare);
                            let compare = crate::executor::resources::depth_comparison_mode(
                                state,
                                texture.is_none(),
                                self.gpu.conventions.compute_depth_sampler_state
                                    && self.gpu.stored_depth_reads,
                            );
                            if self.gpu.conventions.compute_depth_sampler_state
                                && !self.gpu.stored_depth_reads
                                && state == Some(false)
                                && texture.is_some()
                            {
                                self.warn_once(
                                    crate::executor::WarnKey::Tag(
                                        crate::executor::WarnKind::StoredDepthCompare,
                                    ),
                                    crate::executor::resources::stored_depth_warning,
                                );
                            }
                            crate::executor::SamplerKey { compare, ..key }
                        } else {
                            key
                        };
                        // One sampling an integer texture or bound as a non-filtering sampler
                        // (e.g. gather-only / point-only with an unfilterable float texture)
                        // reads texels unfiltered.
                        let key = if *unfiltered || gpu.non_filtering_samplers[resource_index] {
                            crate::executor::SamplerKey {
                                filter: 0,
                                aniso: 1,
                                ..key
                            }
                        } else {
                            key
                        };
                        bound.push((r.binding, Bound::Sampler(source, key)));
                    }
                }
            }
            bound.sort_by_key(|(binding, _)| *binding);
            let indirect = match d.indirect {
                None => None,
                Some((args, offset)) => {
                    if !self.gpu.indirect_execution {
                        self.warn_once(
                            crate::executor::WarnKey::One(crate::executor::WarnKind::IndirectUnsupported, 1),
                            || {
                                "indirect compute dispatch skipped: adapter lacks INDIRECT_EXECUTION support"
                                    .to_string()
                            },
                        );
                        return None;
                    }
                    let fits = self
                        .resources
                        .buffers
                        .get(&args)
                        .map(|b| (b.buffer.clone(), offset as u64 + 12 <= b.size));
                    match fits {
                        Some((buffer, true)) if offset % 4 == 0 => {
                            self.batch.pending_buffer_handles.insert(args);
                            Some((buffer, offset as u64))
                        }
                        _ => {
                            self.warn_once(crate::executor::WarnKey::One(crate::executor::WarnKind::KernelArgs, args), || {
                            format!(
                                "kernel `{}`: the indirect arguments at byte {offset} of buffer {args} do not exist, fit or align to 4 bytes: the dispatch is skipped",
                                d.kernel
                            )
                        });
                            return None;
                        }
                    }
                }
            };
            let bind_group = self.shaders.compute_bindings.group(
                &self.gpu.device,
                &mut self.batch.pre_stage_uploads,
                &mut self.batch.pre_stage_copies,
                &gpu,
                &bound,
                properties,
                &self.shader_state.globals,
                &self.shader_state.globals_index,
                self.gpu.conventions.reversed_z,
                self.gpu.vulkan_strict_shadow_compare,
            );
            Some(Op::Dispatch(DispatchOp {
                pipeline: gpu.pipeline.clone(),
                bind_group,
                groups: d.groups,
                indirect,
                pre_copies,
            }))
        })();
        self.shaders.compute_bindings.scratch = bound;
        if result.is_some() {
            for (handle, size) in written_shadow_buffers {
                self.mark_buffer_shadow_dirty(handle, 0, size);
            }
        }
        result
    }
}

/// Encodes a contiguous run of planned dispatches, batching consecutive dispatches without
/// pre-dispatch copies into a single compute pass while inserting blit copies immediately before
/// any dispatch that emulates an unsupported `read_write` storage texture.
pub(in crate::executor) fn encode_batch<'a>(
    encoder: &mut wgpu::CommandEncoder,
    dispatches: impl IntoIterator<Item = &'a DispatchOp>,
    mut timestamp_writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
) {
    let mut iter = dispatches.into_iter().peekable();
    while iter.peek().is_some() {
        if let Some(first) = iter.peek()
            && !first.pre_copies.is_empty()
        {
            for copy in &first.pre_copies {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &copy.source,
                        mip_level: copy.source_mip,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &copy.destination,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    copy.extent,
                );
            }
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("unbound dispatch"),
            timestamp_writes: timestamp_writes.take(),
        });
        let mut current_pipeline: Option<&wgpu::ComputePipeline> = None;
        let mut current_group: Option<&wgpu::BindGroup> = None;
        let mut first_in_pass = true;
        while let Some(&d) = iter.peek() {
            if !first_in_pass && !d.pre_copies.is_empty() {
                break;
            }
            first_in_pass = false;
            let _ = iter.next();
            if current_pipeline != Some(&d.pipeline) {
                pass.set_pipeline(&d.pipeline);
                current_pipeline = Some(&d.pipeline);
            }
            if current_group != Some(&d.bind_group) {
                pass.set_bind_group(0, &d.bind_group, &[]);
                current_group = Some(&d.bind_group);
            }
            match &d.indirect {
                Some((buffer, offset)) => pass.dispatch_workgroups_indirect(buffer, *offset),
                None => {
                    let [x, y, z] = d.groups;
                    pass.dispatch_workgroups(x, y, z);
                }
            }
        }
    }
}

/// Encodes a planned buffer copy.
pub(in crate::executor) fn encode_copy(encoder: &mut wgpu::CommandEncoder, c: &BufferCopyOp) {
    encoder.copy_buffer_to_buffer(
        &c.source,
        c.source_offset,
        &c.destination,
        c.destination_offset,
        c.size,
    );
}
