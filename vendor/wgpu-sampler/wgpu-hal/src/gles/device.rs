use alloc::{
    borrow::{Cow, ToOwned},
    format,
    string::String,
    string::ToString as _,
    sync::Arc,
    vec,
    vec::Vec,
};
use core::{cmp::max, convert::TryInto, num::NonZeroU32, ptr, sync::atomic::Ordering};

use arrayvec::ArrayVec;
use glow::HasContext;
use naga::FastHashMap;

use super::{conv, lock, MaybeMutex, PrivateCapabilities};
use crate::auxil::map_naga_stage;
use crate::TlasInstance;

type ShaderStage<'a> = (
    naga::ShaderStage,
    &'a crate::ProgrammableStage<'a, super::ShaderModule>,
);
type NameBindingMap = FastHashMap<String, (super::BindingRegister, u8)>;

struct CompilationContext<'a> {
    layout: &'a super::PipelineLayout,
    sampler_map: &'a mut super::SamplerBindMap,
    name_binding_map: &'a mut NameBindingMap,
    immediates_items: &'a mut Vec<naga::back::glsl::ImmediateItem>,
    multiview_mask: Option<NonZeroU32>,
    clip_distance_count: &'a mut u32,
    varying_bindings: &'a mut Vec<(naga::ShaderStage, u32, String)>,
    needs_binding_remap: &'a mut bool,
}

impl CompilationContext<'_> {
    fn consume_pretranslated(
        self,
        meta: &super::PretranslatedGlslMeta,
        naga_stage: naga::ShaderStage,
    ) {
        if meta.needs_binding_remap {
            *self.needs_binding_remap = true;
        }
        for (name, register, slot) in &meta.name_bindings {
            self.name_binding_map
                .insert(name.clone(), (*register, *slot));
        }
        for &(tex, sam) in &meta.sampler_pairs {
            if (tex as usize) < self.sampler_map.len() {
                self.sampler_map[tex as usize] = Some(sam);
            }
        }
        for (location, name) in &meta.varyings {
            match naga_stage {
                naga::ShaderStage::Vertex | naga::ShaderStage::Fragment => {
                    self.varying_bindings
                        .push((naga_stage, *location, name.clone()));
                }
                _ => {}
            }
        }
        if naga_stage == naga::ShaderStage::Vertex {
            *self.clip_distance_count = meta.clip_distance_count;
        }
    }

    fn consume_reflection(
        self,
        module: &naga::Module,
        ep_info: &naga::valid::FunctionInfo,
        reflection_info: naga::back::glsl::ReflectionInfo,
        naga_stage: naga::ShaderStage,
        naga_options: &naga::back::glsl::Options,
        needs_binding_remap: bool,
    ) -> Option<super::PretranslatedGlslMeta> {
        let mut stage_bindings: Vec<(String, super::BindingRegister, u8)> = Vec::new();
        let mut stage_samplers: Vec<(u8, u8)> = Vec::new();
        let mut stage_varyings: Vec<(u32, String)> = Vec::new();
        let capture_meta = reflection_info.immediates_items.is_empty();

        for (handle, var) in module.global_variables.iter() {
            if ep_info[handle].is_empty() {
                continue;
            }
            let register = match var.space {
                naga::AddressSpace::Uniform => super::BindingRegister::UniformBuffers,
                naga::AddressSpace::Storage { .. } => super::BindingRegister::StorageBuffers,
                _ => continue,
            };

            let br = var.binding.as_ref().unwrap();
            let slot = self.layout.get_slot(br);

            let name = match reflection_info.uniforms.get(&handle) {
                Some(name) => name.clone(),
                None => continue,
            };
            log::trace!(
                "Rebind buffer: {:?} -> {}, register={:?}, slot={}",
                var.name.as_ref(),
                &name,
                register,
                slot
            );
            if capture_meta {
                stage_bindings.push((name.clone(), register, slot));
            }
            self.name_binding_map.insert(name, (register, slot));
        }

        for (name, mapping) in reflection_info.texture_mapping {
            let var = &module.global_variables[mapping.texture];
            let register = match module.types[var.ty].inner {
                naga::TypeInner::Image {
                    class: naga::ImageClass::Storage { .. },
                    ..
                } => super::BindingRegister::Images,
                _ => super::BindingRegister::Textures,
            };

            let tex_br = var.binding.as_ref().unwrap();
            let texture_linear_index = self.layout.get_slot(tex_br);

            if capture_meta {
                stage_bindings.push((name.clone(), register, texture_linear_index));
            }
            self.name_binding_map
                .insert(name, (register, texture_linear_index));
            if let Some(sampler_handle) = mapping.sampler {
                let sam_br = module.global_variables[sampler_handle]
                    .binding
                    .as_ref()
                    .unwrap();
                let sampler_linear_index = self.layout.get_slot(sam_br);
                if capture_meta {
                    stage_samplers.push((texture_linear_index, sampler_linear_index));
                }
                self.sampler_map[texture_linear_index as usize] = Some(sampler_linear_index);
            }
        }

        for (name, location) in reflection_info.varying {
            match naga_stage {
                naga::ShaderStage::Vertex | naga::ShaderStage::Fragment => {
                    assert_eq!(location.index, 0);
                    if capture_meta {
                        stage_varyings.push((location.location, name.clone()));
                    }
                    self.varying_bindings
                        .push((naga_stage, location.location, name));
                }
                naga::ShaderStage::Compute => {}
                naga::ShaderStage::Task
                | naga::ShaderStage::Mesh
                | naga::ShaderStage::RayGeneration
                | naga::ShaderStage::AnyHit
                | naga::ShaderStage::ClosestHit
                | naga::ShaderStage::Miss => unreachable!(),
            }
        }

        *self.immediates_items = reflection_info.immediates_items;

        if naga_stage == naga::ShaderStage::Vertex {
            *self.clip_distance_count = reflection_info.clip_distance_count;
        }

        capture_meta.then(|| {
            let glsl_version = match naga_options.version {
                naga::back::glsl::Version::Embedded { version, .. }
                | naga::back::glsl::Version::Desktop(version) => version,
            };
            super::PretranslatedGlslMeta {
                glsl_version,
                writer_flags: naga_options.writer_flags.bits(),
                needs_binding_remap,
                clip_distance_count: if naga_stage == naga::ShaderStage::Vertex {
                    reflection_info.clip_distance_count
                } else {
                    0
                },
                name_bindings: stage_bindings,
                sampler_pairs: stage_samplers,
                varyings: stage_varyings,
            }
        })
    }
}

/// Unbound: one graphics program descriptor for batched/pipelined GLES precompilation.
#[derive(Debug)]
pub struct GlesProgramPrecompileRequest<'a> {
    pub layout: &'a super::PipelineLayout,
    pub vertex_module: &'a super::ShaderModule,
    pub vertex_entry: &'a str,
    pub fragment_module: Option<&'a super::ShaderModule>,
    pub fragment_entry: Option<&'a str>,
    pub label: Option<&'a str>,
}

impl super::Device {
    /// Whether the context supports native mirror-once wrapping.
    pub fn sampler_mirror_clamp(&self) -> bool {
        self.shared.sampler_mirror_clamp
    }

    /// Unbound: the sampler LOD bias range (`GL_MAX_TEXTURE_LOD_BIAS`), desktop OpenGL only.
    pub fn sampler_lod_bias_limit(&self) -> Option<f32> {
        self.shared.max_lod_bias
    }

    /// Unbound: whether the context supports native sampled texture view swizzles (`glTextureView`).
    pub fn supports_texture_view_swizzle(&self) -> bool {
        self.shared.texture_view.is_some()
    }

    /// Unbound: whether this GL backend is OpenGL ES (true) or desktop OpenGL (false).
    pub fn is_es(&self) -> bool {
        self.shared.es
    }

    /// Unbound: numeric GLSL version targeted by this context (e.g. 300, 310, 320, 450).
    pub fn glsl_version(&self) -> u16 {
        match self.shared.shading_language_version {
            naga::back::glsl::Version::Embedded { version, .. }
            | naga::back::glsl::Version::Desktop(version) => version,
        }
    }

    /// Unbound: bitmask matching `unbound_shaders::gles_pretranslate::GLES_WRITER_FLAG_*` for
    /// this context's GLSL writer flags.
    pub fn pretranslate_writer_flags(&self) -> u32 {
        let mut flags = (1u32 << 0) | (1u32 << 1); // ADJUST_COORDINATE_SPACE | FORCE_POINT_SIZE
        if self
            .shared
            .private_caps
            .contains(PrivateCapabilities::SHADER_TEXTURE_SHADOW_LOD)
        {
            flags |= 1u32 << 2;
        }
        if self
            .shared
            .private_caps
            .contains(PrivateCapabilities::FULLY_FEATURED_INSTANCING)
        {
            flags |= 1u32 << 3;
        }
        flags
    }

    /// Unbound: whether `GL_KHR_parallel_shader_compile` / `GL_ARB_parallel_shader_compile` is
    /// available on this context.
    pub fn supports_parallel_shader_compile(&self) -> bool {
        self.shared.supports_parallel_shader_compile
    }

    /// Unbound: number of shader stages served from pre-translated GLSL passthrough without Naga.
    pub fn pretranslated_glsl_hits(&self) -> u64 {
        self.shared.pretranslated_glsl_hits.load(Ordering::Relaxed)
    }

    /// Unbound: number of shader stages served from the persistent `.ugsl` disk cache without Naga.
    pub fn glsl_disk_cache_hits(&self) -> u64 {
        self.shared.glsl_disk_cache_hits.load(Ordering::Relaxed)
    }

    /// Unbound: enables the persistent on-disk OpenGL / OpenGL ES program binary (`.ugpb`) and
    /// translated GLSL (`.ugsl`) cache at `dir`. Opens even when `GL_NUM_PROGRAM_BINARY_FORMATS == 0`
    /// so warm runs skip Naga WGSL -> GLSL translation via the `.ugsl` cache.
    #[cfg(native)]
    pub fn set_program_binary_cache_dir(&self, dir: std::path::PathBuf) -> bool {
        let cache = super::program_cache::ProgramBinaryCache::open(dir);
        *self.shared.program_binary_cache.lock() = Some(cache);
        true
    }

    /// Unbound: whether the context exposes `glProgramBinary` / `glGetProgramBinary`.
    #[cfg(native)]
    pub fn supports_program_binary(&self) -> bool {
        self.shared.supports_program_binary
    }

    /// Unbound: flushes pending asynchronous program binary cache writes to disk.
    #[cfg(native)]
    pub fn flush_program_binary_cache(&self) {
        if let Some(cache) = self.shared.program_binary_cache.lock().clone() {
            cache.flush();
        }
    }

    /// # Safety
    ///
    /// - `name` must be created respecting `desc`
    /// - `name` must be a texture
    /// - If `drop_callback` is [`None`], wgpu-hal will take ownership of the texture. If
    ///   `drop_callback` is [`Some`], the texture must be valid until the callback is called.
    #[cfg(any(native, Emscripten))]
    pub unsafe fn texture_from_raw(
        &self,
        name: NonZeroU32,
        desc: &crate::TextureDescriptor,
        drop_callback: Option<crate::DropCallback>,
    ) -> super::Texture {
        unsafe {
            self.texture_from_raw_with_target(
                name,
                super::Texture::get_info_from_desc(desc),
                desc,
                drop_callback,
            )
        }
    }

    /// Wraps a native texture whose target is supplied separately from its shape.
    ///
    /// # Safety
    ///
    /// The texture must match `desc` and `target`, and remain valid until the drop callback.
    /// The ordinary raw-texture ownership rules apply.
    #[cfg(any(native, Emscripten))]
    pub unsafe fn texture_from_raw_with_target(
        &self,
        name: NonZeroU32,
        target: u32,
        desc: &crate::TextureDescriptor,
        drop_callback: Option<crate::DropCallback>,
    ) -> super::Texture {
        #[cfg(native)]
        self.shared.invalidate_texture_params(name.get());
        super::Texture {
            inner: super::TextureInner::Texture {
                raw: glow::NativeTexture(name),
                target,
            },
            drop_guard: crate::DropGuard::from_option(drop_callback),
            mip_level_count: desc.mip_level_count,
            array_layer_count: desc.array_layer_count(),
            format: desc.format,
            format_desc: self.shared.describe_texture_format(desc.format),
            copy_size: desc.copy_extent(),
        }
    }

    /// # Safety
    ///
    /// - `name` must be created respecting `desc`
    /// - `name` must be a renderbuffer
    /// - If `drop_callback` is [`None`], wgpu-hal will take ownership of the renderbuffer. If
    ///   `drop_callback` is [`Some`], the renderbuffer must be valid until the callback is called.
    #[cfg(any(native, Emscripten))]
    pub unsafe fn texture_from_raw_renderbuffer(
        &self,
        name: NonZeroU32,
        desc: &crate::TextureDescriptor,
        drop_callback: Option<crate::DropCallback>,
    ) -> super::Texture {
        super::Texture {
            inner: super::TextureInner::Renderbuffer {
                raw: glow::NativeRenderbuffer(name),
            },
            drop_guard: crate::DropGuard::from_option(drop_callback),
            mip_level_count: desc.mip_level_count,
            array_layer_count: desc.array_layer_count(),
            format: desc.format,
            format_desc: self.shared.describe_texture_format(desc.format),
            copy_size: desc.copy_extent(),
        }
    }

    /// # Safety
    ///
    /// - `name` must be a non-zero GL buffer name created respecting `desc`.
    /// - The buffer's storage size must be at least `desc.size`.
    /// - If `desc.usage` includes [`BufferUses::MAP_READ`](wgt::BufferUses::MAP_READ) or
    ///   [`BufferUses::MAP_WRITE`](wgt::BufferUses::MAP_WRITE), the GL buffer must have
    ///   been allocated with `glBufferStorage` (or equivalent) using flags compatible
    ///   with persistent mapping (`GL_MAP_PERSISTENT_BIT` plus matching read/write/coherent
    ///   bits). Buffers created with the legacy `glBufferData` family cannot be mapped
    ///   through this path.
    /// - If `drop_callback` is [`None`], wgpu-hal will take ownership of the buffer and
    ///   call `glDeleteBuffers` on it. If `drop_callback` is [`Some`], the buffer must
    ///   remain valid until the callback is invoked.
    #[cfg(any(native, Emscripten))]
    pub unsafe fn buffer_from_raw(
        &self,
        name: NonZeroU32,
        desc: &crate::BufferDescriptor,
        drop_callback: Option<crate::DropCallback>,
    ) -> super::Buffer {
        let target = if desc.usage.contains(wgt::BufferUses::INDEX) {
            glow::ELEMENT_ARRAY_BUFFER
        } else {
            glow::ARRAY_BUFFER
        };

        let is_host_visible = desc
            .usage
            .intersects(wgt::BufferUses::MAP_READ | wgt::BufferUses::MAP_WRITE);
        let is_coherent = desc
            .memory_flags
            .contains(crate::MemoryFlags::PREFER_COHERENT);

        let mut map_flags = 0;
        if desc.usage.contains(wgt::BufferUses::MAP_READ) {
            map_flags |= glow::MAP_READ_BIT;
        }
        if desc.usage.contains(wgt::BufferUses::MAP_WRITE) {
            map_flags |= glow::MAP_WRITE_BIT;
        }
        if is_host_visible {
            map_flags |= glow::MAP_PERSISTENT_BIT;
            if is_coherent {
                map_flags |= glow::MAP_COHERENT_BIT;
            }
        }
        if !is_coherent && desc.usage.contains(wgt::BufferUses::MAP_WRITE) {
            map_flags |= glow::MAP_FLUSH_EXPLICIT_BIT;
        }

        self.counters.buffers.add(1);

        super::Buffer {
            raw: Some(glow::NativeBuffer(name)),
            target,
            size: desc.size,
            map_flags,
            map_state: Arc::new(MaybeMutex::new(super::BufferMapState {
                mapped: false,
                data: None,
                offset_of_current_mapping: 0,
            })),
            drop_guard: crate::DropGuard::from_option(drop_callback).map(Arc::new),
        }
    }

    fn gl_shader_target(naga_stage: naga::ShaderStage) -> u32 {
        match naga_stage {
            naga::ShaderStage::Vertex => glow::VERTEX_SHADER,
            naga::ShaderStage::Fragment => glow::FRAGMENT_SHADER,
            naga::ShaderStage::Compute => glow::COMPUTE_SHADER,
            naga::ShaderStage::Task
            | naga::ShaderStage::Mesh
            | naga::ShaderStage::RayGeneration
            | naga::ShaderStage::AnyHit
            | naga::ShaderStage::ClosestHit
            | naga::ShaderStage::Miss => unreachable!(),
        }
    }

    /// Unbound: submits `glShaderSource` + `glCompileShader` without synchronously querying
    /// `GL_COMPILE_STATUS`, allowing the GL driver to compile vertex and fragment stages in
    /// parallel before `glLinkProgram`. Compile errors are checked if `glLinkProgram` fails.
    unsafe fn submit_shader_compile(
        gl: &glow::Context,
        shader: &str,
        naga_stage: naga::ShaderStage,
        #[cfg_attr(target_arch = "wasm32", allow(unused))] label: Option<&str>,
    ) -> glow::Shader {
        let target = Self::gl_shader_target(naga_stage);
        let raw = unsafe { gl.create_shader(target) }.unwrap();
        #[cfg(native)]
        if gl.supports_debug() {
            let name = raw.0.get();
            unsafe { gl.object_label(glow::SHADER, name, label) };
        }
        unsafe { gl.shader_source(raw, shader) };
        unsafe { gl.compile_shader(raw) };
        raw
    }

    fn generate_shader_source<'a>(
        gl: &glow::Context,
        shared: &super::AdapterShared,
        naga_stage: naga::ShaderStage,
        stage: &'a crate::ProgrammableStage<'a, super::ShaderModule>,
        context: CompilationContext,
    ) -> Result<Cow<'a, str>, crate::PipelineError> {
        use naga::back::glsl;
        let pipeline_options = glsl::PipelineOptions {
            shader_stage: naga_stage,
            entry_point: stage.entry_point.to_owned(),
            multiview: context
                .multiview_mask
                .map(|a| NonZeroU32::new(a.get().count_ones()).unwrap()),
        };

        let naga = match stage.module.source {
            super::ShaderModuleSource::Naga(ref naga) => naga,
            super::ShaderModuleSource::PretranslatedGlsl {
                ref source,
                ref meta,
            } => {
                shared
                    .pretranslated_glsl_hits
                    .fetch_add(1, Ordering::Relaxed);
                context.consume_pretranslated(meta, naga_stage);
                return Ok(Cow::Borrowed(source));
            }
            super::ShaderModuleSource::Passthrough { ref source } => {
                return Ok(Cow::Borrowed(source));
            }
        };

        use naga::proc::BoundsCheckPolicy;
        // The image bounds checks require the TEXTURE_LEVELS feature available in GL core 4.3+.
        let version = gl.version();
        let image_bounds_checked = !version.is_embedded && (version.major, version.minor) >= (4, 3);
        let image_check = if image_bounds_checked {
            BoundsCheckPolicy::ReadZeroSkipWrite
        } else {
            BoundsCheckPolicy::Unchecked
        };

        let needs_temp_options = stage.zero_initialize_workgroup_memory
            != context.layout.naga_options.zero_initialize_workgroup_memory;
        let mut temp_options;
        let naga_options = if needs_temp_options {
            // We use a conditional here, as cloning the naga_options could be expensive
            // That is, we want to avoid doing that unless we cannot avoid it
            temp_options = context.layout.naga_options.clone();
            temp_options.zero_initialize_workgroup_memory = stage.zero_initialize_workgroup_memory;
            &temp_options
        } else {
            &context.layout.naga_options
        };

        let stage_needs_binding_remap = !shared
            .private_caps
            .contains(PrivateCapabilities::SHADER_BINDING_LAYOUT);

        // Unbound: check persistent `.ugsl` translated-GLSL + reflection cache on disk before
        // invoking Naga so warm runs skip WGSL -> GLSL translation even when
        // `GL_NUM_PROGRAM_BINARY_FORMATS == 0`.
        #[cfg(native)]
        let glsl_disk_cache_target =
            if stage.constants.is_empty() && context.multiview_mask.is_none() {
                if let (Some(src_hash), Some(cache)) =
                    (naga.source_hash, shared.program_binary_cache.lock().clone())
                {
                    let key = super::program_cache::compute_glsl_key(
                        &shared.program_binary_driver_key,
                        &src_hash,
                        naga_stage,
                        stage.entry_point,
                        naga_options,
                        image_bounds_checked,
                        stage_needs_binding_remap,
                    );
                    if let Some(cached) = cache.load_glsl(&key) {
                        shared.glsl_disk_cache_hits.fetch_add(1, Ordering::Relaxed);
                        context.consume_pretranslated(&cached.meta, naga_stage);
                        return Ok(Cow::Owned(cached.glsl));
                    }
                    Some((cache, key))
                } else {
                    None
                }
            } else {
                None
            };

        let (module, info) = naga::back::pipeline_constants::process_overrides(
            &naga.module,
            &naga.info,
            Some((naga_stage, stage.entry_point)),
            stage.constants,
        )
        .map_err(|e| {
            let msg = format!("{e}");
            crate::PipelineError::PipelineConstants(map_naga_stage(naga_stage), msg)
        })?;

        let entry_point_index = module
            .entry_points
            .iter()
            .position(|ep| ep.name.as_str() == stage.entry_point)
            .ok_or(crate::PipelineError::EntryPoint(naga_stage))?;

        // Other bounds check are either provided by glsl or not implemented yet.
        let policies = naga::proc::BoundsCheckPolicies {
            index: BoundsCheckPolicy::Unchecked,
            buffer: BoundsCheckPolicy::Unchecked,
            image_load: image_check,
            binding_array: BoundsCheckPolicy::Unchecked,
        };

        let mut output = String::new();
        let mut writer = glsl::Writer::new(
            &mut output,
            &module,
            &info,
            naga_options,
            &pipeline_options,
            policies,
        )
        .map_err(|e| {
            let msg = format!("{e}");
            crate::PipelineError::Linkage(map_naga_stage(naga_stage), msg)
        })?;

        let reflection_info = writer.write().map_err(|e| {
            let msg = format!("{e}");
            crate::PipelineError::Linkage(map_naga_stage(naga_stage), msg)
        })?;

        log::debug!("Naga generated shader:\n{output}");

        let captured_meta = context.consume_reflection(
            &module,
            info.get_entry_point(entry_point_index),
            reflection_info,
            naga_stage,
            naga_options,
            stage_needs_binding_remap,
        );

        #[cfg(native)]
        if let (Some((cache, key)), Some(meta)) = (glsl_disk_cache_target, captured_meta) {
            cache.store_glsl(
                key,
                super::program_cache::CachedGlslStage {
                    glsl: output.clone(),
                    meta,
                },
            );
        }
        #[cfg(not(native))]
        let _ = captured_meta;

        Ok(Cow::Owned(output))
    }

    unsafe fn create_pipeline<'a>(
        &self,
        gl: &glow::Context,
        shaders: ArrayVec<ShaderStage<'a>, { crate::MAX_CONCURRENT_SHADER_STAGES }>,
        layout: &super::PipelineLayout,
        #[cfg_attr(target_arch = "wasm32", allow(unused))] label: Option<&str>,
        multiview_mask: Option<NonZeroU32>,
    ) -> Result<Arc<super::PipelineInner>, crate::PipelineError> {
        let mut program_stages = ArrayVec::new();
        let group_to_binding_to_slot = layout
            .group_infos
            .iter()
            .map(|group| group.as_ref().map(|group| group.binding_to_slot.clone()))
            .collect::<Vec<_>>();
        for &(naga_stage, stage) in &shaders {
            program_stages.push(super::ProgramStage {
                naga_stage: naga_stage.to_owned(),
                shader_id: stage.module.id,
                entry_point: stage.entry_point.to_owned(),
                zero_initialize_workgroup_memory: stage.zero_initialize_workgroup_memory,
                constant_hash: Self::create_constant_hash(stage),
            });
        }
        let mut guard = self
            .shared
            .program_cache
            .try_lock()
            .expect("Couldn't acquire program_cache lock");
        // This guard ensures that we can't accidentally destroy a program whilst we're about to reuse it
        // The only place that destroys a pipeline is also locking on `program_cache`
        let program = guard
            .entry(super::ProgramCacheKey {
                stages: program_stages,
                group_to_binding_to_slot: group_to_binding_to_slot.into_boxed_slice(),
            })
            .or_insert_with(|| unsafe {
                Self::create_program(gl, shaders, layout, label, multiview_mask, &self.shared)
            })
            .to_owned()?;
        drop(guard);

        Ok(program)
    }

    fn create_constant_hash(stage: &crate::ProgrammableStage<super::ShaderModule>) -> Vec<u8> {
        let mut buf: Vec<u8> = Vec::new();

        for (key, value) in stage.constants.iter() {
            buf.extend_from_slice(key.as_bytes());
            buf.extend_from_slice(&value.to_ne_bytes());
        }

        buf
    }

    unsafe fn create_program<'a>(
        gl: &glow::Context,
        shaders: ArrayVec<ShaderStage<'a>, { crate::MAX_CONCURRENT_SHADER_STAGES }>,
        layout: &super::PipelineLayout,
        #[cfg_attr(target_arch = "wasm32", allow(unused))] label: Option<&str>,
        multiview_mask: Option<NonZeroU32>,
        shared: &super::AdapterShared,
    ) -> Result<Arc<super::PipelineInner>, crate::PipelineError> {
        let glsl_version = match shared.shading_language_version {
            naga::back::glsl::Version::Embedded { version, .. } => format!("{version} es"),
            naga::back::glsl::Version::Desktop(version) => format!("{version}"),
        };
        let private_caps = shared.private_caps;
        let program = unsafe { gl.create_program() }.unwrap();
        #[cfg(native)]
        if let Some(label) = label {
            if private_caps.contains(PrivateCapabilities::DEBUG_FNS) {
                let name = program.0.get();
                unsafe { gl.object_label(glow::PROGRAM, name, Some(label)) };
            }
        }

        let mut name_binding_map = NameBindingMap::default();
        let mut immediates_items = ArrayVec::<_, { crate::MAX_CONCURRENT_SHADER_STAGES }>::new();
        let mut sampler_map = [None; super::MAX_TEXTURE_SLOTS];
        let mut has_stages = wgt::ShaderStages::empty();
        let mut clip_distance_count = 0;
        let mut varying_bindings: Vec<(naga::ShaderStage, u32, String)> = Vec::new();
        let mut needs_binding_remap = false;
        let mut prepared_stages: ArrayVec<
            (naga::ShaderStage, Cow<'a, str>, Option<&'a str>),
            { crate::MAX_CONCURRENT_SHADER_STAGES },
        > = ArrayVec::new();

        for &(naga_stage, stage) in &shaders {
            has_stages |= map_naga_stage(naga_stage);
            let pc_item = {
                immediates_items.push(Vec::new());
                immediates_items.last_mut().unwrap()
            };
            let context = CompilationContext {
                layout,
                sampler_map: &mut sampler_map,
                name_binding_map: &mut name_binding_map,
                immediates_items: pc_item,
                multiview_mask,
                clip_distance_count: &mut clip_distance_count,
                varying_bindings: &mut varying_bindings,
                needs_binding_remap: &mut needs_binding_remap,
            };

            let source = match Self::generate_shader_source(gl, shared, naga_stage, stage, context)
            {
                Ok(src) => src,
                Err(err) => {
                    unsafe { gl.delete_program(program) };
                    return Err(err);
                }
            };
            prepared_stages.push((naga_stage, source, stage.module.label.as_deref()));
        }

        // Create empty fragment shader if only vertex shader is present
        if has_stages == wgt::ShaderStages::VERTEX {
            let shader_src = format!("#version {glsl_version}\n void main(void) {{}}",);
            log::debug!("Only vertex shader is present. Creating an empty fragment shader",);
            prepared_stages.push((
                naga::ShaderStage::Fragment,
                Cow::Owned(shader_src),
                Some("(wgpu internal) dummy fragment shader"),
            ));
        }

        // Unbound: attempt persistent on-disk `glProgramBinary` hit before compiling GLSL.
        #[cfg(native)]
        let mut binary_cache_target: Option<(
            Arc<super::program_cache::ProgramBinaryCache>,
            [u8; 16],
        )> = None;
        #[cfg(native)]
        let mut loaded_from_binary_cache = false;
        #[cfg(native)]
        if shared.supports_program_binary {
            let cache_opt = shared.program_binary_cache.lock().clone();
            if let Some(cache) = cache_opt {
                let mut stage_refs: ArrayVec<(u32, &str), { crate::MAX_CONCURRENT_SHADER_STAGES }> =
                    ArrayVec::new();
                for (st, src, _) in &prepared_stages {
                    stage_refs.push((Self::gl_shader_target(*st), src.as_ref()));
                }
                let mut varying_refs: Vec<(u32, u32, &str)> = varying_bindings
                    .iter()
                    .map(|(st, loc, name)| (Self::gl_shader_target(*st), *loc, name.as_str()))
                    .collect();
                varying_refs.sort_unstable();
                let key = super::program_cache::compute_program_key(
                    &shared.program_binary_driver_key,
                    &stage_refs,
                    &varying_refs,
                );
                if let Some(binary) = cache.load(&key) {
                    unsafe { gl.program_binary(program, &binary) };
                    if unsafe { gl.get_program_link_status(program) } {
                        loaded_from_binary_cache = true;
                        log::debug!("\tLoaded cached program binary for {program:?}");
                    } else {
                        for _ in 0..8 {
                            if unsafe { gl.get_error() } == glow::NO_ERROR {
                                break;
                            }
                        }
                        cache.invalidate(&key);
                        log::debug!(
                            "\tDriver rejected cached program binary for {program:?}; recompiling"
                        );
                    }
                }
                if !loaded_from_binary_cache {
                    binary_cache_target = Some((cache, key));
                }
            }
        }

        #[cfg(not(native))]
        let loaded_from_binary_cache = false;

        if !loaded_from_binary_cache {
            for (naga_stage, loc, name) in &varying_bindings {
                match naga_stage {
                    naga::ShaderStage::Vertex => {
                        unsafe { gl.bind_attrib_location(program, *loc, name) };
                    }
                    naga::ShaderStage::Fragment => {
                        unsafe { gl.bind_frag_data_location(program, *loc, name) };
                    }
                    _ => {}
                }
            }

            // Unbound: submit all stage compilations before linking so drivers with background
            // shader compiler threads overlap VS + FS compilation and synchronize once at link.
            let mut shaders_to_delete: ArrayVec<
                (glow::Shader, naga::ShaderStage),
                { crate::MAX_CONCURRENT_SHADER_STAGES },
            > = ArrayVec::new();
            for (naga_stage, source, stage_label) in &prepared_stages {
                let shader =
                    unsafe { Self::submit_shader_compile(gl, source, *naga_stage, *stage_label) };
                shaders_to_delete.push((shader, *naga_stage));
            }

            for &(shader, _) in shaders_to_delete.iter() {
                unsafe { gl.attach_shader(program, shader) };
            }
            #[cfg(native)]
            if binary_cache_target.is_some() {
                unsafe { gl.program_binary_retrievable_hint(program, true) };
            }
            unsafe { gl.link_program(program) };

            let linked_ok = unsafe { gl.get_program_link_status(program) };
            if !linked_ok {
                let mut compile_err = None;
                for &(shader, naga_stage) in shaders_to_delete.iter() {
                    if !unsafe { gl.get_shader_compile_status(shader) } {
                        let msg = unsafe { gl.get_shader_info_log(shader) };
                        log::error!("\tShader compilation failed: {msg}");
                        compile_err = Some(crate::PipelineError::Linkage(
                            map_naga_stage(naga_stage),
                            msg,
                        ));
                        break;
                    }
                }
                let link_msg = if compile_err.is_none() {
                    Some(unsafe { gl.get_program_info_log(program) })
                } else {
                    None
                };
                for (shader, _) in shaders_to_delete {
                    unsafe { gl.delete_shader(shader) };
                }
                unsafe { gl.delete_program(program) };
                if let Some(err) = compile_err {
                    return Err(err);
                }
                return Err(crate::PipelineError::Linkage(
                    has_stages,
                    link_msg.unwrap_or_default(),
                ));
            }

            for (shader, _) in shaders_to_delete {
                unsafe { gl.delete_shader(shader) };
            }

            log::debug!("\tLinked program {program:?}");
            if log::log_enabled!(log::Level::Debug) {
                let msg = unsafe { gl.get_program_info_log(program) };
                if !msg.is_empty() {
                    log::debug!("\tLink message: {msg}");
                }
            }

            #[cfg(native)]
            if let Some((cache, key)) = binary_cache_target {
                if let Some(binary) = unsafe { gl.get_program_binary(program) } {
                    if !binary.buffer.is_empty() {
                        cache.store(key, binary);
                    }
                }
            }
        }

        if !private_caps.contains(PrivateCapabilities::SHADER_BINDING_LAYOUT) || needs_binding_remap
        {
            // This remapping is needed when explicit `layout(binding = N)` qualifiers are absent
            // from the shader source (GLES 3.00 / pre-translated ES 3.00 shaders on ES 3.1+).
            unsafe { gl.use_program(Some(program)) };
            for (ref name, (register, slot)) in name_binding_map {
                log::trace!("Get binding {name:?} from program {program:?}");
                match register {
                    super::BindingRegister::UniformBuffers => {
                        if let Some(index) = unsafe { gl.get_uniform_block_index(program, name) } {
                            log::trace!("\tBinding slot {slot} to block index {index}");
                            unsafe { gl.uniform_block_binding(program, index, slot as _) };
                        }
                    }
                    super::BindingRegister::StorageBuffers => {
                        if !private_caps.contains(PrivateCapabilities::SHADER_BINDING_LAYOUT) {
                            let index = unsafe { gl.get_shader_storage_block_index(program, name) }
                                .unwrap();
                            log::error!("Unable to re-map shader storage block {name} to {index}");
                            return Err(crate::DeviceError::Lost.into());
                        }
                    }
                    super::BindingRegister::Textures | super::BindingRegister::Images => {
                        let location = unsafe { gl.get_uniform_location(program, name) };
                        unsafe { gl.uniform_1_i32(location.as_ref(), slot as _) };
                    }
                }
            }
        }

        let mut uniforms = ArrayVec::new();

        for stage_items in immediates_items {
            for item in stage_items {
                let location = unsafe { gl.get_uniform_location(program, &item.access_path) };

                log::trace!(
                    "immediate data item: name={}, ty={:?}, offset={}, location={:?}",
                    item.access_path,
                    item.ty,
                    item.offset,
                    location,
                );

                if let Some(location) = location {
                    uniforms.push(super::ImmediateDesc {
                        location,
                        offset: item.offset,
                        size_bytes: item.size_bytes,
                        ty: item.ty,
                    });
                }
            }
        }

        let first_instance_location = if has_stages.contains(wgt::ShaderStages::VERTEX) {
            // If this returns none (the uniform isn't active), that's fine, we just won't set it.
            unsafe { gl.get_uniform_location(program, naga::back::glsl::FIRST_INSTANCE_BINDING) }
        } else {
            None
        };

        Ok(Arc::new(super::PipelineInner {
            program,
            sampler_map,
            first_instance_location,
            immediates_descs: uniforms,
            clip_distance_count,
            cached: true,
        }))
    }

    /// Unbound: batch-precompiles and links cold graphics programs into `program_cache`,
    /// submitting all `glCompileShader` and `glLinkProgram` calls across the batch before blocking
    /// on `glGetProgramiv(GL_LINK_STATUS)` so drivers with `KHR_parallel_shader_compile` overlap
    /// compilation and linking across background threads.
    pub unsafe fn precompile_graphics_programs(
        &self,
        requests: &[GlesProgramPrecompileRequest<'_>],
    ) -> usize {
        if requests.is_empty() {
            return 0;
        }
        let gl = &self.shared.context.lock();
        let private_caps = self.shared.private_caps;
        let glsl_version = match self.shared.shading_language_version {
            naga::back::glsl::Version::Embedded { version, .. } => format!("{version} es"),
            naga::back::glsl::Version::Desktop(version) => format!("{version}"),
        };
        let empty_constants = naga::back::PipelineConstants::default();

        struct PendingProgram {
            cache_key: super::ProgramCacheKey,
            program: glow::Program,
            has_stages: wgt::ShaderStages,
            shaders_to_delete: ArrayVec<
                (glow::Shader, naga::ShaderStage),
                { crate::MAX_CONCURRENT_SHADER_STAGES },
            >,
            name_binding_map: NameBindingMap,
            immediates_items: ArrayVec<
                Vec<naga::back::glsl::ImmediateItem>,
                { crate::MAX_CONCURRENT_SHADER_STAGES },
            >,
            sampler_map: super::SamplerBindMap,
            clip_distance_count: u32,
            needs_binding_remap: bool,
            loaded_from_binary_cache: bool,
            #[cfg(native)]
            binary_cache_target: Option<(Arc<super::program_cache::ProgramBinaryCache>, [u8; 16])>,
        }

        let mut pending: Vec<PendingProgram> = Vec::new();
        let mut seen_keys: Vec<super::ProgramCacheKey> = Vec::new();

        // Phase 1: check program_cache, translate/load GLSL, attempt binary cache hits, and submit
        // all `glCompileShader` + `glLinkProgram` calls without waiting on `GL_LINK_STATUS`.
        for req in requests {
            let group_to_binding_to_slot = req
                .layout
                .group_infos
                .iter()
                .map(|g| g.as_ref().map(|g| g.binding_to_slot.clone()))
                .collect::<Vec<_>>()
                .into_boxed_slice();
            let mut program_stages = ArrayVec::new();
            program_stages.push(super::ProgramStage {
                naga_stage: naga::ShaderStage::Vertex,
                shader_id: req.vertex_module.id,
                entry_point: req.vertex_entry.to_owned(),
                zero_initialize_workgroup_memory: true,
                constant_hash: Vec::new(),
            });
            if let (Some(fs_mod), Some(fs_entry)) = (req.fragment_module, req.fragment_entry) {
                program_stages.push(super::ProgramStage {
                    naga_stage: naga::ShaderStage::Fragment,
                    shader_id: fs_mod.id,
                    entry_point: fs_entry.to_owned(),
                    zero_initialize_workgroup_memory: true,
                    constant_hash: Vec::new(),
                });
            }
            let cache_key = super::ProgramCacheKey {
                stages: program_stages,
                group_to_binding_to_slot,
            };
            {
                let cache = self.shared.program_cache.lock();
                if cache.contains_key(&cache_key) {
                    continue;
                }
            }
            if seen_keys.contains(&cache_key) {
                continue;
            }
            seen_keys.push(super::ProgramCacheKey {
                stages: cache_key
                    .stages
                    .iter()
                    .map(|s| super::ProgramStage {
                        naga_stage: s.naga_stage,
                        shader_id: s.shader_id,
                        entry_point: s.entry_point.clone(),
                        zero_initialize_workgroup_memory: s.zero_initialize_workgroup_memory,
                        constant_hash: s.constant_hash.clone(),
                    })
                    .collect(),
                group_to_binding_to_slot: cache_key.group_to_binding_to_slot.clone(),
            });

            let vs_stage = crate::ProgrammableStage {
                module: req.vertex_module,
                entry_point: req.vertex_entry,
                constants: &empty_constants,
                zero_initialize_workgroup_memory: true,
            };
            let fs_stage = match (req.fragment_module, req.fragment_entry) {
                (Some(module), Some(entry_point)) => Some(crate::ProgrammableStage {
                    module,
                    entry_point,
                    constants: &empty_constants,
                    zero_initialize_workgroup_memory: true,
                }),
                _ => None,
            };

            let program = unsafe { gl.create_program() }.unwrap();
            #[cfg(native)]
            if let Some(label) = req.label {
                if private_caps.contains(PrivateCapabilities::DEBUG_FNS) {
                    unsafe { gl.object_label(glow::PROGRAM, program.0.get(), Some(label)) };
                }
            }

            let mut name_binding_map = NameBindingMap::default();
            let mut immediates_items =
                ArrayVec::<_, { crate::MAX_CONCURRENT_SHADER_STAGES }>::new();
            let mut sampler_map = [None; super::MAX_TEXTURE_SLOTS];
            let mut has_stages = wgt::ShaderStages::empty();
            let mut clip_distance_count = 0;
            let mut varying_bindings: Vec<(naga::ShaderStage, u32, String)> = Vec::new();
            let mut needs_binding_remap = false;
            let mut prepared_stages: ArrayVec<
                (naga::ShaderStage, Cow<'_, str>, Option<&str>),
                { crate::MAX_CONCURRENT_SHADER_STAGES },
            > = ArrayVec::new();

            let mut stage_err = None;
            let mut stage_list: ArrayVec<
                (
                    naga::ShaderStage,
                    &crate::ProgrammableStage<'_, super::ShaderModule>,
                ),
                { crate::MAX_CONCURRENT_SHADER_STAGES },
            > = ArrayVec::new();
            stage_list.push((naga::ShaderStage::Vertex, &vs_stage));
            if let Some(ref fs) = fs_stage {
                stage_list.push((naga::ShaderStage::Fragment, fs));
            }

            for &(naga_stage, stage) in &stage_list {
                has_stages |= map_naga_stage(naga_stage);
                immediates_items.push(Vec::new());
                let pc_item = immediates_items.last_mut().unwrap();
                let context = CompilationContext {
                    layout: req.layout,
                    sampler_map: &mut sampler_map,
                    name_binding_map: &mut name_binding_map,
                    immediates_items: pc_item,
                    multiview_mask: None,
                    clip_distance_count: &mut clip_distance_count,
                    varying_bindings: &mut varying_bindings,
                    needs_binding_remap: &mut needs_binding_remap,
                };
                match Self::generate_shader_source(gl, &self.shared, naga_stage, stage, context) {
                    Ok(src) => {
                        prepared_stages.push((naga_stage, src, stage.module.label.as_deref()));
                    }
                    Err(err) => {
                        stage_err = Some(err);
                        break;
                    }
                }
            }
            if let Some(err) = stage_err {
                unsafe { gl.delete_program(program) };
                self.shared.program_cache.lock().insert(cache_key, Err(err));
                continue;
            }

            if has_stages == wgt::ShaderStages::VERTEX {
                let shader_src = format!("#version {glsl_version}\n void main(void) {{}}");
                prepared_stages.push((
                    naga::ShaderStage::Fragment,
                    Cow::Owned(shader_src),
                    Some("(wgpu internal) dummy fragment shader"),
                ));
            }

            #[cfg(native)]
            let mut binary_cache_target = None;
            #[cfg(native)]
            let mut loaded_from_binary_cache = false;
            #[cfg(native)]
            if self.shared.supports_program_binary {
                let cache_opt = self.shared.program_binary_cache.lock().clone();
                if let Some(cache) = cache_opt {
                    let mut stage_refs: ArrayVec<
                        (u32, &str),
                        { crate::MAX_CONCURRENT_SHADER_STAGES },
                    > = ArrayVec::new();
                    for (st, src, _) in &prepared_stages {
                        stage_refs.push((Self::gl_shader_target(*st), src.as_ref()));
                    }
                    let mut varying_refs: Vec<(u32, u32, &str)> = varying_bindings
                        .iter()
                        .map(|(st, loc, name)| (Self::gl_shader_target(*st), *loc, name.as_str()))
                        .collect();
                    varying_refs.sort_unstable();
                    let key = super::program_cache::compute_program_key(
                        &self.shared.program_binary_driver_key,
                        &stage_refs,
                        &varying_refs,
                    );
                    if let Some(binary) = cache.load(&key) {
                        unsafe { gl.program_binary(program, &binary) };
                        if unsafe { gl.get_program_link_status(program) } {
                            loaded_from_binary_cache = true;
                        } else {
                            for _ in 0..8 {
                                if unsafe { gl.get_error() } == glow::NO_ERROR {
                                    break;
                                }
                            }
                            cache.invalidate(&key);
                        }
                    }
                    if !loaded_from_binary_cache {
                        binary_cache_target = Some((cache, key));
                    }
                }
            }
            #[cfg(not(native))]
            let loaded_from_binary_cache = false;

            let mut shaders_to_delete = ArrayVec::new();
            if !loaded_from_binary_cache {
                for (naga_stage, loc, name) in &varying_bindings {
                    match naga_stage {
                        naga::ShaderStage::Vertex => {
                            unsafe { gl.bind_attrib_location(program, *loc, name) };
                        }
                        naga::ShaderStage::Fragment => {
                            unsafe { gl.bind_frag_data_location(program, *loc, name) };
                        }
                        _ => {}
                    }
                }
                for (naga_stage, source, stage_label) in &prepared_stages {
                    let shader = unsafe {
                        Self::submit_shader_compile(gl, source, *naga_stage, *stage_label)
                    };
                    shaders_to_delete.push((shader, *naga_stage));
                }
                for &(shader, _) in &shaders_to_delete {
                    unsafe { gl.attach_shader(program, shader) };
                }
                #[cfg(native)]
                if binary_cache_target.is_some() {
                    unsafe { gl.program_binary_retrievable_hint(program, true) };
                }
                unsafe { gl.link_program(program) };
            }

            pending.push(PendingProgram {
                cache_key,
                program,
                has_stages,
                shaders_to_delete,
                name_binding_map,
                immediates_items,
                sampler_map,
                clip_distance_count,
                needs_binding_remap,
                loaded_from_binary_cache,
                #[cfg(native)]
                binary_cache_target,
            });
        }

        // Phase 2: finalize all submitted programs (check link status, remap bindings, cache).
        let mut compiled_count = 0usize;
        for entry in pending {
            let program = entry.program;
            if !entry.loaded_from_binary_cache {
                let linked_ok = unsafe { gl.get_program_link_status(program) };
                if !linked_ok {
                    let mut compile_err = None;
                    for &(shader, naga_stage) in &entry.shaders_to_delete {
                        if !unsafe { gl.get_shader_compile_status(shader) } {
                            let msg = unsafe { gl.get_shader_info_log(shader) };
                            log::error!("\tShader compilation failed: {msg}");
                            compile_err = Some(crate::PipelineError::Linkage(
                                map_naga_stage(naga_stage),
                                msg,
                            ));
                            break;
                        }
                    }
                    let link_msg = if compile_err.is_none() {
                        Some(unsafe { gl.get_program_info_log(program) })
                    } else {
                        None
                    };
                    for (shader, _) in entry.shaders_to_delete {
                        unsafe { gl.delete_shader(shader) };
                    }
                    unsafe { gl.delete_program(program) };
                    let err = compile_err.unwrap_or_else(|| {
                        crate::PipelineError::Linkage(
                            entry.has_stages,
                            link_msg.unwrap_or_default(),
                        )
                    });
                    self.shared
                        .program_cache
                        .lock()
                        .insert(entry.cache_key, Err(err));
                    continue;
                }
                for (shader, _) in entry.shaders_to_delete {
                    unsafe { gl.delete_shader(shader) };
                }
                #[cfg(native)]
                if let Some((cache, key)) = entry.binary_cache_target {
                    if let Some(binary) = unsafe { gl.get_program_binary(program) } {
                        if !binary.buffer.is_empty() {
                            cache.store(key, binary);
                        }
                    }
                }
            }

            if !private_caps.contains(PrivateCapabilities::SHADER_BINDING_LAYOUT)
                || entry.needs_binding_remap
            {
                unsafe { gl.use_program(Some(program)) };
                let mut remap_err = None;
                for (ref name, (register, slot)) in entry.name_binding_map {
                    match register {
                        super::BindingRegister::UniformBuffers => {
                            if let Some(index) =
                                unsafe { gl.get_uniform_block_index(program, name) }
                            {
                                unsafe { gl.uniform_block_binding(program, index, slot as _) };
                            }
                        }
                        super::BindingRegister::StorageBuffers => {
                            if !private_caps.contains(PrivateCapabilities::SHADER_BINDING_LAYOUT) {
                                remap_err =
                                    Some(crate::PipelineError::from(crate::DeviceError::Lost));
                                break;
                            }
                        }
                        super::BindingRegister::Textures | super::BindingRegister::Images => {
                            let location = unsafe { gl.get_uniform_location(program, name) };
                            unsafe { gl.uniform_1_i32(location.as_ref(), slot as _) };
                        }
                    }
                }
                if let Some(err) = remap_err {
                    unsafe { gl.delete_program(program) };
                    self.shared
                        .program_cache
                        .lock()
                        .insert(entry.cache_key, Err(err));
                    continue;
                }
            }

            let mut uniforms = ArrayVec::new();
            for stage_items in entry.immediates_items {
                for item in stage_items {
                    if let Some(location) =
                        unsafe { gl.get_uniform_location(program, &item.access_path) }
                    {
                        uniforms.push(super::ImmediateDesc {
                            location,
                            offset: item.offset,
                            size_bytes: item.size_bytes,
                            ty: item.ty,
                        });
                    }
                }
            }

            let first_instance_location = if entry.has_stages.contains(wgt::ShaderStages::VERTEX) {
                unsafe {
                    gl.get_uniform_location(program, naga::back::glsl::FIRST_INSTANCE_BINDING)
                }
            } else {
                None
            };

            let inner = Arc::new(super::PipelineInner {
                program,
                sampler_map: entry.sampler_map,
                first_instance_location,
                immediates_descs: uniforms,
                clip_distance_count: entry.clip_distance_count,
                cached: true,
            });
            self.shared
                .program_cache
                .lock()
                .insert(entry.cache_key, Ok(inner));
            compiled_count += 1;
        }
        compiled_count
    }

    /// Unbound: whether this desktop OpenGL context supports native SPIR-V geometry shaders
    /// (`GL_ARB_gl_spirv`).
    pub fn supports_geometry_shaders(&self) -> bool {
        !self.shared.es
            && self.shared.shader_binary.is_some()
            && self.shared.specialize_shader.is_some()
    }

    /// Unbound: whether this desktop OpenGL context supports native SPIR-V tessellation shaders
    /// (`GL_ARB_gl_spirv` + `glPatchParameteri`).
    pub fn supports_tessellation_shaders(&self) -> bool {
        self.supports_geometry_shaders() && self.shared.patch_parameter_i.is_some()
    }

    /// Unbound: creates an OpenGL Core render pipeline from pre-compiled OpenGL 4.5 SPIR-V stages
    /// (VS + optional HS/DS/GS + optional FS) using `GL_ARB_gl_spirv`.
    pub unsafe fn create_native_stages_render_pipeline(
        &self,
        desc: &crate::RenderPipelineDescriptor<
            dyn crate::DynPipelineLayout,
            dyn crate::DynShaderModule,
            dyn crate::DynPipelineCache,
        >,
        native: &crate::NativeGraphicsStages,
    ) -> Result<alloc::boxed::Box<dyn crate::DynRenderPipeline>, crate::PipelineError> {
        const GL_SHADER_BINARY_FORMAT_SPIR_V: u32 = 0x9551;
        const GL_GEOMETRY_SHADER: u32 = 0x8DD9;
        const GL_TESS_EVALUATION_SHADER: u32 = 0x8E87;
        const GL_TESS_CONTROL_SHADER: u32 = 0x8E88;

        let layout = desc
            .layout
            .as_any()
            .downcast_ref::<super::PipelineLayout>()
            .expect("pipeline layout is not an OpenGL pipeline layout");

        let (Some(shader_binary), Some(specialize_shader)) =
            (self.shared.shader_binary, self.shared.specialize_shader)
        else {
            return Err(crate::PipelineError::Linkage(
                wgt::ShaderStages::VERTEX,
                "OpenGL context does not support GL_ARB_gl_spirv".into(),
            ));
        };
        if native.patch_control_points > 0 && self.shared.patch_parameter_i.is_none() {
            return Err(crate::PipelineError::Linkage(
                wgt::ShaderStages::VERTEX,
                "OpenGL context does not support tessellation shaders".into(),
            ));
        }

        let (_, vertex_buffers) = match &desc.vertex_processor {
            crate::VertexProcessor::Standard {
                vertex_buffers,
                ref vertex_stage,
            } => (vertex_stage, vertex_buffers),
            crate::VertexProcessor::Mesh { .. } => unreachable!(),
        };

        let gl = &self.shared.context.lock();
        let program = unsafe { gl.create_program() }.unwrap();
        #[cfg(native)]
        if let Some(label) = desc.label {
            if self
                .shared
                .private_caps
                .contains(PrivateCapabilities::DEBUG_FNS)
            {
                let name = program.0.get();
                unsafe { gl.object_label(glow::PROGRAM, name, Some(label)) };
            }
        }

        let compile_spirv_stage = |target: u32,
                                   stage: &crate::NativeSpirvStage,
                                   err_stage: wgt::ShaderStages|
         -> Result<glow::Shader, crate::PipelineError> {
            let mut words = stage.words.clone();
            for &(word_idx, group, binding) in &stage.gl_binding_remaps {
                let slot = layout
                    .group_infos
                    .get(group as usize)
                    .and_then(|g| g.as_ref())
                    .and_then(|g| g.binding_to_slot.get(binding as usize))
                    .copied()
                    .filter(|&s| s != !0)
                    .ok_or_else(|| {
                        crate::PipelineError::Linkage(
                            err_stage,
                            alloc::format!(
                                "missing OpenGL binding slot for group {group} binding {binding}"
                            ),
                        )
                    })?;
                if word_idx < words.len() {
                    words[word_idx] = u32::from(slot);
                }
            }
            let raw = unsafe { gl.create_shader(target) }.map_err(|e| {
                crate::PipelineError::Linkage(err_stage, alloc::format!("glCreateShader: {e}"))
            })?;
            let id = raw.0.get();
            let byte_len = (words.len() * 4) as i32;
            unsafe {
                shader_binary(
                    1,
                    &id,
                    GL_SHADER_BINARY_FORMAT_SPIR_V,
                    words.as_ptr().cast(),
                    byte_len,
                );
            }
            let entry_c = alloc::ffi::CString::new(stage.entry_point.as_str()).map_err(|e| {
                unsafe { gl.delete_shader(raw) };
                crate::PipelineError::Linkage(err_stage, alloc::format!("entry point: {e}"))
            })?;
            unsafe {
                specialize_shader(id, entry_c.as_ptr(), 0, ptr::null(), ptr::null());
            }
            let compiled_ok = unsafe { gl.get_shader_compile_status(raw) };
            let msg = unsafe { gl.get_shader_info_log(raw) };
            if !compiled_ok {
                unsafe { gl.delete_shader(raw) };
                return Err(crate::PipelineError::Linkage(err_stage, msg));
            }
            Ok(raw)
        };

        let mut shaders: ArrayVec<glow::Shader, 5> = ArrayVec::new();
        let stage_specs: [(u32, Option<&crate::NativeSpirvStage>, wgt::ShaderStages); 5] = [
            (
                glow::VERTEX_SHADER,
                Some(&native.vertex),
                wgt::ShaderStages::VERTEX,
            ),
            (
                GL_TESS_CONTROL_SHADER,
                native.hull.as_ref(),
                wgt::ShaderStages::VERTEX,
            ),
            (
                GL_TESS_EVALUATION_SHADER,
                native.domain.as_ref(),
                wgt::ShaderStages::VERTEX,
            ),
            (
                GL_GEOMETRY_SHADER,
                native.geometry.as_ref(),
                wgt::ShaderStages::VERTEX,
            ),
            (
                glow::FRAGMENT_SHADER,
                native.fragment.as_ref(),
                wgt::ShaderStages::FRAGMENT,
            ),
        ];
        for (target, maybe_stage, err_stage) in stage_specs {
            let Some(stage) = maybe_stage else {
                continue;
            };
            match compile_spirv_stage(target, stage, err_stage) {
                Ok(s) => shaders.push(s),
                Err(e) => {
                    for s in shaders {
                        unsafe { gl.delete_shader(s) };
                    }
                    unsafe { gl.delete_program(program) };
                    return Err(e);
                }
            }
        }
        for &s in &shaders {
            unsafe { gl.attach_shader(program, s) };
        }
        unsafe { gl.link_program(program) };
        for s in shaders {
            unsafe { gl.delete_shader(s) };
        }
        let linked_ok = unsafe { gl.get_program_link_status(program) };
        let msg = unsafe { gl.get_program_info_log(program) };
        if !linked_ok {
            unsafe { gl.delete_program(program) };
            return Err(crate::PipelineError::Linkage(
                wgt::ShaderStages::VERTEX_FRAGMENT,
                msg,
            ));
        }

        let mut sampler_map = [None; super::MAX_TEXTURE_SLOTS];
        for &(tg, tb, sg, sb) in &native.gl_sampler_pairs {
            if let (Some(ts), Some(ss)) = (
                layout
                    .group_infos
                    .get(tg as usize)
                    .and_then(|g| g.as_ref())
                    .and_then(|g| g.binding_to_slot.get(tb as usize))
                    .copied()
                    .filter(|&s| s != !0),
                layout
                    .group_infos
                    .get(sg as usize)
                    .and_then(|g| g.as_ref())
                    .and_then(|g| g.binding_to_slot.get(sb as usize))
                    .copied()
                    .filter(|&s| s != !0),
            ) {
                if (ts as usize) < sampler_map.len() {
                    sampler_map[ts as usize] = Some(ss);
                }
            }
        }

        let inner = Arc::new(super::PipelineInner {
            program,
            sampler_map,
            first_instance_location: None,
            immediates_descs: ArrayVec::new(),
            clip_distance_count: 0,
            cached: false,
        });

        let (vertex_buffers, vertex_attributes) = {
            let mut buffers = Vec::new();
            let mut attributes = Vec::new();
            for (index, vb_layout) in vertex_buffers.iter().enumerate() {
                let vb_desc = if let Some(vb_layout) = vb_layout {
                    for vat in vb_layout.attributes.iter() {
                        let format_desc = conv::describe_vertex_format(vat.format);
                        attributes.push(super::AttributeDesc {
                            location: vat.shader_location,
                            offset: vat.offset as u32,
                            buffer_index: index as u32,
                            format_desc,
                        });
                    }
                    Some(super::VertexBufferDesc {
                        step: vb_layout.step_mode,
                        stride: vb_layout.array_stride as u32,
                    })
                } else {
                    None
                };
                buffers.push(vb_desc);
            }
            (buffers.into_boxed_slice(), attributes.into_boxed_slice())
        };

        let color_targets = {
            let mut targets = Vec::new();
            for ct in desc.color_targets.iter().filter_map(|at| at.as_ref()) {
                targets.push(super::ColorTargetDesc {
                    mask: ct.write_mask,
                    blend: ct.blend.as_ref().map(conv::map_blend),
                });
            }
            targets.into_boxed_slice()
        };

        self.counters.render_pipelines.add(1);

        Ok(alloc::boxed::Box::new(super::RenderPipeline {
            inner,
            primitive: desc.primitive,
            vertex_buffers,
            vertex_attributes,
            color_targets,
            depth: desc.depth_stencil.as_ref().map(|ds| super::DepthState {
                function: conv::map_compare_func(ds.depth_compare.unwrap_or_default()),
                mask: ds.depth_write_enabled.unwrap_or_default(),
            }),
            depth_bias: desc
                .depth_stencil
                .as_ref()
                .map(|ds| ds.bias)
                .unwrap_or_default(),
            stencil: desc
                .depth_stencil
                .as_ref()
                .map(|ds| conv::map_stencil(&ds.stencil)),
            alpha_to_coverage_enabled: desc.multisample.alpha_to_coverage_enabled,
            patch_control_points: native.patch_control_points,
        }))
    }
}

impl crate::Device for super::Device {
    type A = super::Api;

    unsafe fn create_buffer(
        &self,
        desc: &crate::BufferDescriptor,
    ) -> Result<super::Buffer, crate::DeviceError> {
        let target = if desc.usage.contains(wgt::BufferUses::INDEX) {
            glow::ELEMENT_ARRAY_BUFFER
        } else {
            glow::ARRAY_BUFFER
        };

        let emulate_map = self
            .shared
            .workarounds
            .contains(super::Workarounds::EMULATE_BUFFER_MAP)
            || !self
                .shared
                .private_caps
                .contains(PrivateCapabilities::BUFFER_ALLOCATION);

        if emulate_map && desc.usage.intersects(wgt::BufferUses::MAP_WRITE) {
            return Ok(super::Buffer {
                raw: None,
                target,
                size: desc.size,
                map_flags: 0,
                map_state: Arc::new(MaybeMutex::new(super::BufferMapState {
                    mapped: false,
                    data: Some(vec![0; desc.size as usize]),
                    offset_of_current_mapping: 0,
                })),
                drop_guard: None,
            });
        }

        let gl = &self.shared.context.lock();

        let target = if desc.usage.contains(wgt::BufferUses::INDEX) {
            glow::ELEMENT_ARRAY_BUFFER
        } else {
            glow::ARRAY_BUFFER
        };

        let is_host_visible = desc
            .usage
            .intersects(wgt::BufferUses::MAP_READ | wgt::BufferUses::MAP_WRITE);
        let is_coherent = desc
            .memory_flags
            .contains(crate::MemoryFlags::PREFER_COHERENT);

        let mut map_flags = 0;
        if desc.usage.contains(wgt::BufferUses::MAP_READ) {
            map_flags |= glow::MAP_READ_BIT;
        }
        if desc.usage.contains(wgt::BufferUses::MAP_WRITE) {
            map_flags |= glow::MAP_WRITE_BIT;
        }

        let raw = Some(unsafe { gl.create_buffer() }.map_err(|_| crate::DeviceError::OutOfMemory)?);
        unsafe { gl.bind_buffer(target, raw) };
        let raw_size = desc
            .size
            .try_into()
            .map_err(|_| crate::DeviceError::OutOfMemory)?;

        if self
            .shared
            .private_caps
            .contains(PrivateCapabilities::BUFFER_ALLOCATION)
        {
            if is_host_visible {
                map_flags |= glow::MAP_PERSISTENT_BIT;
                if is_coherent {
                    map_flags |= glow::MAP_COHERENT_BIT;
                }
            }
            // TODO: may also be required for other calls involving `buffer_sub_data_u8_slice` (e.g. copy buffer to buffer and clear buffer)
            if desc.usage.intersects(wgt::BufferUses::QUERY_RESOLVE) {
                map_flags |= glow::DYNAMIC_STORAGE_BIT;
            }
            unsafe { gl.buffer_storage(target, raw_size, None, map_flags) };
        } else {
            assert!(!is_coherent);
            let usage = if is_host_visible {
                if desc.usage.contains(wgt::BufferUses::MAP_READ) {
                    glow::STREAM_READ
                } else {
                    glow::DYNAMIC_DRAW
                }
            } else {
                // Even if the usage doesn't contain SRC_READ, we update it internally at least once
                // Some vendors take usage very literally and STATIC_DRAW will freeze us with an empty buffer
                // https://github.com/gfx-rs/wgpu/issues/3371
                glow::DYNAMIC_DRAW
            };
            unsafe { gl.buffer_data_size(target, raw_size, usage) };
        }

        unsafe { gl.bind_buffer(target, None) };

        if !is_coherent && desc.usage.contains(wgt::BufferUses::MAP_WRITE) {
            map_flags |= glow::MAP_FLUSH_EXPLICIT_BIT;
        }
        //TODO: do we need `glow::MAP_UNSYNCHRONIZED_BIT`?

        #[cfg(native)]
        if let Some(label) = desc.label {
            if self
                .shared
                .private_caps
                .contains(PrivateCapabilities::DEBUG_FNS)
            {
                let name = raw.map_or(0, |buf| buf.0.get());
                unsafe { gl.object_label(glow::BUFFER, name, Some(label)) };
            }
        }

        let data = if emulate_map && desc.usage.contains(wgt::BufferUses::MAP_READ) {
            Some(vec![0; desc.size as usize])
        } else {
            None
        };

        self.counters.buffers.add(1);

        Ok(super::Buffer {
            raw,
            target,
            size: desc.size,
            map_flags,
            map_state: Arc::new(MaybeMutex::new(super::BufferMapState {
                mapped: false,
                data,
                offset_of_current_mapping: 0,
            })),
            drop_guard: None,
        })
    }

    unsafe fn destroy_buffer(&self, buffer: super::Buffer) {
        if buffer.drop_guard.is_none() {
            if let Some(raw) = buffer.raw {
                let gl = &self.shared.context.lock();
                unsafe { gl.delete_buffer(raw) };
            }
        }

        // For clarity, we explicitly drop the drop guard. Although this has no real semantic effect as the
        // end of the scope will drop the drop guard since this function takes ownership of the buffer.
        drop(buffer.drop_guard);

        self.counters.buffers.sub(1);
    }

    unsafe fn add_raw_buffer(&self, _buffer: &super::Buffer) {
        self.counters.buffers.add(1);
    }

    unsafe fn map_buffer(
        &self,
        buffer: &super::Buffer,
        range: crate::MemoryRange,
    ) -> Result<crate::BufferMapping, crate::DeviceError> {
        let is_coherent = buffer.map_flags & glow::MAP_COHERENT_BIT != 0;
        let ptr = match buffer.raw {
            None => {
                let mut map_state = lock(&buffer.map_state);
                let vec = map_state.data.as_mut().unwrap();
                let slice = &mut vec.as_mut_slice()[range.start as usize..range.end as usize];
                slice.as_mut_ptr()
            }
            Some(raw) => {
                let gl = &self.shared.context.lock();
                unsafe { gl.bind_buffer(buffer.target, Some(raw)) };
                let mut map_state = lock(&buffer.map_state);
                let ptr = if let Some(map_read_allocation) = map_state.data.as_mut() {
                    let slice = map_read_allocation.as_mut_slice();
                    unsafe { self.shared.get_buffer_sub_data(gl, buffer.target, 0, slice) };
                    slice.as_mut_ptr()
                } else {
                    map_state.offset_of_current_mapping = range.start;
                    // glMapBufferRange throws an error if length is 0.
                    // We want to allow mapping 0-sized buffer slices, so perform a workaround
                    // if the range length is 0. The resulting pointer must never be dereferenced.
                    let range_start: i32 = range
                        .start
                        .try_into()
                        .expect("Buffer range invalid for GLES");
                    let range_length: i32 = (range.end - range.start)
                        .try_into()
                        .expect("Buffer range invalid for GLES");
                    if range_length != 0 {
                        map_state.mapped = true;
                        unsafe {
                            gl.map_buffer_range(
                                buffer.target,
                                range_start,
                                range_length,
                                buffer.map_flags,
                            )
                        }
                    } else {
                        ptr::dangling_mut()
                    }
                };
                unsafe { gl.bind_buffer(buffer.target, None) };
                ptr
            }
        };
        Ok(crate::BufferMapping {
            ptr: ptr::NonNull::new(ptr).ok_or(crate::DeviceError::Lost)?,
            is_coherent,
        })
    }
    unsafe fn unmap_buffer(&self, buffer: &super::Buffer) {
        let gl = &self.shared.context.lock();
        let mut map_state = lock(&buffer.map_state);
        if core::mem::replace(&mut map_state.mapped, false) {
            if let Some(raw) = buffer.raw {
                if map_state.data.is_none() {
                    unsafe { gl.bind_buffer(buffer.target, Some(raw)) };
                    unsafe { gl.unmap_buffer(buffer.target) };
                    unsafe { gl.bind_buffer(buffer.target, None) };
                    map_state.offset_of_current_mapping = 0;
                }
            }
        }
    }
    unsafe fn flush_mapped_ranges<I>(&self, buffer: &super::Buffer, ranges: I)
    where
        I: Iterator<Item = crate::MemoryRange>,
    {
        let gl = &self.shared.context.lock();
        let map_state = lock(&buffer.map_state);
        if map_state.mapped {
            if let Some(raw) = buffer.raw {
                if map_state.data.is_none() {
                    unsafe { gl.bind_buffer(buffer.target, Some(raw)) };
                    for range in ranges {
                        let offset_of_current_mapping = map_state.offset_of_current_mapping;
                        unsafe {
                            gl.flush_mapped_buffer_range(
                                buffer.target,
                                (range.start - offset_of_current_mapping) as i32,
                                (range.end - range.start) as i32,
                            )
                        };
                    }
                }
            }
        }
    }
    unsafe fn invalidate_mapped_ranges<I>(&self, _buffer: &super::Buffer, _ranges: I) {
        //TODO: do we need to do anything?
    }

    unsafe fn create_texture(
        &self,
        desc: &crate::TextureDescriptor,
    ) -> Result<super::Texture, crate::DeviceError> {
        let gl = &self.shared.context.lock();

        let render_usage = wgt::TextureUses::COLOR_TARGET
            | wgt::TextureUses::DEPTH_STENCIL_WRITE
            | wgt::TextureUses::DEPTH_STENCIL_READ
            | wgt::TextureUses::TRANSIENT;
        let format_desc = self.shared.describe_texture_format(desc.format);

        // Unbound: a texture with view formats is a texture (views of renderbuffers do not exist).
        let inner = if render_usage.contains(desc.usage)
            && desc.dimension == wgt::TextureDimension::D2
            && desc.size.depth_or_array_layers == 1
            && desc.view_formats.is_empty()
        {
            let raw = unsafe { gl.create_renderbuffer().unwrap() };
            unsafe { gl.bind_renderbuffer(glow::RENDERBUFFER, Some(raw)) };
            if desc.sample_count > 1 {
                unsafe {
                    gl.renderbuffer_storage_multisample(
                        glow::RENDERBUFFER,
                        desc.sample_count as i32,
                        format_desc.internal,
                        desc.size.width as i32,
                        desc.size.height as i32,
                    )
                };
            } else {
                unsafe {
                    gl.renderbuffer_storage(
                        glow::RENDERBUFFER,
                        format_desc.internal,
                        desc.size.width as i32,
                        desc.size.height as i32,
                    )
                };
            }

            #[cfg(native)]
            if let Some(label) = desc.label {
                if self
                    .shared
                    .private_caps
                    .contains(PrivateCapabilities::DEBUG_FNS)
                {
                    let name = raw.0.get();
                    unsafe { gl.object_label(glow::RENDERBUFFER, name, Some(label)) };
                }
            }

            unsafe { gl.bind_renderbuffer(glow::RENDERBUFFER, None) };
            super::TextureInner::Renderbuffer { raw }
        } else {
            let raw = unsafe { gl.create_texture().unwrap() };
            #[cfg(native)]
            self.shared.invalidate_texture_params(raw.0.get());
            let target = super::Texture::get_info_from_desc(desc);

            unsafe { gl.bind_texture(target, Some(raw)) };
            //Note: this has to be done before defining the storage!
            match desc.format.sample_type(None, Some(self.shared.features)) {
                // Unbound: multisampled textures have no filtering state.
                _ if target == glow::TEXTURE_2D_MULTISAMPLE => {}
                Some(
                    wgt::TextureSampleType::Float { filterable: false }
                    | wgt::TextureSampleType::Uint
                    | wgt::TextureSampleType::Sint,
                ) => {
                    // reset default filtering mode
                    unsafe {
                        gl.tex_parameter_i32(target, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32)
                    };
                    unsafe {
                        gl.tex_parameter_i32(target, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32)
                    };
                }
                _ => {}
            }

            if conv::is_layered_target(target) {
                unsafe {
                    if self
                        .shared
                        .private_caps
                        .contains(PrivateCapabilities::TEXTURE_STORAGE)
                    {
                        gl.tex_storage_3d(
                            target,
                            desc.mip_level_count as i32,
                            format_desc.internal,
                            desc.size.width as i32,
                            desc.size.height as i32,
                            desc.size.depth_or_array_layers as i32,
                        )
                    } else if target == glow::TEXTURE_3D {
                        let mut width = desc.size.width;
                        let mut height = desc.size.height;
                        let mut depth = desc.size.depth_or_array_layers;
                        for i in 0..desc.mip_level_count {
                            gl.tex_image_3d(
                                target,
                                i as i32,
                                format_desc.internal as i32,
                                width as i32,
                                height as i32,
                                depth as i32,
                                0,
                                format_desc.external,
                                format_desc.data_type,
                                glow::PixelUnpackData::Slice(None),
                            );
                            width = max(1, width / 2);
                            height = max(1, height / 2);
                            depth = max(1, depth / 2);
                        }
                    } else {
                        let mut width = desc.size.width;
                        let mut height = desc.size.height;
                        for i in 0..desc.mip_level_count {
                            gl.tex_image_3d(
                                target,
                                i as i32,
                                format_desc.internal as i32,
                                width as i32,
                                height as i32,
                                desc.size.depth_or_array_layers as i32,
                                0,
                                format_desc.external,
                                format_desc.data_type,
                                glow::PixelUnpackData::Slice(None),
                            );
                            width = max(1, width / 2);
                            height = max(1, height / 2);
                        }
                    }
                };
            } else if desc.sample_count > 1 {
                unsafe {
                    gl.tex_storage_2d_multisample(
                        target,
                        desc.sample_count as i32,
                        format_desc.internal,
                        desc.size.width as i32,
                        desc.size.height as i32,
                        true,
                    )
                };
            } else {
                unsafe {
                    if self
                        .shared
                        .private_caps
                        .contains(PrivateCapabilities::TEXTURE_STORAGE)
                    {
                        gl.tex_storage_2d(
                            target,
                            desc.mip_level_count as i32,
                            format_desc.internal,
                            desc.size.width as i32,
                            desc.size.height as i32,
                        )
                    } else if target == glow::TEXTURE_CUBE_MAP {
                        let mut width = desc.size.width;
                        let mut height = desc.size.height;
                        for i in 0..desc.mip_level_count {
                            for face in [
                                glow::TEXTURE_CUBE_MAP_POSITIVE_X,
                                glow::TEXTURE_CUBE_MAP_NEGATIVE_X,
                                glow::TEXTURE_CUBE_MAP_POSITIVE_Y,
                                glow::TEXTURE_CUBE_MAP_NEGATIVE_Y,
                                glow::TEXTURE_CUBE_MAP_POSITIVE_Z,
                                glow::TEXTURE_CUBE_MAP_NEGATIVE_Z,
                            ] {
                                gl.tex_image_2d(
                                    face,
                                    i as i32,
                                    format_desc.internal as i32,
                                    width as i32,
                                    height as i32,
                                    0,
                                    format_desc.external,
                                    format_desc.data_type,
                                    glow::PixelUnpackData::Slice(None),
                                );
                            }
                            width = max(1, width / 2);
                            height = max(1, height / 2);
                        }
                    } else {
                        let mut width = desc.size.width;
                        let mut height = desc.size.height;
                        for i in 0..desc.mip_level_count {
                            gl.tex_image_2d(
                                target,
                                i as i32,
                                format_desc.internal as i32,
                                width as i32,
                                height as i32,
                                0,
                                format_desc.external,
                                format_desc.data_type,
                                glow::PixelUnpackData::Slice(None),
                            );
                            width = max(1, width / 2);
                            height = max(1, height / 2);
                        }
                    }
                };
            }

            #[cfg(native)]
            if let Some(label) = desc.label {
                if self
                    .shared
                    .private_caps
                    .contains(PrivateCapabilities::DEBUG_FNS)
                {
                    let name = raw.0.get();
                    unsafe { gl.object_label(glow::TEXTURE, name, Some(label)) };
                }
            }

            unsafe { gl.bind_texture(target, None) };
            super::TextureInner::Texture { raw, target }
        };

        self.counters.textures.add(1);

        Ok(super::Texture {
            inner,
            drop_guard: None,
            mip_level_count: desc.mip_level_count,
            array_layer_count: desc.array_layer_count(),
            format: desc.format,
            format_desc,
            copy_size: desc.copy_extent(),
        })
    }

    unsafe fn destroy_texture(&self, texture: super::Texture) {
        if texture.drop_guard.is_none() {
            let gl = &self.shared.context.lock();
            match texture.inner {
                super::TextureInner::Renderbuffer { raw, .. } => {
                    unsafe { gl.delete_renderbuffer(raw) };
                }
                super::TextureInner::DefaultRenderbuffer => {}
                super::TextureInner::Texture { raw, .. } => {
                    #[cfg(native)]
                    self.shared.invalidate_texture_params(raw.0.get());
                    unsafe { gl.delete_texture(raw) };
                }
                #[cfg(webgl)]
                super::TextureInner::ExternalFramebuffer { .. } => {}
                #[cfg(native)]
                super::TextureInner::ExternalNativeFramebuffer { .. } => {}
            }
        }

        // For clarity, we explicitly drop the drop guard. Although this has no real semantic effect as the
        // end of the scope will drop the drop guard since this function takes ownership of the texture.
        drop(texture.drop_guard);

        self.counters.textures.sub(1);
    }

    unsafe fn add_raw_texture(&self, _texture: &super::Texture) {
        self.counters.textures.add(1);
    }

    unsafe fn create_texture_view(
        &self,
        texture: &super::Texture,
        desc: &crate::TextureViewDescriptor,
    ) -> Result<super::TextureView, crate::DeviceError> {
        self.counters.texture_views.add(1);
        let mip_levels = desc.range.mip_range(texture.mip_level_count);
        let array_layers = desc.range.layer_range(texture.array_layer_count);
        // Unbound: a view of another format, dimension, level or layer range is a texture of its
        // own (`glTextureView`) where the context has them; its levels and layers count from 0.
        if let (Some(texture_view), super::TextureInner::Texture { raw, target }) =
            (self.shared.texture_view, &texture.inner)
        {
            let multisampled = matches!(
                *target,
                glow::TEXTURE_2D_MULTISAMPLE | glow::TEXTURE_2D_MULTISAMPLE_ARRAY
            );
            let view_target = match (desc.dimension, multisampled) {
                (wgt::TextureViewDimension::D1 | wgt::TextureViewDimension::D2, true) => {
                    glow::TEXTURE_2D_MULTISAMPLE
                }
                (wgt::TextureViewDimension::D2Array, true) => glow::TEXTURE_2D_MULTISAMPLE_ARRAY,
                (wgt::TextureViewDimension::D1 | wgt::TextureViewDimension::D2, false) => {
                    glow::TEXTURE_2D
                }
                (wgt::TextureViewDimension::D2Array, false) => glow::TEXTURE_2D_ARRAY,
                (wgt::TextureViewDimension::Cube, _) => glow::TEXTURE_CUBE_MAP,
                (wgt::TextureViewDimension::CubeArray, _) => glow::TEXTURE_CUBE_MAP_ARRAY,
                (wgt::TextureViewDimension::D3, _) => glow::TEXTURE_3D,
            };
            let whole = mip_levels == (0..texture.mip_level_count)
                && array_layers == (0..texture.array_layer_count);
            // Depth and stencil views keep the texture's format (their aspect is chosen when
            // bound).
            let format = if texture.format.is_depth_stencil_format() {
                texture.format
            } else {
                desc.format
            };
            let swizzled = desc.swizzle != crate::TextureViewSwizzle::Identity;
            let distinct = format != texture.format || view_target != *target || !whole || swizzled;
            // A 3D texture has no views of another dimension (its slices are attached by layer).
            if distinct && (*target != glow::TEXTURE_3D || view_target == glow::TEXTURE_3D) {
                let gl = &self.shared.context.lock();
                let view = unsafe { gl.create_texture() }.map_err(|_| crate::DeviceError::Lost)?;
                #[cfg(native)]
                self.shared.invalidate_texture_params(view.0.get());
                unsafe {
                    texture_view(
                        view.0.get(),
                        view_target,
                        raw.0.get(),
                        self.shared.describe_texture_format(format).internal,
                        mip_levels.start,
                        mip_levels.len() as u32,
                        array_layers.start,
                        array_layers.len() as u32,
                    )
                };
                if desc.swizzle == crate::TextureViewSwizzle::AlphaFromRed {
                    unsafe {
                        gl.bind_texture(view_target, Some(view));
                        gl.tex_parameter_i32(
                            view_target,
                            glow::TEXTURE_SWIZZLE_R,
                            glow::ZERO as i32,
                        );
                        gl.tex_parameter_i32(
                            view_target,
                            glow::TEXTURE_SWIZZLE_G,
                            glow::ZERO as i32,
                        );
                        gl.tex_parameter_i32(
                            view_target,
                            glow::TEXTURE_SWIZZLE_B,
                            glow::ZERO as i32,
                        );
                        gl.tex_parameter_i32(
                            view_target,
                            glow::TEXTURE_SWIZZLE_A,
                            glow::RED as i32,
                        );
                        gl.bind_texture(view_target, None);
                    }
                }
                #[cfg(native)]
                if let Some(label) = desc.label {
                    if self
                        .shared
                        .private_caps
                        .contains(PrivateCapabilities::DEBUG_FNS)
                    {
                        unsafe { gl.object_label(glow::TEXTURE, view.0.get(), Some(label)) };
                    }
                }
                return Ok(super::TextureView {
                    inner: super::TextureInner::Texture {
                        raw: view,
                        target: view_target,
                    },
                    aspects: crate::FormatAspects::new(texture.format, desc.range.aspect),
                    mip_levels: 0..mip_levels.len() as u32,
                    array_layers: 0..array_layers.len() as u32,
                    format: desc.format,
                    owned: true,
                });
            }
        }
        if desc.swizzle != crate::TextureViewSwizzle::Identity {
            return Err(crate::DeviceError::Unexpected);
        }
        Ok(super::TextureView {
            //TODO: use `conv::map_view_dimension(desc.dimension)`?
            inner: texture.inner.clone(),
            aspects: crate::FormatAspects::new(texture.format, desc.range.aspect),
            mip_levels,
            array_layers,
            format: texture.format,
            owned: false,
        })
    }

    unsafe fn destroy_texture_view(&self, view: super::TextureView) {
        if let (true, super::TextureInner::Texture { raw, .. }) = (view.owned, view.inner) {
            #[cfg(native)]
            self.shared.invalidate_texture_params(raw.0.get());
            let gl = &self.shared.context.lock();
            unsafe { gl.delete_texture(raw) };
        }
        self.counters.texture_views.sub(1);
    }

    unsafe fn create_sampler(
        &self,
        desc: &crate::SamplerDescriptor,
    ) -> Result<super::Sampler, crate::DeviceError> {
        let gl = &self.shared.context.lock();

        let raw = unsafe { gl.create_sampler().unwrap() };

        let (min, mag) =
            conv::map_filter_modes(desc.min_filter, desc.mag_filter, desc.mipmap_filter);
        let address_mode = |axis: usize| {
            if desc.mirror_clamp[axis] {
                glow::MIRROR_CLAMP_TO_EDGE
            } else {
                conv::map_address_mode(desc.address_modes[axis])
            }
        };

        unsafe { gl.sampler_parameter_i32(raw, glow::TEXTURE_MIN_FILTER, min as i32) };
        unsafe { gl.sampler_parameter_i32(raw, glow::TEXTURE_MAG_FILTER, mag as i32) };

        unsafe { gl.sampler_parameter_i32(raw, glow::TEXTURE_WRAP_S, address_mode(0) as i32) };
        unsafe { gl.sampler_parameter_i32(raw, glow::TEXTURE_WRAP_T, address_mode(1) as i32) };
        unsafe { gl.sampler_parameter_i32(raw, glow::TEXTURE_WRAP_R, address_mode(2) as i32) };

        if let Some(border_color) = desc.border_color {
            let border = match border_color {
                wgt::SamplerBorderColor::TransparentBlack | wgt::SamplerBorderColor::Zero => {
                    [0.0; 4]
                }
                wgt::SamplerBorderColor::OpaqueBlack => [0.0, 0.0, 0.0, 1.0],
                wgt::SamplerBorderColor::OpaqueWhite => [1.0; 4],
            };
            unsafe { gl.sampler_parameter_f32_slice(raw, glow::TEXTURE_BORDER_COLOR, &border) };
        }

        unsafe { gl.sampler_parameter_f32(raw, glow::TEXTURE_MIN_LOD, desc.lod_clamp.start) };
        unsafe { gl.sampler_parameter_f32(raw, glow::TEXTURE_MAX_LOD, desc.lod_clamp.end) };

        // If clamp is not 1, we know anisotropy is supported up to 16x
        if desc.anisotropy_clamp != 1 {
            unsafe {
                gl.sampler_parameter_i32(
                    raw,
                    glow::TEXTURE_MAX_ANISOTROPY,
                    desc.anisotropy_clamp as i32,
                )
            };
        }

        // Unbound: the native LOD bias, validated by Core against `sampler_lod_bias_limit`.
        if desc.lod_bias != 0.0 {
            unsafe { gl.sampler_parameter_f32(raw, glow::TEXTURE_LOD_BIAS, desc.lod_bias) };
        }

        if let Some(compare) = desc.compare {
            unsafe {
                gl.sampler_parameter_i32(
                    raw,
                    glow::TEXTURE_COMPARE_MODE,
                    glow::COMPARE_REF_TO_TEXTURE as i32,
                )
            };
            unsafe {
                gl.sampler_parameter_i32(
                    raw,
                    glow::TEXTURE_COMPARE_FUNC,
                    conv::map_compare_func(compare) as i32,
                )
            };
        }

        #[cfg(native)]
        if let Some(label) = desc.label {
            if self
                .shared
                .private_caps
                .contains(PrivateCapabilities::DEBUG_FNS)
            {
                let name = raw.0.get();
                unsafe { gl.object_label(glow::SAMPLER, name, Some(label)) };
            }
        }

        self.counters.samplers.add(1);

        Ok(super::Sampler { raw })
    }

    unsafe fn destroy_sampler(&self, sampler: super::Sampler) {
        let gl = &self.shared.context.lock();
        unsafe { gl.delete_sampler(sampler.raw) };
        self.counters.samplers.sub(1);
    }

    unsafe fn create_command_encoder(
        &self,
        _desc: &crate::CommandEncoderDescriptor<super::Queue>,
    ) -> Result<super::CommandEncoder, crate::DeviceError> {
        self.counters.command_encoders.add(1);

        Ok(super::CommandEncoder {
            cmd_buffer: super::CommandBuffer::default(),
            state: Default::default(),
            private_caps: self.shared.private_caps,
            counters: Arc::clone(&self.counters),
        })
    }

    unsafe fn create_bind_group_layout(
        &self,
        desc: &crate::BindGroupLayoutDescriptor,
    ) -> Result<super::BindGroupLayout, crate::DeviceError> {
        self.counters.bind_group_layouts.add(1);
        Ok(super::BindGroupLayout {
            entries: Arc::from(desc.entries),
        })
    }

    unsafe fn destroy_bind_group_layout(&self, _bg_layout: super::BindGroupLayout) {
        self.counters.bind_group_layouts.sub(1);
    }

    unsafe fn create_pipeline_layout(
        &self,
        desc: &crate::PipelineLayoutDescriptor<super::BindGroupLayout>,
    ) -> Result<super::PipelineLayout, crate::DeviceError> {
        use naga::back::glsl;

        let mut group_infos = Vec::with_capacity(desc.bind_group_layouts.len());
        let mut num_samplers = 0u8;
        let mut num_textures = 0u8;
        let mut num_images = 0u8;
        let mut num_uniform_buffers = 0u8;
        let mut num_storage_buffers = 0u8;

        let mut writer_flags = glsl::WriterFlags::ADJUST_COORDINATE_SPACE;
        writer_flags.set(
            glsl::WriterFlags::TEXTURE_SHADOW_LOD,
            self.shared
                .private_caps
                .contains(PrivateCapabilities::SHADER_TEXTURE_SHADOW_LOD),
        );
        writer_flags.set(
            glsl::WriterFlags::DRAW_PARAMETERS,
            self.shared
                .private_caps
                .contains(PrivateCapabilities::FULLY_FEATURED_INSTANCING),
        );
        // We always force point size to be written and it will be ignored by the driver if it's not a point list primitive.
        // https://github.com/gfx-rs/wgpu/pull/3440/files#r1095726950
        writer_flags.set(glsl::WriterFlags::FORCE_POINT_SIZE, true);
        let mut binding_map = glsl::BindingMap::default();

        for (group_index, bg_layout) in desc.bind_group_layouts.iter().enumerate() {
            let Some(bg_layout) = bg_layout else {
                group_infos.push(None);
                continue;
            };

            // create a vector with the size enough to hold all the bindings, filled with `!0`
            let mut binding_to_slot = vec![
                !0;
                bg_layout
                    .entries
                    .iter()
                    .map(|b| b.binding)
                    .max()
                    .map_or(0, |idx| idx as usize + 1)
            ]
            .into_boxed_slice();

            for entry in bg_layout.entries.iter() {
                let counter = match entry.ty {
                    wgt::BindingType::Sampler { .. } => &mut num_samplers,
                    wgt::BindingType::Texture { .. } => &mut num_textures,
                    wgt::BindingType::StorageTexture { .. } => &mut num_images,
                    wgt::BindingType::Buffer {
                        ty: wgt::BufferBindingType::Uniform,
                        ..
                    } => &mut num_uniform_buffers,
                    wgt::BindingType::Buffer {
                        ty: wgt::BufferBindingType::Storage { .. },
                        ..
                    } => &mut num_storage_buffers,
                    wgt::BindingType::AccelerationStructure { .. } => unimplemented!(),
                    wgt::BindingType::ExternalTexture => unimplemented!(),
                };

                binding_to_slot[entry.binding as usize] = *counter;
                let br = naga::ResourceBinding {
                    group: group_index as u32,
                    binding: entry.binding,
                };
                binding_map.insert(br, *counter);
                *counter += entry.count.map_or(1, |c| c.get() as u8);
            }

            group_infos.push(Some(super::BindGroupLayoutInfo {
                entries: Arc::clone(&bg_layout.entries),
                binding_to_slot,
            }));
        }

        self.counters.pipeline_layouts.add(1);

        Ok(super::PipelineLayout {
            group_infos: group_infos.into_boxed_slice(),
            naga_options: glsl::Options {
                version: self.shared.shading_language_version,
                writer_flags,
                binding_map,
                zero_initialize_workgroup_memory: true,
            },
        })
    }

    unsafe fn destroy_pipeline_layout(&self, _pipeline_layout: super::PipelineLayout) {
        self.counters.pipeline_layouts.sub(1);
    }

    unsafe fn create_bind_group(
        &self,
        desc: &crate::BindGroupDescriptor<
            super::BindGroupLayout,
            super::Buffer,
            super::Sampler,
            super::TextureView,
            super::AccelerationStructure,
        >,
    ) -> Result<super::BindGroup, crate::DeviceError> {
        let mut contents = Vec::new();

        let layout_and_entry_iter = desc.entries.iter().map(|entry| {
            let layout = desc
                .layout
                .entries
                .iter()
                .find(|layout_entry| layout_entry.binding == entry.binding)
                .expect("internal error: no layout entry found with binding slot");
            (entry, layout)
        });
        for (entry, layout) in layout_and_entry_iter {
            let binding = match layout.ty {
                wgt::BindingType::Buffer { .. } => {
                    let bb = &desc.buffers[entry.resource_index as usize];
                    super::RawBinding::Buffer {
                        raw: bb.buffer.raw.unwrap(),
                        offset: bb.offset as i32,
                        size: match bb.size {
                            Some(s) => s.get() as i32,
                            None => (bb.buffer.size - bb.offset) as i32,
                        },
                    }
                }
                wgt::BindingType::Sampler { .. } => {
                    let sampler = desc.samplers[entry.resource_index as usize];
                    super::RawBinding::Sampler(sampler.raw)
                }
                wgt::BindingType::Texture {
                    view_dimension,
                    multisampled,
                    ..
                } => {
                    let view = desc.textures[entry.resource_index as usize].view;
                    if view.array_layers.start != 0 {
                        log::error!("Unable to create a sampled texture binding for non-zero array layer.\n{}",
                            "This is an implementation problem of wgpu-hal/gles backend.")
                    }
                    let (raw, target) = view.inner.as_native();

                    super::Texture::log_failing_target_heuristics(
                        view_dimension,
                        multisampled,
                        target,
                    );

                    super::RawBinding::Texture {
                        raw,
                        target,
                        aspects: view.aspects,
                        mip_levels: view.mip_levels.clone(),
                    }
                }
                wgt::BindingType::StorageTexture {
                    access,
                    format,
                    view_dimension,
                } => {
                    let view = desc.textures[entry.resource_index as usize].view;
                    let format_desc = self.shared.describe_texture_format(format);
                    let (raw, _target) = view.inner.as_native();
                    super::RawBinding::Image(super::ImageBinding {
                        raw,
                        mip_level: view.mip_levels.start,
                        array_layer: match view_dimension {
                            wgt::TextureViewDimension::D2Array
                            | wgt::TextureViewDimension::CubeArray => None,
                            _ => Some(view.array_layers.start),
                        },
                        access: conv::map_storage_access(access),
                        format: format_desc.internal,
                    })
                }
                wgt::BindingType::AccelerationStructure { .. } => unimplemented!(),
                wgt::BindingType::ExternalTexture => unimplemented!(),
            };
            contents.push(binding);
        }

        self.counters.bind_groups.add(1);

        Ok(super::BindGroup {
            contents: contents.into_boxed_slice(),
        })
    }

    unsafe fn destroy_bind_group(&self, _group: super::BindGroup) {
        self.counters.bind_groups.sub(1);
    }

    unsafe fn create_shader_module(
        &self,
        desc: &crate::ShaderModuleDescriptor,
        shader: crate::ShaderInput,
    ) -> Result<super::ShaderModule, crate::ShaderError> {
        self.counters.shader_modules.add(1);

        Ok(super::ShaderModule {
            source: match shader {
                crate::ShaderInput::Naga(naga) => super::ShaderModuleSource::Naga(naga),
                crate::ShaderInput::Glsl { shader, .. } => {
                    if let Some((source, meta)) = super::parse_pretranslated_glsl(shader) {
                        super::ShaderModuleSource::PretranslatedGlsl { source, meta }
                    } else {
                        super::ShaderModuleSource::Passthrough {
                            source: shader.to_owned(),
                        }
                    }
                }
                crate::ShaderInput::SpirV(_)
                | crate::ShaderInput::MetalLib { .. }
                | crate::ShaderInput::Msl { .. }
                | crate::ShaderInput::Dxil { .. }
                | crate::ShaderInput::Hlsl { .. } => {
                    unreachable!()
                }
            },
            label: desc.label.map(|str| str.to_string()),
            id: self.shared.next_shader_id.fetch_add(1, Ordering::Relaxed),
        })
    }

    unsafe fn destroy_shader_module(&self, _module: super::ShaderModule) {
        self.counters.shader_modules.sub(1);
    }

    unsafe fn create_render_pipeline(
        &self,
        desc: &crate::RenderPipelineDescriptor<
            super::PipelineLayout,
            super::ShaderModule,
            super::PipelineCache,
        >,
    ) -> Result<super::RenderPipeline, crate::PipelineError> {
        let (vertex_stage, vertex_buffers) = match &desc.vertex_processor {
            crate::VertexProcessor::Standard {
                vertex_buffers,
                ref vertex_stage,
            } => (vertex_stage, vertex_buffers),
            crate::VertexProcessor::Mesh { .. } => unreachable!(),
        };
        let gl = &self.shared.context.lock();
        let mut shaders = ArrayVec::new();
        shaders.push((naga::ShaderStage::Vertex, vertex_stage));
        if let Some(ref fs) = desc.fragment_stage {
            shaders.push((naga::ShaderStage::Fragment, fs));
        }
        let inner = unsafe {
            self.create_pipeline(gl, shaders, desc.layout, desc.label, desc.multiview_mask)
        }?;

        let (vertex_buffers, vertex_attributes) = {
            let mut buffers = Vec::new();
            let mut attributes = Vec::new();
            for (index, vb_layout) in vertex_buffers.iter().enumerate() {
                let vb_desc = if let Some(vb_layout) = vb_layout {
                    for vat in vb_layout.attributes.iter() {
                        let format_desc = conv::describe_vertex_format(vat.format);
                        attributes.push(super::AttributeDesc {
                            location: vat.shader_location,
                            offset: vat.offset as u32,
                            buffer_index: index as u32,
                            format_desc,
                        });
                    }
                    Some(super::VertexBufferDesc {
                        step: vb_layout.step_mode,
                        stride: vb_layout.array_stride as u32,
                    })
                } else {
                    None
                };
                buffers.push(vb_desc);
            }
            (buffers.into_boxed_slice(), attributes.into_boxed_slice())
        };

        let color_targets = {
            let mut targets = Vec::new();
            for ct in desc.color_targets.iter().filter_map(|at| at.as_ref()) {
                targets.push(super::ColorTargetDesc {
                    mask: ct.write_mask,
                    blend: ct.blend.as_ref().map(conv::map_blend),
                });
            }
            //Note: if any of the states are different, and `INDEPENDENT_BLEND` flag
            // is not exposed, then this pipeline will not bind correctly.
            targets.into_boxed_slice()
        };

        self.counters.render_pipelines.add(1);

        Ok(super::RenderPipeline {
            inner,
            primitive: desc.primitive,
            vertex_buffers,
            vertex_attributes,
            color_targets,
            depth: desc.depth_stencil.as_ref().map(|ds| super::DepthState {
                function: conv::map_compare_func(ds.depth_compare.unwrap_or_default()),
                mask: ds.depth_write_enabled.unwrap_or_default(),
            }),
            depth_bias: desc
                .depth_stencil
                .as_ref()
                .map(|ds| ds.bias)
                .unwrap_or_default(),
            stencil: desc
                .depth_stencil
                .as_ref()
                .map(|ds| conv::map_stencil(&ds.stencil)),
            alpha_to_coverage_enabled: desc.multisample.alpha_to_coverage_enabled,
            patch_control_points: 0,
        })
    }

    unsafe fn destroy_render_pipeline(&self, pipeline: super::RenderPipeline) {
        // If the pipeline only has 2 strong references remaining, they're `pipeline` and `program_cache`
        // (or 1 strong reference for uncached native SPIR-V pipelines).
        if pipeline.inner.cached && Arc::strong_count(&pipeline.inner) == 2 {
            let gl = &self.shared.context.lock();
            let mut program_cache = self.shared.program_cache.lock();
            program_cache.retain(|_, v| match *v {
                Ok(ref p) => p.program != pipeline.inner.program,
                Err(_) => false,
            });
            unsafe { gl.delete_program(pipeline.inner.program) };
        } else if !pipeline.inner.cached && Arc::strong_count(&pipeline.inner) == 1 {
            let gl = &self.shared.context.lock();
            unsafe { gl.delete_program(pipeline.inner.program) };
        }

        self.counters.render_pipelines.sub(1);
    }

    unsafe fn create_compute_pipeline(
        &self,
        desc: &crate::ComputePipelineDescriptor<
            super::PipelineLayout,
            super::ShaderModule,
            super::PipelineCache,
        >,
    ) -> Result<super::ComputePipeline, crate::PipelineError> {
        let gl = &self.shared.context.lock();
        let mut shaders = ArrayVec::new();
        shaders.push((naga::ShaderStage::Compute, &desc.stage));
        let inner = unsafe { self.create_pipeline(gl, shaders, desc.layout, desc.label, None) }?;

        self.counters.compute_pipelines.add(1);

        Ok(super::ComputePipeline { inner })
    }

    unsafe fn destroy_compute_pipeline(&self, pipeline: super::ComputePipeline) {
        // If the pipeline only has 2 strong references remaining, they're `pipeline` and `program_cache``
        // This is safe to assume as long as:
        // - `ComputePipeline` can't be cloned
        // - The only place that we can get a new reference is during `program_cache.lock()`
        if Arc::strong_count(&pipeline.inner) == 2 {
            let gl = &self.shared.context.lock();
            let mut program_cache = self.shared.program_cache.lock();
            program_cache.retain(|_, v| match *v {
                Ok(ref p) => p.program != pipeline.inner.program,
                Err(_) => false,
            });
            unsafe { gl.delete_program(pipeline.inner.program) };
        }

        self.counters.compute_pipelines.sub(1);
    }

    unsafe fn create_ray_tracing_pipeline(
        &self,
        _desc: &crate::RayTracingPipelineDescriptor<
            super::PipelineLayout,
            super::ShaderModule,
            super::PipelineCache,
        >,
    ) -> Result<super::RayTracingPipeline, crate::PipelineError> {
        unimplemented!("Ray tracing is unsupported on GL")
    }

    unsafe fn destroy_ray_tracing_pipeline(&self, _pipeline: super::RayTracingPipeline) {
        unimplemented!("Ray tracing is unsupported on GL")
    }

    unsafe fn get_raytracing_pipeline_group_data(
        &self,
        _pipeline: &super::RayTracingPipeline,
        _groups: core::ops::Range<u32>,
    ) -> Result<Vec<u8>, crate::DeviceError> {
        unimplemented!("Ray tracing is unsupported on GL")
    }

    unsafe fn create_pipeline_cache(
        &self,
        _: &crate::PipelineCacheDescriptor<'_>,
    ) -> Result<super::PipelineCache, crate::PipelineCacheError> {
        // Even though the cache doesn't do anything, we still return something here
        // as the least bad option
        Ok(super::PipelineCache)
    }
    unsafe fn destroy_pipeline_cache(&self, _: super::PipelineCache) {}

    #[cfg_attr(target_arch = "wasm32", allow(unused))]
    unsafe fn create_query_set(
        &self,
        desc: &wgt::QuerySetDescriptor<crate::Label>,
    ) -> Result<super::QuerySet, crate::DeviceError> {
        let gl = &self.shared.context.lock();

        let mut queries = Vec::with_capacity(desc.count as usize);
        for _ in 0..desc.count {
            let query =
                unsafe { gl.create_query() }.map_err(|_| crate::DeviceError::OutOfMemory)?;

            // We aren't really able to, in general, label queries.
            //
            // We could take a timestamp here to "initialize" the query,
            // but that's a bit of a hack, and we don't want to insert
            // random timestamps into the command stream of we don't have to.

            queries.push(query);
        }

        self.counters.query_sets.add(1);

        Ok(super::QuerySet {
            queries: queries.into_boxed_slice(),
            target: match desc.ty {
                wgt::QueryType::Occlusion => glow::ANY_SAMPLES_PASSED_CONSERVATIVE,
                wgt::QueryType::Timestamp => glow::TIMESTAMP,
                _ => unimplemented!(),
            },
        })
    }

    unsafe fn destroy_query_set(&self, set: super::QuerySet) {
        let gl = &self.shared.context.lock();
        for &query in set.queries.iter() {
            unsafe { gl.delete_query(query) };
        }
        self.counters.query_sets.sub(1);
    }

    unsafe fn create_fence(&self) -> Result<super::Fence, crate::DeviceError> {
        self.counters.fences.add(1);
        Ok(super::Fence::new(&self.shared.options))
    }

    unsafe fn destroy_fence(&self, fence: super::Fence) {
        let gl = &self.shared.context.lock();
        fence.destroy(gl);
        self.counters.fences.sub(1);
    }

    unsafe fn get_fence_value(
        &self,
        fence: &super::Fence,
    ) -> Result<crate::FenceValue, crate::DeviceError> {
        #[cfg_attr(target_arch = "wasm32", allow(clippy::needless_borrow))]
        Ok(fence.get_latest(&self.shared.context.lock()))
    }
    unsafe fn wait(
        &self,
        fence: &super::Fence,
        wait_value: crate::FenceValue,
        timeout: Option<core::time::Duration>,
    ) -> Result<bool, crate::DeviceError> {
        if fence.satisfied(wait_value) {
            return Ok(true);
        }

        let gl = &self.shared.context.lock();
        // MAX_CLIENT_WAIT_TIMEOUT_WEBGL is:
        // - 1s in Gecko https://searchfox.org/mozilla-central/rev/754074e05178e017ef6c3d8e30428ffa8f1b794d/dom/canvas/WebGLTypes.h#1386
        // - 0 in WebKit https://github.com/WebKit/WebKit/blob/4ef90d4672ca50267c0971b85db403d9684508ea/Source/WebCore/html/canvas/WebGL2RenderingContext.cpp#L110
        // - 0 in Chromium https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/modules/webgl/webgl2_rendering_context_base.cc;l=112;drc=a3cb0ac4c71ec04abfeaed199e5d63230eca2551
        let timeout_ns = if cfg!(any(webgl, Emscripten)) {
            0
        } else {
            timeout
                .map(|t| t.as_nanos().min(u32::MAX as u128) as u32)
                .unwrap_or(u32::MAX)
        };
        fence.wait(gl, wait_value, timeout_ns)
    }

    unsafe fn start_graphics_debugger_capture(&self) -> bool {
        #[cfg(all(native, feature = "renderdoc"))]
        return unsafe {
            self.render_doc
                .start_frame_capture(self.shared.context.raw_context(), ptr::null_mut())
        };
        #[allow(unreachable_code)]
        false
    }
    unsafe fn stop_graphics_debugger_capture(&self) {
        #[cfg(all(native, feature = "renderdoc"))]
        unsafe {
            self.render_doc
                .end_frame_capture(ptr::null_mut(), ptr::null_mut())
        }
    }
    unsafe fn create_acceleration_structure(
        &self,
        _desc: &crate::AccelerationStructureDescriptor,
    ) -> Result<super::AccelerationStructure, crate::DeviceError> {
        unimplemented!()
    }
    unsafe fn get_acceleration_structure_build_sizes<'a>(
        &self,
        _desc: &crate::GetAccelerationStructureBuildSizesDescriptor<'a, super::Buffer>,
    ) -> crate::AccelerationStructureBuildSizes {
        unimplemented!()
    }
    unsafe fn get_acceleration_structure_device_address(
        &self,
        _acceleration_structure: &super::AccelerationStructure,
    ) -> wgt::BufferAddress {
        unimplemented!()
    }
    unsafe fn destroy_acceleration_structure(
        &self,
        _acceleration_structure: super::AccelerationStructure,
    ) {
    }

    fn tlas_instance_to_bytes(&self, _instance: TlasInstance) -> Vec<u8> {
        unimplemented!()
    }

    fn get_internal_counters(&self) -> wgt::HalCounters {
        self.counters.as_ref().clone()
    }

    fn check_if_oom(&self) -> Result<(), crate::DeviceError> {
        Ok(())
    }
}

#[cfg(send_sync)]
unsafe impl Sync for super::Device {}
#[cfg(send_sync)]
unsafe impl Send for super::Device {}
