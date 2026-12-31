use alloc::string::String;
use core::{mem, ops::Range};

use arrayvec::ArrayVec;

use super::{conv, Command as C};

const MAX_TRACKED_UBOS: usize = 32;
const MAX_TRACKED_SSBOS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BoundBufferRange {
    raw: glow::Buffer,
    offset: i32,
    size: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BoundTexture {
    raw: glow::Texture,
    target: super::BindTarget,
    aspects: crate::FormatAspects,
    mip_start: u32,
    mip_end: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct TextureSlotDesc {
    tex_target: super::BindTarget,
    sampler_index: Option<u8>,
}

pub(super) struct State {
    topology: u32,
    primitive: super::PrimitiveState,
    program: Option<glow::Program>,
    index_buffer: Option<glow::Buffer>,
    depth: Option<super::DepthState>,
    depth_stencil_aspects: Option<crate::FormatAspects>,
    bound_ubos: [Option<BoundBufferRange>; MAX_TRACKED_UBOS],
    bound_ssbos: [Option<BoundBufferRange>; MAX_TRACKED_SSBOS],
    bound_textures: [Option<BoundTexture>; super::MAX_TEXTURE_SLOTS],
    bound_texture_mask: u32,
    bound_samplers: [Option<Option<glow::Sampler>>; super::MAX_TEXTURE_SLOTS],
    index_format: wgt::IndexFormat,
    index_offset: wgt::BufferAddress,
    vertex_buffers: [(
        Option<super::VertexBufferDesc>,
        Option<super::BufferBinding>,
    ); crate::MAX_VERTEX_BUFFERS],
    vertex_attributes: ArrayVec<super::AttributeDesc, { super::MAX_VERTEX_ATTRIBUTES }>,
    color_targets: ArrayVec<super::ColorTargetDesc, { crate::MAX_COLOR_ATTACHMENTS }>,
    stencil: super::StencilState,
    depth_bias: wgt::DepthBiasState,
    alpha_to_coverage_enabled: bool,
    samplers: [Option<glow::Sampler>; super::MAX_SAMPLERS],
    texture_slots: [TextureSlotDesc; super::MAX_TEXTURE_SLOTS],
    render_size: wgt::Extent3d,
    resolve_attachments: ArrayVec<(u32, super::TextureView), { crate::MAX_COLOR_ATTACHMENTS }>,
    invalidate_attachments: ArrayVec<u32, { crate::MAX_COLOR_ATTACHMENTS + 2 }>,
    has_pass_label: bool,
    instance_vbuf_mask: usize,
    dirty_vbuf_mask: usize,
    active_first_instance: u32,
    first_instance_location: Option<glow::UniformLocation>,
    immediates_descs: ArrayVec<super::ImmediateDesc, { super::MAX_IMMEDIATES_COMMANDS }>,
    // The current state of the immediate data block.
    current_immediates_data: [u32; super::MAX_IMMEDIATES],
    end_of_pass_timestamp: Option<glow::Query>,
    clip_distance_count: u32,
    patch_vertices: u32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            topology: Default::default(),
            primitive: Default::default(),
            program: None,
            index_buffer: None,
            depth: None,
            depth_stencil_aspects: None,
            bound_ubos: [None; MAX_TRACKED_UBOS],
            bound_ssbos: [None; MAX_TRACKED_SSBOS],
            bound_textures: [None; super::MAX_TEXTURE_SLOTS],
            bound_texture_mask: 0,
            bound_samplers: [None; super::MAX_TEXTURE_SLOTS],
            index_format: Default::default(),
            index_offset: Default::default(),
            vertex_buffers: Default::default(),
            vertex_attributes: Default::default(),
            color_targets: Default::default(),
            stencil: Default::default(),
            depth_bias: Default::default(),
            alpha_to_coverage_enabled: Default::default(),
            samplers: Default::default(),
            texture_slots: Default::default(),
            render_size: Default::default(),
            resolve_attachments: Default::default(),
            invalidate_attachments: Default::default(),
            has_pass_label: Default::default(),
            instance_vbuf_mask: Default::default(),
            dirty_vbuf_mask: Default::default(),
            active_first_instance: Default::default(),
            first_instance_location: Default::default(),
            immediates_descs: Default::default(),
            current_immediates_data: [0; super::MAX_IMMEDIATES],
            end_of_pass_timestamp: Default::default(),
            clip_distance_count: Default::default(),
            patch_vertices: 0,
        }
    }
}

impl super::CommandBuffer {
    fn clear(&mut self) {
        self.label = None;
        self.commands.clear();
        self.data_bytes.clear();
        self.queries.clear();
    }

    fn add_marker(&mut self, marker: &str) -> Range<u32> {
        let start = self.data_bytes.len() as u32;
        self.data_bytes.extend(marker.as_bytes());
        start..self.data_bytes.len() as u32
    }

    fn add_immediates_data(&mut self, data: &[u32]) -> Range<u32> {
        let data_raw = bytemuck::cast_slice(data);
        let start = self.data_bytes.len();
        assert!(start < u32::MAX as usize);
        self.data_bytes.extend_from_slice(data_raw);
        let end = self.data_bytes.len();
        assert!(end < u32::MAX as usize);
        (start as u32)..(end as u32)
    }
}

impl Drop for super::CommandEncoder {
    fn drop(&mut self) {
        use crate::CommandEncoder;
        unsafe { self.discard_encoding() }
        self.counters.command_encoders.sub(1);
    }
}

impl super::CommandEncoder {
    fn rebind_stencil_func(&mut self) {
        fn make(s: &super::StencilSide, face: u32) -> C {
            C::SetStencilFunc {
                face,
                function: s.function,
                reference: s.reference,
                read_mask: s.mask_read,
            }
        }

        let s = &self.state.stencil;
        if s.front.function == s.back.function
            && s.front.mask_read == s.back.mask_read
            && s.front.reference == s.back.reference
        {
            self.cmd_buffer
                .commands
                .push(make(&s.front, glow::FRONT_AND_BACK));
        } else {
            self.cmd_buffer.commands.push(make(&s.front, glow::FRONT));
            self.cmd_buffer.commands.push(make(&s.back, glow::BACK));
        }
    }

    fn rebind_vertex_data(&mut self, first_instance: u32) {
        if self
            .private_caps
            .contains(super::PrivateCapabilities::VERTEX_BUFFER_LAYOUT)
        {
            for (index, pair) in self.state.vertex_buffers.iter().enumerate() {
                if self.state.dirty_vbuf_mask & (1 << index) == 0 {
                    continue;
                }
                let (buffer_desc, vb) = match *pair {
                    (Some(ref vb_desc), Some(ref vb)) => (vb_desc.clone(), vb),
                    // Not all dirty bindings are necessarily filled. Some may be unused.
                    (_, _) => continue,
                };
                let instance_offset = match buffer_desc.step {
                    wgt::VertexStepMode::Vertex => 0,
                    wgt::VertexStepMode::Instance => first_instance * buffer_desc.stride,
                };

                self.cmd_buffer.commands.push(C::SetVertexBuffer {
                    index: index as u32,
                    buffer: super::BufferBinding {
                        raw: vb.raw,
                        offset: vb.offset + instance_offset as wgt::BufferAddress,
                    },
                    buffer_desc,
                });
                self.state.dirty_vbuf_mask ^= 1 << index;
            }
        } else {
            let mut vbuf_mask = 0;
            for attribute in self.state.vertex_attributes.iter() {
                if self.state.dirty_vbuf_mask & (1 << attribute.buffer_index) == 0 {
                    continue;
                }
                let (buffer_desc, vb) =
                    match self.state.vertex_buffers[attribute.buffer_index as usize] {
                        (Some(ref vb_desc), Some(ref vb)) => (vb_desc.clone(), vb),
                        // Not all dirty bindings are necessarily filled. Some may be unused.
                        (_, _) => continue,
                    };

                let mut attribute_desc = attribute.clone();
                attribute_desc.offset += vb.offset as u32;
                if buffer_desc.step == wgt::VertexStepMode::Instance {
                    attribute_desc.offset += buffer_desc.stride * first_instance;
                }

                self.cmd_buffer.commands.push(C::SetVertexAttribute {
                    buffer: Some(vb.raw),
                    buffer_desc,
                    attribute_desc,
                });
                vbuf_mask |= 1 << attribute.buffer_index;
            }
            self.state.dirty_vbuf_mask ^= vbuf_mask;
        }
    }

    fn invalidate_bound_textures(&mut self) {
        if self.state.bound_texture_mask != 0 {
            self.state.bound_textures = [None; super::MAX_TEXTURE_SLOTS];
            self.state.bound_texture_mask = 0;
        }
    }

    fn rebind_sampler_states(&mut self, dirty_textures: u32, dirty_samplers: u32) {
        for (texture_index, slot) in self.state.texture_slots.iter().enumerate() {
            if dirty_textures & (1 << texture_index) != 0
                || slot
                    .sampler_index
                    .is_some_and(|si| dirty_samplers & (1 << si) != 0)
            {
                let sampler = slot
                    .sampler_index
                    .and_then(|si| self.state.samplers[si as usize]);
                if self.state.bound_samplers[texture_index] != Some(sampler) {
                    self.state.bound_samplers[texture_index] = Some(sampler);
                    self.cmd_buffer
                        .commands
                        .push(C::BindSampler(texture_index as u32, sampler));
                }
            }
        }
    }

    fn prepare_draw(&mut self, first_instance: u32) {
        // If we support fully featured instancing, we want to bind everything as normal
        // and let the draw call sort it out.
        let emulated_first_instance_value = if self
            .private_caps
            .contains(super::PrivateCapabilities::FULLY_FEATURED_INSTANCING)
        {
            0
        } else {
            first_instance
        };

        if emulated_first_instance_value != self.state.active_first_instance {
            // rebind all per-instance buffers on first-instance change
            self.state.dirty_vbuf_mask |= self.state.instance_vbuf_mask;
            self.state.active_first_instance = emulated_first_instance_value;
        }
        if self.state.dirty_vbuf_mask != 0 {
            self.rebind_vertex_data(emulated_first_instance_value);
        }
    }

    fn set_pipeline_inner(&mut self, inner: &super::PipelineInner) {
        if self.state.program != Some(inner.program) {
            self.state.program = Some(inner.program);
            self.cmd_buffer.commands.push(C::SetProgram(inner.program));
        }

        self.state
            .first_instance_location
            .clone_from(&inner.first_instance_location);
        self.state
            .immediates_descs
            .clone_from(&inner.immediates_descs);

        // rebind textures, if needed
        let mut dirty_textures = 0u32;
        for (texture_index, (slot, &sampler_index)) in self
            .state
            .texture_slots
            .iter_mut()
            .zip(inner.sampler_map.iter())
            .enumerate()
        {
            if slot.sampler_index != sampler_index {
                slot.sampler_index = sampler_index;
                dirty_textures |= 1 << texture_index;
            }
        }
        if dirty_textures != 0 {
            self.rebind_sampler_states(dirty_textures, 0);
        }
    }
}

impl crate::CommandEncoder for super::CommandEncoder {
    type A = super::Api;

    unsafe fn begin_encoding(&mut self, label: crate::Label) -> Result<(), crate::DeviceError> {
        self.state = State::default();
        self.cmd_buffer.label = label.map(String::from);
        Ok(())
    }
    unsafe fn discard_encoding(&mut self) {
        self.cmd_buffer.clear();
    }
    unsafe fn end_encoding(&mut self) -> Result<super::CommandBuffer, crate::DeviceError> {
        Ok(mem::take(&mut self.cmd_buffer))
    }
    unsafe fn reset_all<I>(&mut self, _command_buffers: I) {
        //TODO: could re-use the allocations in all these command buffers
    }

    unsafe fn transition_buffers<'a, T>(&mut self, barriers: T)
    where
        T: Iterator<Item = crate::BufferBarrier<'a, super::Buffer>>,
    {
        if !self
            .private_caps
            .contains(super::PrivateCapabilities::MEMORY_BARRIERS)
        {
            return;
        }
        for bar in barriers {
            // GLES only synchronizes storage -> anything explicitly
            if !bar.usage.from.contains(wgt::BufferUses::STORAGE_READ_WRITE) {
                continue;
            }
            if bar.usage.to.contains(wgt::BufferUses::VERTEX) {
                for vat in self.state.vertex_attributes.drain(..) {
                    self.cmd_buffer
                        .commands
                        .push(C::UnsetVertexAttribute(vat.location));
                }
                for (i, (_, vb)) in self.state.vertex_buffers.iter().enumerate() {
                    if vb.is_some() {
                        self.state.dirty_vbuf_mask |= 1 << i;
                    }
                }
            }
            if bar.usage.to.contains(wgt::BufferUses::INDEX) {
                self.state.index_buffer = None;
            }
            self.cmd_buffer
                .commands
                .push(C::BufferBarrier(bar.buffer.raw.unwrap(), bar.usage.to));
        }
    }

    unsafe fn transition_textures<'a, T>(&mut self, barriers: T)
    where
        T: Iterator<Item = crate::TextureBarrier<'a, super::Texture>>,
    {
        if !self
            .private_caps
            .contains(super::PrivateCapabilities::MEMORY_BARRIERS)
        {
            return;
        }

        let mut combined_usage = wgt::TextureUses::empty();
        for bar in barriers {
            // GLES only synchronizes storage -> anything explicitly
            // if shader writes to a texture then barriers should be placed
            if !bar.usage.from.intersects(
                wgt::TextureUses::STORAGE_READ_WRITE | wgt::TextureUses::STORAGE_WRITE_ONLY,
            ) {
                continue;
            }
            // unlike buffers, there is no need for a concrete texture
            // object to be bound anywhere for a barrier
            combined_usage |= bar.usage.to;
        }

        if !combined_usage.is_empty() {
            self.cmd_buffer
                .commands
                .push(C::TextureBarrier(combined_usage));
        }
    }

    unsafe fn clear_buffer(&mut self, buffer: &super::Buffer, range: crate::MemoryRange) {
        if buffer.target == glow::ELEMENT_ARRAY_BUFFER {
            self.state.index_buffer = None;
        }
        self.cmd_buffer.commands.push(C::ClearBuffer {
            dst: buffer.clone(),
            dst_target: buffer.target,
            range,
        });
    }

    unsafe fn copy_buffer_to_buffer<T>(
        &mut self,
        src: &super::Buffer,
        dst: &super::Buffer,
        regions: T,
    ) where
        T: Iterator<Item = crate::BufferCopy>,
    {
        let (src_target, dst_target) = if src.target == dst.target {
            (glow::COPY_READ_BUFFER, glow::COPY_WRITE_BUFFER)
        } else {
            (src.target, dst.target)
        };
        for copy in regions {
            self.cmd_buffer.commands.push(C::CopyBufferToBuffer {
                src: src.clone(),
                src_target,
                dst: dst.clone(),
                dst_target,
                copy,
            })
        }
    }

    #[cfg(webgl)]
    unsafe fn copy_external_image_to_texture<T>(
        &mut self,
        src: &wgt::CopyExternalImageSourceInfo,
        dst: &super::Texture,
        dst_premultiplication: bool,
        regions: T,
    ) where
        T: Iterator<Item = crate::TextureCopy>,
    {
        let (dst_raw, dst_target) = dst.inner.as_native();
        self.invalidate_bound_textures();
        for copy in regions {
            self.cmd_buffer
                .commands
                .push(C::CopyExternalImageToTexture {
                    src: src.clone(),
                    dst: dst_raw,
                    dst_target,
                    dst_format: dst.format,
                    dst_premultiplication,
                    copy,
                })
        }
    }

    unsafe fn copy_texture_to_texture<T>(
        &mut self,
        src: &super::Texture,
        _src_usage: wgt::TextureUses,
        dst: &super::Texture,
        regions: T,
    ) where
        T: Iterator<Item = crate::TextureCopy>,
    {
        let (src_raw, src_target) = src.inner.as_native();
        let (dst_raw, dst_target) = dst.inner.as_native();
        self.invalidate_bound_textures();
        for mut copy in regions {
            copy.clamp_size_to_virtual(&src.copy_size, &dst.copy_size);
            self.cmd_buffer.commands.push(C::CopyTextureToTexture {
                src: src_raw,
                src_target,
                dst: dst_raw,
                dst_target,
                copy,
            })
        }
    }

    unsafe fn copy_buffer_to_texture<T>(
        &mut self,
        src: &super::Buffer,
        dst: &super::Texture,
        regions: T,
    ) where
        T: Iterator<Item = crate::BufferTextureCopy>,
    {
        let (dst_raw, dst_target) = dst.inner.as_native();
        self.invalidate_bound_textures();

        for mut copy in regions {
            copy.clamp_size_to_virtual(&dst.copy_size);
            self.cmd_buffer.commands.push(C::CopyBufferToTexture {
                src: src.clone(),
                src_target: src.target,
                dst: dst_raw,
                dst_target,
                dst_format: dst.format,
                copy,
            })
        }
    }

    unsafe fn copy_texture_to_buffer<T>(
        &mut self,
        src: &super::Texture,
        _src_usage: wgt::TextureUses,
        dst: &super::Buffer,
        regions: T,
    ) where
        T: Iterator<Item = crate::BufferTextureCopy>,
    {
        let (src_raw, src_target) = src.inner.as_native();
        for mut copy in regions {
            copy.clamp_size_to_virtual(&src.copy_size);
            self.cmd_buffer.commands.push(C::CopyTextureToBuffer {
                src: src_raw,
                src_target,
                src_format: src.format,
                dst: dst.clone(),
                dst_target: dst.target,
                copy,
            })
        }
    }

    unsafe fn begin_query(&mut self, set: &super::QuerySet, index: u32) {
        let query = set.queries[index as usize];
        self.cmd_buffer
            .commands
            .push(C::BeginQuery(query, set.target));
    }
    unsafe fn end_query(&mut self, set: &super::QuerySet, _index: u32) {
        self.cmd_buffer.commands.push(C::EndQuery(set.target));
    }
    unsafe fn write_timestamp(&mut self, set: &super::QuerySet, index: u32) {
        let query = set.queries[index as usize];
        self.cmd_buffer.commands.push(C::TimestampQuery(query));
    }
    unsafe fn reset_queries(&mut self, _set: &super::QuerySet, _range: Range<u32>) {
        //TODO: what do we do here?
    }
    unsafe fn copy_query_results(
        &mut self,
        set: &super::QuerySet,
        range: Range<u32>,
        buffer: &super::Buffer,
        offset: wgt::BufferAddress,
        _stride: wgt::BufferSize,
    ) {
        if buffer.target == glow::ELEMENT_ARRAY_BUFFER {
            self.state.index_buffer = None;
        }
        let start = self.cmd_buffer.queries.len();
        self.cmd_buffer
            .queries
            .extend_from_slice(&set.queries[range.start as usize..range.end as usize]);
        let query_range = start as u32..self.cmd_buffer.queries.len() as u32;
        self.cmd_buffer.commands.push(C::CopyQueryResults {
            query_range,
            dst: buffer.clone(),
            dst_target: buffer.target,
            dst_offset: offset,
        });
    }

    // render

    unsafe fn begin_render_pass(
        &mut self,
        desc: &crate::RenderPassDescriptor<super::QuerySet, super::TextureView>,
    ) -> Result<(), crate::DeviceError> {
        debug_assert!(self.state.end_of_pass_timestamp.is_none());
        if let Some(ref t) = desc.timestamp_writes {
            if let Some(index) = t.beginning_of_pass_write_index {
                unsafe { self.write_timestamp(t.query_set, index) }
            }
            self.state.end_of_pass_timestamp = t
                .end_of_pass_write_index
                .map(|index| t.query_set.queries[index as usize]);
        }

        self.state.render_size = desc.extent;
        self.state.resolve_attachments.clear();
        self.state.invalidate_attachments.clear();
        self.state.primitive.conservative = false;
        // `ResetFramebuffer` enables `depth_mask(true)` and disables `DEPTH_TEST` / `STENCIL_TEST`.
        self.state.depth = None;
        self.state.depth_stencil_aspects = Some(crate::FormatAspects::empty());
        if let Some(label) = desc.label {
            let range = self.cmd_buffer.add_marker(label);
            self.cmd_buffer.commands.push(C::PushDebugGroup(range));
            self.state.has_pass_label = true;
        }

        let rendering_to_external_framebuffer = desc
            .color_attachments
            .iter()
            .filter_map(|at| at.as_ref())
            .any(|at| match at.target.view.inner {
                #[cfg(webgl)]
                super::TextureInner::ExternalFramebuffer { .. } => true,
                #[cfg(native)]
                super::TextureInner::ExternalNativeFramebuffer { .. } => true,
                _ => false,
            });

        if rendering_to_external_framebuffer && desc.color_attachments.len() != 1 {
            panic!("Multiple render attachments with external framebuffers are not supported.");
        }

        // `COLOR_ATTACHMENT0` to `COLOR_ATTACHMENT31` gives 32 possible color attachments.
        assert!(desc.color_attachments.len() <= 32);

        match desc
            .color_attachments
            .first()
            .filter(|at| at.is_some())
            .and_then(|at| at.as_ref().map(|at| &at.target.view.inner))
        {
            // default framebuffer (provided externally)
            Some(&super::TextureInner::DefaultRenderbuffer) => {
                self.cmd_buffer
                    .commands
                    .push(C::ResetFramebuffer { is_default: true });
            }
            _ => {
                // set the framebuffer
                self.cmd_buffer
                    .commands
                    .push(C::ResetFramebuffer { is_default: false });

                for (i, cat) in desc.color_attachments.iter().enumerate() {
                    if let Some(cat) = cat.as_ref() {
                        let attachment = glow::COLOR_ATTACHMENT0 + i as u32;
                        // Try to use the multisampled render-to-texture extension to avoid resolving
                        if let Some(ref rat) = cat.resolve_target {
                            if matches!(rat.view.inner, super::TextureInner::Texture { .. })
                                && self.private_caps.contains(
                                    super::PrivateCapabilities::MULTISAMPLED_RENDER_TO_TEXTURE,
                                )
                                && !cat.ops.contains(crate::AttachmentOps::STORE)
                                // Extension specifies that only COLOR_ATTACHMENT0 is valid
                                && i == 0
                            {
                                self.cmd_buffer.commands.push(C::BindAttachment {
                                    attachment,
                                    view: rat.view.clone(),
                                    depth_slice: None,
                                    sample_count: desc.sample_count,
                                });
                                continue;
                            }
                        }
                        self.cmd_buffer.commands.push(C::BindAttachment {
                            attachment,
                            view: cat.target.view.clone(),
                            depth_slice: cat.depth_slice,
                            sample_count: 1,
                        });
                        if let Some(ref rat) = cat.resolve_target {
                            self.state
                                .resolve_attachments
                                .push((attachment, rat.view.clone()));
                        }
                        if cat.ops.contains(crate::AttachmentOps::STORE_DISCARD) {
                            self.state.invalidate_attachments.push(attachment);
                        }
                    }
                }
                if let Some(ref dsat) = desc.depth_stencil_attachment {
                    let aspects = dsat.target.view.aspects;
                    let attachment = match aspects {
                        crate::FormatAspects::DEPTH => glow::DEPTH_ATTACHMENT,
                        crate::FormatAspects::STENCIL => glow::STENCIL_ATTACHMENT,
                        _ => glow::DEPTH_STENCIL_ATTACHMENT,
                    };
                    self.cmd_buffer.commands.push(C::BindAttachment {
                        attachment,
                        view: dsat.target.view.clone(),
                        depth_slice: None,
                        sample_count: 1,
                    });
                    if aspects.contains(crate::FormatAspects::DEPTH)
                        && dsat.depth_ops.contains(crate::AttachmentOps::STORE_DISCARD)
                    {
                        self.state
                            .invalidate_attachments
                            .push(glow::DEPTH_ATTACHMENT);
                    }
                    if aspects.contains(crate::FormatAspects::STENCIL)
                        && dsat
                            .stencil_ops
                            .contains(crate::AttachmentOps::STORE_DISCARD)
                    {
                        self.state
                            .invalidate_attachments
                            .push(glow::STENCIL_ATTACHMENT);
                    }
                }
            }
        }

        let rect = crate::Rect {
            x: 0,
            y: 0,
            w: desc.extent.width as i32,
            h: desc.extent.height as i32,
        };
        self.cmd_buffer.commands.push(C::SetScissor(rect.clone()));
        self.cmd_buffer.commands.push(C::SetViewport {
            rect,
            depth: 0.0..1.0,
        });

        if !rendering_to_external_framebuffer {
            // set the draw buffers and states
            self.cmd_buffer
                .commands
                .push(C::SetDrawColorBuffers(desc.color_attachments.len() as u8));
        }

        // issue the clears
        for (i, cat) in desc
            .color_attachments
            .iter()
            .filter_map(|at| at.as_ref())
            .enumerate()
        {
            if cat.ops.contains(crate::AttachmentOps::LOAD_CLEAR) {
                let c = &cat.clear_value;
                self.cmd_buffer.commands.push(
                    match cat.target.view.format.sample_type(None, None).unwrap() {
                        wgt::TextureSampleType::Float { .. } => {
                            let is_srgb = cat.target.view.format.is_srgb();
                            if is_srgb {
                                // `Workarounds::MESA_I915_SRGB_SHADER_CLEAR` binds a clear program
                                // and disables depth/stencil test when clearing sRGB attachments.
                                self.state.program = None;
                                self.state.depth_stencil_aspects = None;
                            }
                            C::ClearColorF {
                                draw_buffer: i as u32,
                                color: [c.r as f32, c.g as f32, c.b as f32, c.a as f32],
                                is_srgb,
                            }
                        }
                        wgt::TextureSampleType::Uint => C::ClearColorU(
                            i as u32,
                            [c.r as u32, c.g as u32, c.b as u32, c.a as u32],
                        ),
                        wgt::TextureSampleType::Sint => C::ClearColorI(
                            i as u32,
                            [c.r as i32, c.g as i32, c.b as i32, c.a as i32],
                        ),
                        wgt::TextureSampleType::Depth => unreachable!(),
                    },
                );
            }
        }

        if let Some(ref dsat) = desc.depth_stencil_attachment {
            let clear_depth = dsat.depth_ops.contains(crate::AttachmentOps::LOAD_CLEAR);
            let clear_stencil = dsat.stencil_ops.contains(crate::AttachmentOps::LOAD_CLEAR);

            if clear_depth && clear_stencil {
                self.cmd_buffer.commands.push(C::ClearDepthAndStencil(
                    dsat.clear_value.0,
                    dsat.clear_value.1,
                ));
            } else if clear_depth {
                self.cmd_buffer
                    .commands
                    .push(C::ClearDepth(dsat.clear_value.0));
            } else if clear_stencil {
                self.cmd_buffer
                    .commands
                    .push(C::ClearStencil(dsat.clear_value.1));
            }
        }
        Ok(())
    }
    unsafe fn end_render_pass(&mut self) {
        for (attachment, dst) in self.state.resolve_attachments.drain(..) {
            self.cmd_buffer.commands.push(C::ResolveAttachment {
                attachment,
                dst,
                size: self.state.render_size,
            });
        }
        if !self.state.invalidate_attachments.is_empty() {
            self.cmd_buffer.commands.push(C::InvalidateAttachments(
                self.state.invalidate_attachments.clone(),
            ));
            self.state.invalidate_attachments.clear();
        }
        if self.state.has_pass_label {
            self.cmd_buffer.commands.push(C::PopDebugGroup);
            self.state.has_pass_label = false;
        }
        self.state.instance_vbuf_mask = 0;
        self.state.dirty_vbuf_mask = 0;
        self.state.active_first_instance = 0;
        for (_, vb) in self.state.vertex_buffers.iter_mut() {
            *vb = None;
        }
        self.state.color_targets.clear();
        for vat in &self.state.vertex_attributes {
            self.cmd_buffer
                .commands
                .push(C::UnsetVertexAttribute(vat.location));
        }
        self.state.vertex_attributes.clear();
        self.state.primitive = super::PrimitiveState::default();

        if let Some(query) = self.state.end_of_pass_timestamp.take() {
            self.cmd_buffer.commands.push(C::TimestampQuery(query));
        }
    }

    unsafe fn set_bind_group(
        &mut self,
        layout: &super::PipelineLayout,
        index: u32,
        group: &super::BindGroup,
        dynamic_offsets: &[wgt::DynamicOffset],
    ) {
        let mut do_index = 0;
        let mut dirty_textures = 0u32;
        let mut dirty_samplers = 0u32;
        let group_info = layout.group_infos[index as usize].as_ref().unwrap();

        for (binding_layout, raw_binding) in group_info.entries.iter().zip(group.contents.iter()) {
            let slot = group_info.binding_to_slot[binding_layout.binding as usize] as u32;
            match *raw_binding {
                super::RawBinding::Buffer {
                    raw,
                    offset: base_offset,
                    size,
                } => {
                    let mut offset = base_offset;
                    let target = match binding_layout.ty {
                        wgt::BindingType::Buffer {
                            ty,
                            has_dynamic_offset,
                            min_binding_size: _,
                        } => {
                            if has_dynamic_offset {
                                offset += dynamic_offsets[do_index] as i32;
                                do_index += 1;
                            }
                            match ty {
                                wgt::BufferBindingType::Uniform => glow::UNIFORM_BUFFER,
                                wgt::BufferBindingType::Storage { .. } => {
                                    glow::SHADER_STORAGE_BUFFER
                                }
                            }
                        }
                        _ => unreachable!(),
                    };
                    let bound = BoundBufferRange { raw, offset, size };
                    let redundant = match target {
                        glow::UNIFORM_BUFFER if (slot as usize) < MAX_TRACKED_UBOS => {
                            let entry = &mut self.state.bound_ubos[slot as usize];
                            if *entry == Some(bound) {
                                true
                            } else {
                                *entry = Some(bound);
                                false
                            }
                        }
                        glow::SHADER_STORAGE_BUFFER if (slot as usize) < MAX_TRACKED_SSBOS => {
                            let entry = &mut self.state.bound_ssbos[slot as usize];
                            if *entry == Some(bound) {
                                true
                            } else {
                                *entry = Some(bound);
                                false
                            }
                        }
                        _ => false,
                    };
                    if !redundant {
                        self.cmd_buffer.commands.push(C::BindBuffer {
                            target,
                            slot,
                            buffer: raw,
                            offset,
                            size,
                        });
                    }
                }
                super::RawBinding::Sampler(sampler) => {
                    dirty_samplers |= 1 << slot;
                    self.state.samplers[slot as usize] = Some(sampler);
                }
                super::RawBinding::Texture {
                    raw,
                    target,
                    aspects,
                    ref mip_levels,
                } => {
                    dirty_textures |= 1 << slot;
                    self.state.texture_slots[slot as usize].tex_target = target;
                    let next = BoundTexture {
                        raw,
                        target,
                        aspects,
                        mip_start: mip_levels.start,
                        mip_end: mip_levels.end,
                    };
                    if self.state.bound_textures[slot as usize] != Some(next) {
                        // `TEXTURE_BASE_LEVEL`, `TEXTURE_MAX_LEVEL`, and `DEPTH_STENCIL_TEXTURE_MODE`
                        // are per-texture-object state in GL/GLES: if another unit had the same
                        // texture bound with different parameters, invalidate its cached entry.
                        let mut mask = self.state.bound_texture_mask & !(1u32 << slot);
                        while mask != 0 {
                            let other = mask.trailing_zeros() as usize;
                            mask &= mask - 1;
                            if let Some(bt) = self.state.bound_textures[other] {
                                if bt.raw == raw
                                    && (bt.mip_start != next.mip_start
                                        || bt.mip_end != next.mip_end
                                        || bt.aspects != next.aspects)
                                {
                                    self.state.bound_textures[other] = None;
                                    self.state.bound_texture_mask &= !(1u32 << other);
                                }
                            }
                        }
                        self.state.bound_textures[slot as usize] = Some(next);
                        self.state.bound_texture_mask |= 1u32 << slot;
                        self.cmd_buffer.commands.push(C::BindTexture {
                            slot,
                            texture: raw,
                            target,
                            aspects,
                            mip_levels: mip_levels.clone(),
                        });
                    }
                }
                super::RawBinding::Image(ref binding) => {
                    self.cmd_buffer.commands.push(C::BindImage {
                        slot,
                        binding: binding.clone(),
                    });
                }
            }
        }

        self.rebind_sampler_states(dirty_textures, dirty_samplers);
    }

    unsafe fn set_immediates(
        &mut self,
        _layout: &super::PipelineLayout,
        offset_bytes: u32,
        data: &[u32],
    ) {
        // There is nothing preventing the user from trying to update a single value within
        // a vector or matrix in the set_immediates call, as to the user, all of this is
        // just memory. However OpenGL does not allow partial uniform updates.
        //
        // As such, we locally keep a copy of the current state of the immediate data memory
        // block. If the user tries to update a single value, we have the data to update the entirety
        // of the uniform.
        let start_words = offset_bytes / 4;
        let end_words = start_words + data.len() as u32;
        self.state.current_immediates_data[start_words as usize..end_words as usize]
            .copy_from_slice(data);

        // We iterate over the uniform list as there may be multiple uniforms that need
        // updating from the same immediate data memory (one for each shader stage).
        //
        // Additionally, any statically unused uniform descs will have been removed from this list
        // by OpenGL, so the uniform list is not contiguous.
        for uniform in self.state.immediates_descs.iter().cloned() {
            let uniform_size_words = uniform.size_bytes / 4;
            let uniform_start_words = uniform.offset / 4;
            let uniform_end_words = uniform_start_words + uniform_size_words;

            // Is true if any word within the uniform binding was updated
            let needs_updating =
                start_words < uniform_end_words || uniform_start_words <= end_words;

            if needs_updating {
                let uniform_data = &self.state.current_immediates_data
                    [uniform_start_words as usize..uniform_end_words as usize];

                let range = self.cmd_buffer.add_immediates_data(uniform_data);

                self.cmd_buffer.commands.push(C::SetImmediates {
                    uniform,
                    offset: range.start,
                });
            }
        }
    }

    unsafe fn insert_debug_marker(&mut self, label: &str) {
        let range = self.cmd_buffer.add_marker(label);
        self.cmd_buffer.commands.push(C::InsertDebugMarker(range));
    }
    unsafe fn begin_debug_marker(&mut self, group_label: &str) {
        let range = self.cmd_buffer.add_marker(group_label);
        self.cmd_buffer.commands.push(C::PushDebugGroup(range));
    }
    unsafe fn end_debug_marker(&mut self) {
        self.cmd_buffer.commands.push(C::PopDebugGroup);
    }

    unsafe fn set_render_pipeline(&mut self, pipeline: &super::RenderPipeline) {
        if pipeline.patch_control_points > 0 {
            // GL_PATCHES (0x000E) with glPatchParameteri(GL_PATCH_VERTICES, n).
            self.state.topology = 0x000E;
            if self.state.patch_vertices != pipeline.patch_control_points {
                self.state.patch_vertices = pipeline.patch_control_points;
                self.cmd_buffer
                    .commands
                    .push(C::SetPatchVertices(pipeline.patch_control_points));
            }
        } else {
            self.state.topology = conv::map_primitive_topology(pipeline.primitive.topology);
        }

        if self
            .private_caps
            .contains(super::PrivateCapabilities::VERTEX_BUFFER_LAYOUT)
        {
            if self.state.vertex_attributes.as_slice() != &pipeline.vertex_attributes[..] {
                for vat in pipeline.vertex_attributes.iter() {
                    if self.state.vertex_attributes.iter().any(|old| old == vat) {
                        continue;
                    }
                    let vb = pipeline.vertex_buffers[vat.buffer_index as usize]
                        .as_ref()
                        .unwrap();
                    // set the layout
                    self.cmd_buffer.commands.push(C::SetVertexAttribute {
                        buffer: None,
                        buffer_desc: vb.clone(),
                        attribute_desc: vat.clone(),
                    });
                }
                self.state.vertex_attributes.clear();
                for vat in pipeline.vertex_attributes.iter() {
                    self.state.vertex_attributes.push(vat.clone());
                }
            }
        } else if self.state.vertex_attributes.as_slice() != &pipeline.vertex_attributes[..] {
            for old in &self.state.vertex_attributes {
                if !pipeline
                    .vertex_attributes
                    .iter()
                    .any(|new_vat| new_vat.location == old.location)
                {
                    self.cmd_buffer
                        .commands
                        .push(C::UnsetVertexAttribute(old.location));
                }
            }
            for vat in pipeline.vertex_attributes.iter() {
                if !self.state.vertex_attributes.iter().any(|old| old == vat) {
                    self.state.dirty_vbuf_mask |= 1 << vat.buffer_index;
                }
            }
            self.state.vertex_attributes.clear();
            for vat in pipeline.vertex_attributes.iter() {
                self.state.vertex_attributes.push(vat.clone());
            }
        }

        self.state.instance_vbuf_mask = 0;
        // copy vertex state
        for (index, (&mut (ref mut state_desc, _), pipe_desc)) in self
            .state
            .vertex_buffers
            .iter_mut()
            .zip(pipeline.vertex_buffers.iter())
            .enumerate()
        {
            let Some(pipe_desc) = pipe_desc else {
                continue;
            };
            if pipe_desc.step == wgt::VertexStepMode::Instance {
                self.state.instance_vbuf_mask |= 1 << index;
            }
            if state_desc.as_ref() != Some(pipe_desc) {
                self.state.dirty_vbuf_mask |= 1 << index;
                *state_desc = Some(pipe_desc.clone());
            }
        }

        self.set_pipeline_inner(&pipeline.inner);

        // set primitive state
        let prim_state = conv::map_primitive_state(&pipeline.primitive);
        if prim_state != self.state.primitive {
            self.cmd_buffer
                .commands
                .push(C::SetPrimitive(prim_state.clone()));
            self.state.primitive = prim_state;
        }

        // set depth/stencil states
        let mut aspects = crate::FormatAspects::empty();
        if pipeline.depth_bias != self.state.depth_bias {
            self.state.depth_bias = pipeline.depth_bias;
            self.cmd_buffer
                .commands
                .push(C::SetDepthBias(pipeline.depth_bias));
        }
        if let Some(ref depth) = pipeline.depth {
            aspects |= crate::FormatAspects::DEPTH;
            if self.state.depth.as_ref() != Some(depth) {
                self.state.depth = Some(depth.clone());
                self.cmd_buffer.commands.push(C::SetDepth(depth.clone()));
            }
        }
        if let Some(ref stencil) = pipeline.stencil {
            aspects |= crate::FormatAspects::STENCIL;
            self.state.stencil = stencil.clone();
            self.rebind_stencil_func();
            if stencil.front.ops == stencil.back.ops
                && stencil.front.mask_write == stencil.back.mask_write
            {
                self.cmd_buffer.commands.push(C::SetStencilOps {
                    face: glow::FRONT_AND_BACK,
                    write_mask: stencil.front.mask_write,
                    ops: stencil.front.ops.clone(),
                });
            } else {
                self.cmd_buffer.commands.push(C::SetStencilOps {
                    face: glow::FRONT,
                    write_mask: stencil.front.mask_write,
                    ops: stencil.front.ops.clone(),
                });
                self.cmd_buffer.commands.push(C::SetStencilOps {
                    face: glow::BACK,
                    write_mask: stencil.back.mask_write,
                    ops: stencil.back.ops.clone(),
                });
            }
        }
        if self.state.depth_stencil_aspects != Some(aspects) {
            self.state.depth_stencil_aspects = Some(aspects);
            self.cmd_buffer
                .commands
                .push(C::ConfigureDepthStencil(aspects));
        }

        // set multisampling state
        if pipeline.alpha_to_coverage_enabled != self.state.alpha_to_coverage_enabled {
            self.state.alpha_to_coverage_enabled = pipeline.alpha_to_coverage_enabled;
            self.cmd_buffer
                .commands
                .push(C::SetAlphaToCoverage(pipeline.alpha_to_coverage_enabled));
        }

        // set blend states
        if self.state.color_targets[..] != pipeline.color_targets[..] {
            if pipeline
                .color_targets
                .iter()
                .skip(1)
                .any(|ct| *ct != pipeline.color_targets[0])
            {
                for (index, ct) in pipeline.color_targets.iter().enumerate() {
                    self.cmd_buffer.commands.push(C::SetColorTarget {
                        draw_buffer_index: Some(index as u32),
                        desc: ct.clone(),
                    });
                }
            } else {
                self.cmd_buffer.commands.push(C::SetColorTarget {
                    draw_buffer_index: None,
                    desc: pipeline.color_targets.first().cloned().unwrap_or_default(),
                });
            }
        }
        self.state.color_targets.clear();
        for ct in pipeline.color_targets.iter() {
            self.state.color_targets.push(ct.clone());
        }

        // set clip plane count
        if pipeline.inner.clip_distance_count != self.state.clip_distance_count {
            self.cmd_buffer.commands.push(C::SetClipDistances {
                old_count: self.state.clip_distance_count,
                new_count: pipeline.inner.clip_distance_count,
            });
            self.state.clip_distance_count = pipeline.inner.clip_distance_count;
        }
    }

    unsafe fn set_index_buffer<'a>(
        &mut self,
        binding: crate::BufferBinding<'a, super::Buffer>,
        format: wgt::IndexFormat,
    ) {
        self.state.index_offset = binding.offset;
        self.state.index_format = format;
        let raw = binding.buffer.raw.unwrap();
        if self.state.index_buffer != Some(raw) {
            self.state.index_buffer = Some(raw);
            self.cmd_buffer.commands.push(C::SetIndexBuffer(raw));
        }
    }
    unsafe fn set_vertex_buffer<'a>(
        &mut self,
        index: u32,
        binding: crate::BufferBinding<'a, super::Buffer>,
    ) {
        let next = super::BufferBinding {
            raw: binding.buffer.raw.unwrap(),
            offset: binding.offset,
        };
        let (_, ref mut vb) = self.state.vertex_buffers[index as usize];
        if vb.as_ref() != Some(&next) {
            self.state.dirty_vbuf_mask |= 1 << index;
            *vb = Some(next);
        }
    }
    unsafe fn set_viewport(&mut self, rect: &crate::Rect<f32>, depth: Range<f32>) {
        self.cmd_buffer.commands.push(C::SetViewport {
            rect: crate::Rect {
                x: rect.x as i32,
                y: rect.y as i32,
                w: rect.w as i32,
                h: rect.h as i32,
            },
            depth,
        });
    }
    unsafe fn set_scissor_rect(&mut self, rect: &crate::Rect<u32>) {
        self.cmd_buffer.commands.push(C::SetScissor(crate::Rect {
            x: rect.x as i32,
            y: rect.y as i32,
            w: rect.w as i32,
            h: rect.h as i32,
        }));
    }
    unsafe fn set_stencil_reference(&mut self, value: u32) {
        self.state.stencil.front.reference = value;
        self.state.stencil.back.reference = value;
        self.rebind_stencil_func();
    }
    unsafe fn set_blend_constants(&mut self, color: &[f32; 4]) {
        self.cmd_buffer.commands.push(C::SetBlendConstant(*color));
    }

    unsafe fn draw(
        &mut self,
        first_vertex: u32,
        vertex_count: u32,
        first_instance: u32,
        instance_count: u32,
    ) {
        self.prepare_draw(first_instance);
        #[allow(
            clippy::clone_on_copy,
            reason = "False positive when cloning glow::UniformLocation"
        )]
        self.cmd_buffer.commands.push(C::Draw {
            topology: self.state.topology,
            first_vertex,
            vertex_count,
            first_instance,
            instance_count,
            first_instance_location: self.state.first_instance_location.clone(),
        });
    }
    unsafe fn draw_indexed(
        &mut self,
        first_index: u32,
        index_count: u32,
        base_vertex: i32,
        first_instance: u32,
        instance_count: u32,
    ) {
        self.prepare_draw(first_instance);
        let (index_size, index_type) = match self.state.index_format {
            wgt::IndexFormat::Uint16 => (2, glow::UNSIGNED_SHORT),
            wgt::IndexFormat::Uint32 => (4, glow::UNSIGNED_INT),
        };
        let index_offset = self.state.index_offset + index_size * first_index as wgt::BufferAddress;
        #[allow(
            clippy::clone_on_copy,
            reason = "False positive when cloning glow::UniformLocation"
        )]
        self.cmd_buffer.commands.push(C::DrawIndexed {
            topology: self.state.topology,
            index_type,
            index_offset,
            index_count,
            base_vertex,
            first_instance,
            instance_count,
            first_instance_location: self.state.first_instance_location.clone(),
        });
    }
    unsafe fn draw_mesh_tasks(
        &mut self,
        _group_count_x: u32,
        _group_count_y: u32,
        _group_count_z: u32,
    ) {
        unreachable!()
    }
    unsafe fn draw_indirect(
        &mut self,
        buffer: &super::Buffer,
        offset: wgt::BufferAddress,
        draw_count: u32,
    ) {
        self.prepare_draw(0);
        for draw in 0..draw_count as wgt::BufferAddress {
            let indirect_offset =
                offset + draw * size_of::<wgt::DrawIndirectArgs>() as wgt::BufferAddress;
            #[allow(
                clippy::clone_on_copy,
                reason = "False positive when cloning glow::UniformLocation"
            )]
            self.cmd_buffer.commands.push(C::DrawIndirect {
                topology: self.state.topology,
                indirect_buf: buffer.raw.unwrap(),
                indirect_offset,
                first_instance_location: self.state.first_instance_location.clone(),
            });
        }
    }
    unsafe fn draw_indexed_indirect(
        &mut self,
        buffer: &super::Buffer,
        offset: wgt::BufferAddress,
        draw_count: u32,
    ) {
        self.prepare_draw(0);
        let index_type = match self.state.index_format {
            wgt::IndexFormat::Uint16 => glow::UNSIGNED_SHORT,
            wgt::IndexFormat::Uint32 => glow::UNSIGNED_INT,
        };
        for draw in 0..draw_count as wgt::BufferAddress {
            let indirect_offset =
                offset + draw * size_of::<wgt::DrawIndexedIndirectArgs>() as wgt::BufferAddress;
            #[allow(
                clippy::clone_on_copy,
                reason = "False positive when cloning glow::UniformLocation"
            )]
            self.cmd_buffer.commands.push(C::DrawIndexedIndirect {
                topology: self.state.topology,
                index_type,
                indirect_buf: buffer.raw.unwrap(),
                indirect_offset,
                first_instance_location: self.state.first_instance_location.clone(),
            });
        }
    }
    unsafe fn draw_mesh_tasks_indirect(
        &mut self,
        _buffer: &<Self::A as crate::Api>::Buffer,
        _offset: wgt::BufferAddress,
        _draw_count: u32,
    ) {
        unreachable!()
    }
    unsafe fn draw_indirect_count(
        &mut self,
        _buffer: &super::Buffer,
        _offset: wgt::BufferAddress,
        _count_buffer: &super::Buffer,
        _count_offset: wgt::BufferAddress,
        _max_count: u32,
    ) {
        unreachable!()
    }
    unsafe fn draw_indexed_indirect_count(
        &mut self,
        _buffer: &super::Buffer,
        _offset: wgt::BufferAddress,
        _count_buffer: &super::Buffer,
        _count_offset: wgt::BufferAddress,
        _max_count: u32,
    ) {
        unreachable!()
    }
    unsafe fn draw_mesh_tasks_indirect_count(
        &mut self,
        _buffer: &<Self::A as crate::Api>::Buffer,
        _offset: wgt::BufferAddress,
        _count_buffer: &<Self::A as crate::Api>::Buffer,
        _count_offset: wgt::BufferAddress,
        _max_count: u32,
    ) {
        unreachable!()
    }

    // compute

    unsafe fn begin_compute_pass(&mut self, desc: &crate::ComputePassDescriptor<super::QuerySet>) {
        debug_assert!(self.state.end_of_pass_timestamp.is_none());
        if let Some(ref t) = desc.timestamp_writes {
            if let Some(index) = t.beginning_of_pass_write_index {
                unsafe { self.write_timestamp(t.query_set, index) }
            }
            self.state.end_of_pass_timestamp = t
                .end_of_pass_write_index
                .map(|index| t.query_set.queries[index as usize]);
        }

        if let Some(label) = desc.label {
            let range = self.cmd_buffer.add_marker(label);
            self.cmd_buffer.commands.push(C::PushDebugGroup(range));
            self.state.has_pass_label = true;
        }
    }
    unsafe fn end_compute_pass(&mut self) {
        if self.state.has_pass_label {
            self.cmd_buffer.commands.push(C::PopDebugGroup);
            self.state.has_pass_label = false;
        }

        if let Some(query) = self.state.end_of_pass_timestamp.take() {
            self.cmd_buffer.commands.push(C::TimestampQuery(query));
        }
    }

    unsafe fn set_compute_pipeline(&mut self, pipeline: &super::ComputePipeline) {
        self.set_pipeline_inner(&pipeline.inner);
    }

    unsafe fn dispatch_workgroups(&mut self, count: [u32; 3]) {
        // Empty dispatches are invalid in OpenGL, but valid in WebGPU.
        if count.contains(&0) {
            return;
        }
        self.cmd_buffer.commands.push(C::Dispatch(count));
    }
    unsafe fn dispatch_workgroups_indirect(
        &mut self,
        buffer: &super::Buffer,
        offset: wgt::BufferAddress,
    ) {
        self.cmd_buffer.commands.push(C::DispatchIndirect {
            indirect_buf: buffer.raw.unwrap(),
            indirect_offset: offset,
        });
    }

    unsafe fn build_acceleration_structures<'a, T>(
        &mut self,
        _descriptor_count: u32,
        _descriptors: T,
    ) where
        super::Api: 'a,
        T: IntoIterator<
            Item = crate::BuildAccelerationStructureDescriptor<
                'a,
                super::Buffer,
                super::AccelerationStructure,
            >,
        >,
    {
        unimplemented!()
    }

    unsafe fn place_acceleration_structure_barrier(
        &mut self,
        _barriers: crate::AccelerationStructureBarrier,
    ) {
        unimplemented!()
    }

    unsafe fn copy_acceleration_structure_to_acceleration_structure(
        &mut self,
        _src: &super::AccelerationStructure,
        _dst: &super::AccelerationStructure,
        _copy: wgt::AccelerationStructureCopy,
    ) {
        unimplemented!()
    }

    unsafe fn read_acceleration_structure_compact_size(
        &mut self,
        _acceleration_structure: &super::AccelerationStructure,
        _buf: &super::Buffer,
    ) {
        unimplemented!()
    }

    unsafe fn set_acceleration_structure_dependencies(
        _command_buffers: &[&super::CommandBuffer],
        _dependencies: &[&super::AccelerationStructure],
    ) {
        unimplemented!()
    }

    unsafe fn begin_ray_tracing_pass(&mut self, _desc: &crate::RayTracingPassDescriptor) {
        unimplemented!()
    }

    unsafe fn end_ray_tracing_pass(&mut self) {
        unimplemented!()
    }

    unsafe fn set_ray_tracing_pipeline(
        &mut self,
        _pipeline: &<Self::A as crate::Api>::RayTracingPipeline,
    ) {
        unimplemented!()
    }

    unsafe fn trace_rays(
        &mut self,
        _count: [u32; 3],
        _ray_generation_group_data: crate::PipelineGroupData<super::Buffer>,
        _miss_group_data: crate::PipelineGroupData<super::Buffer>,
        _intersection_group_data: crate::PipelineGroupData<super::Buffer>,
    ) {
        unimplemented!()
    }
}

#[cfg(not(webgl))]
#[doc(hidden)]
pub mod dedup_self_test {
    use alloc::{boxed::Box, sync::Arc, vec};
    use core::num::NonZeroU32;

    use crate::CommandEncoder as _;

    use super::*;

    fn test_encoder(
        private_caps: super::super::PrivateCapabilities,
    ) -> super::super::CommandEncoder {
        let counters = Arc::new(wgt::HalCounters::default());
        counters.command_encoders.add(1);
        let mut enc = super::super::CommandEncoder {
            cmd_buffer: super::super::CommandBuffer::default(),
            state: State::default(),
            private_caps,
            counters,
        };
        unsafe { enc.begin_encoding(None) }.unwrap();
        enc
    }

    fn make_buffer(id: u32, target: super::super::BindTarget) -> super::super::Buffer {
        super::super::Buffer {
            raw: Some(glow::NativeBuffer(NonZeroU32::new(id).unwrap())),
            target,
            size: 256,
            map_flags: 0,
            map_state: Arc::new(super::super::MaybeMutex::new(
                super::super::BufferMapState {
                    mapped: false,
                    data: None,
                    offset_of_current_mapping: 0,
                },
            )),
            drop_guard: None,
        }
    }

    fn make_pipeline(
        program_id: u32,
        stride: u32,
        step: wgt::VertexStepMode,
        attr_offset: u32,
        attr_location: u32,
        first_instance_loc: Option<glow::UniformLocation>,
    ) -> super::super::RenderPipeline {
        let mut vertex_buffers: Box<[Option<super::super::VertexBufferDesc>]> =
            vec![None; crate::MAX_VERTEX_BUFFERS].into_boxed_slice();
        vertex_buffers[0] = Some(super::super::VertexBufferDesc { step, stride });
        super::super::RenderPipeline {
            inner: Arc::new(super::super::PipelineInner {
                program: glow::NativeProgram(NonZeroU32::new(program_id).unwrap()),
                sampler_map: [None; super::super::MAX_TEXTURE_SLOTS],
                first_instance_location: first_instance_loc,
                immediates_descs: ArrayVec::new(),
                clip_distance_count: 0,
                cached: true,
            }),
            primitive: wgt::PrimitiveState::default(),
            vertex_buffers,
            vertex_attributes: vec![super::super::AttributeDesc {
                location: attr_location,
                offset: attr_offset,
                buffer_index: 0,
                format_desc: super::super::VertexFormatDesc {
                    element_count: 3,
                    element_format: glow::FLOAT,
                    attrib_kind: super::super::VertexAttribKind::Float,
                },
            }]
            .into_boxed_slice(),
            color_targets: Box::new([]),
            depth: None,
            depth_bias: wgt::DepthBiasState::default(),
            stencil: None,
            alpha_to_coverage_enabled: false,
            patch_control_points: 0,
        }
    }

    pub fn cross_unit_bind_texture_invalidates_conflicting_mip_and_aspect_state() {
        let mut enc = test_encoder(super::super::PrivateCapabilities::empty());
        let tex_raw = glow::NativeTexture(NonZeroU32::new(42).unwrap());

        let tex_entry = |binding: u32| wgt::BindGroupLayoutEntry {
            binding,
            visibility: wgt::ShaderStages::FRAGMENT,
            ty: wgt::BindingType::Texture {
                sample_type: wgt::TextureSampleType::Float { filterable: true },
                view_dimension: wgt::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = super::super::PipelineLayout {
            group_infos: vec![Some(super::super::BindGroupLayoutInfo {
                entries: Arc::from([tex_entry(0), tex_entry(1)]),
                binding_to_slot: vec![0, 1].into_boxed_slice(),
            })]
            .into_boxed_slice(),
            naga_options: Default::default(),
        };

        let bg_unit0_mip0 = super::super::BindGroup {
            contents: vec![super::super::RawBinding::Texture {
                raw: tex_raw,
                target: glow::TEXTURE_2D,
                aspects: crate::FormatAspects::COLOR,
                mip_levels: 0..1,
            }]
            .into_boxed_slice(),
        };
        let bg_unit1_mip1 = super::super::BindGroup {
            contents: vec![
                super::super::RawBinding::Texture {
                    raw: tex_raw,
                    target: glow::TEXTURE_2D,
                    aspects: crate::FormatAspects::COLOR,
                    mip_levels: 0..1,
                },
                super::super::RawBinding::Texture {
                    raw: tex_raw,
                    target: glow::TEXTURE_2D,
                    aspects: crate::FormatAspects::COLOR,
                    mip_levels: 1..2,
                },
            ]
            .into_boxed_slice(),
        };
        let bg_unit1_stencil = super::super::BindGroup {
            contents: vec![
                super::super::RawBinding::Texture {
                    raw: tex_raw,
                    target: glow::TEXTURE_2D,
                    aspects: crate::FormatAspects::DEPTH,
                    mip_levels: 0..1,
                },
                super::super::RawBinding::Texture {
                    raw: tex_raw,
                    target: glow::TEXTURE_2D,
                    aspects: crate::FormatAspects::STENCIL,
                    mip_levels: 0..1,
                },
            ]
            .into_boxed_slice(),
        };

        let bind_tex_count = |enc: &super::super::CommandEncoder| {
            enc.cmd_buffer
                .commands
                .iter()
                .filter(|c| matches!(c, C::BindTexture { .. }))
                .count()
        };

        // 1. Bind tex_raw mip 0..1 on unit 0 -> emits 1 BindTexture.
        unsafe { enc.set_bind_group(&layout, 0, &bg_unit0_mip0, &[]) };
        assert_eq!(bind_tex_count(&enc), 1);

        // 2. Re-binding identical mip 0..1 on unit 0 is deduplicated (0 new BindTexture).
        unsafe { enc.set_bind_group(&layout, 0, &bg_unit0_mip0, &[]) };
        assert_eq!(bind_tex_count(&enc), 1);

        // 3. Binding same tex_raw with mip 1..2 on unit 1 must invalidate unit 0's cache entry
        // because GL TEXTURE_BASE_LEVEL/MAX_LEVEL are per-texture-object state.
        unsafe { enc.set_bind_group(&layout, 0, &bg_unit1_mip1, &[]) };
        assert_eq!(bind_tex_count(&enc), 2);
        assert!(enc.state.bound_textures[0].is_none());
        assert_eq!(enc.state.bound_texture_mask & 1, 0);

        // 4. Re-binding unit 0 mip 0..1 must NOT be deduplicated; it re-emits BindTexture
        // and invalidates unit 1.
        unsafe { enc.set_bind_group(&layout, 0, &bg_unit0_mip0, &[]) };
        assert_eq!(bind_tex_count(&enc), 3);
        assert!(enc.state.bound_textures[1].is_none());

        // 5. Same for DEPTH vs STENCIL aspects on the same handle across units 0 and 1.
        let before_aspect = bind_tex_count(&enc);
        unsafe { enc.set_bind_group(&layout, 0, &bg_unit1_stencil, &[]) };
        assert_eq!(bind_tex_count(&enc), before_aspect + 2);
        assert!(enc.state.bound_textures[0].is_none());
    }

    pub fn gles30_vertex_attribute_dedup_and_transition_dirty_mask() {
        // Pure GLES 3.0 capabilities: no VERTEX_BUFFER_LAYOUT, with MEMORY_BARRIERS for barrier test.
        let mut enc = test_encoder(super::super::PrivateCapabilities::MEMORY_BARRIERS);
        let vb = make_buffer(7, glow::ARRAY_BUFFER);

        let p_base = make_pipeline(1, 16, wgt::VertexStepMode::Vertex, 0, 0, None);
        let p_same_layout = make_pipeline(2, 16, wgt::VertexStepMode::Vertex, 0, 0, None);
        let p_diff_stride = make_pipeline(3, 32, wgt::VertexStepMode::Vertex, 0, 0, None);
        let p_diff_attr = make_pipeline(4, 32, wgt::VertexStepMode::Vertex, 4, 0, None);
        let p_instanced = make_pipeline(5, 32, wgt::VertexStepMode::Instance, 4, 0, None);

        let count_attr_cmds = |enc: &super::super::CommandEncoder| {
            let set = enc
                .cmd_buffer
                .commands
                .iter()
                .filter(|c| matches!(c, C::SetVertexAttribute { .. }))
                .count();
            let unset = enc
                .cmd_buffer
                .commands
                .iter()
                .filter(|c| matches!(c, C::UnsetVertexAttribute(_)))
                .count();
            (set, unset)
        };

        // Initial pipeline + vertex buffer + draw -> 1 SetVertexAttribute, 0 Unset.
        unsafe {
            enc.set_render_pipeline(&p_base);
            enc.set_vertex_buffer(0, crate::BufferBinding::new_unchecked(&vb, 0, None));
            enc.draw(0, 3, 0, 1);
        }
        assert_eq!(count_attr_cmds(&enc), (1, 0));

        // Switch to another program with identical vertex attributes & stride -> zero churn!
        unsafe {
            enc.set_render_pipeline(&p_same_layout);
            enc.set_vertex_buffer(0, crate::BufferBinding::new_unchecked(&vb, 0, None));
            enc.draw(0, 3, 0, 1);
        }
        assert_eq!(count_attr_cmds(&enc), (1, 0));

        // Same pipeline, different vertex buffer offset -> re-emits SetVertexAttribute.
        unsafe {
            enc.set_vertex_buffer(0, crate::BufferBinding::new_unchecked(&vb, 16, None));
            enc.draw(0, 3, 0, 1);
        }
        assert_eq!(count_attr_cmds(&enc), (2, 0));

        // Different stride with identical attributes -> re-emits SetVertexAttribute without Unset.
        unsafe {
            enc.set_render_pipeline(&p_diff_stride);
            enc.draw(0, 3, 0, 1);
        }
        assert_eq!(count_attr_cmds(&enc), (3, 0));

        // Different attribute offset on the same location -> re-emits SetVertexAttribute
        // without redundantly disabling and re-enabling the still-active location.
        unsafe {
            enc.set_render_pipeline(&p_diff_attr);
            enc.draw(0, 3, 0, 1);
        }
        assert_eq!(count_attr_cmds(&enc), (4, 0));

        // Adding a second attribute location then dropping it unsets only the removed location.
        let mut p_two_attrs = make_pipeline(6, 32, wgt::VertexStepMode::Vertex, 4, 0, None);
        let mut attr1 = p_two_attrs.vertex_attributes[0].clone();
        attr1.location = 1;
        attr1.offset = 12;
        p_two_attrs.vertex_attributes =
            alloc::vec![p_two_attrs.vertex_attributes[0].clone(), attr1].into_boxed_slice();
        unsafe {
            enc.set_render_pipeline(&p_two_attrs);
            enc.draw(0, 3, 0, 1);
        }
        // Buffer 0 re-emits both attributes (4 + 2 = 6), still 0 Unset.
        assert_eq!(count_attr_cmds(&enc), (6, 0));
        unsafe {
            enc.set_render_pipeline(&p_diff_attr);
            enc.draw(0, 3, 0, 1);
        }
        // Dropping location 1 emits UnsetVertexAttribute(1) without re-emitting unchanged location 0.
        assert_eq!(count_attr_cmds(&enc), (6, 1));

        // Instanced step mode + first_instance change -> re-emits SetVertexAttribute on both draws.
        unsafe {
            enc.set_render_pipeline(&p_instanced);
            enc.draw(0, 3, 0, 1);
        }
        assert_eq!(count_attr_cmds(&enc), (7, 1));
        unsafe {
            enc.draw(0, 3, 2, 1);
        }
        assert_eq!(count_attr_cmds(&enc), (8, 1));

        // STORAGE_READ_WRITE -> VERTEX barrier must unset active attributes and only dirty
        // slots that actually hold a vertex buffer (slot 0), never leaving unused slots stuck.
        unsafe {
            enc.transition_buffers(core::iter::once(crate::BufferBarrier {
                buffer: &vb,
                usage: crate::StateTransition {
                    from: wgt::BufferUses::STORAGE_READ_WRITE,
                    to: wgt::BufferUses::VERTEX,
                },
            }));
        }
        assert_eq!(enc.state.dirty_vbuf_mask, 1 << 0);
        assert!(enc.state.vertex_attributes.is_empty());
        assert_eq!(count_attr_cmds(&enc), (8, 2));
    }

    pub fn copy_query_results_invalidates_index_buffer_only_for_element_array_target() {
        let mut enc = test_encoder(super::super::PrivateCapabilities::empty());
        let ib_a = make_buffer(10, glow::ELEMENT_ARRAY_BUFFER);
        let ib_b = make_buffer(11, glow::ELEMENT_ARRAY_BUFFER);
        let copy_buf = make_buffer(12, glow::COPY_WRITE_BUFFER);
        let qs = super::super::QuerySet {
            queries: vec![glow::NativeQuery(NonZeroU32::new(1).unwrap())].into_boxed_slice(),
            target: glow::ANY_SAMPLES_PASSED,
        };

        let set_ib_count = |enc: &super::super::CommandEncoder| {
            enc.cmd_buffer
                .commands
                .iter()
                .filter(|c| matches!(c, C::SetIndexBuffer(_)))
                .count()
        };

        let binding_a = crate::BufferBinding::new_unchecked(&ib_a, 0, None);
        unsafe { enc.set_index_buffer(binding_a.clone(), wgt::IndexFormat::Uint16) };
        assert_eq!(set_ib_count(&enc), 1);

        // Copying query results to a non-ELEMENT_ARRAY_BUFFER keeps index_buffer cache valid.
        unsafe {
            enc.copy_query_results(&qs, 0..1, &copy_buf, 0, wgt::BufferSize::new(8).unwrap())
        };
        unsafe { enc.set_index_buffer(binding_a.clone(), wgt::IndexFormat::Uint16) };
        assert_eq!(set_ib_count(&enc), 1);

        // Copying query results into an ELEMENT_ARRAY_BUFFER invalidates index_buffer cache
        // so re-binding ib_a MUST emit C::SetIndexBuffer again.
        unsafe { enc.copy_query_results(&qs, 0..1, &ib_b, 0, wgt::BufferSize::new(8).unwrap()) };
        assert!(enc.state.index_buffer.is_none());
        unsafe { enc.set_index_buffer(binding_a, wgt::IndexFormat::Uint16) };
        assert_eq!(set_ib_count(&enc), 2);
    }
}

#[cfg(all(test, not(webgl)))]
mod tests {
    use super::dedup_self_test;

    #[test]
    fn cross_unit_bind_texture_invalidates_conflicting_mip_and_aspect_state() {
        dedup_self_test::cross_unit_bind_texture_invalidates_conflicting_mip_and_aspect_state();
    }

    #[test]
    fn gles30_vertex_attribute_dedup_and_transition_dirty_mask() {
        dedup_self_test::gles30_vertex_attribute_dedup_and_transition_dirty_mask();
    }

    #[test]
    fn copy_query_results_invalidates_index_buffer_only_for_element_array_target() {
        dedup_self_test::copy_query_results_invalidates_index_buffer_only_for_element_array_target(
        );
    }
}
