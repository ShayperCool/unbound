use super::*;

#[test]
fn copy_into_shadow_checked_guards_bounds_and_overflow() {
    let mut shadow = [0u8; 16];
    assert!(copy_into_shadow_checked(&mut shadow, 4, &[1, 2, 3, 4]));
    assert_eq!(&shadow[4..8], &[1, 2, 3, 4]);

    // Out-of-bounds end leaves shadow untouched and does not panic.
    assert!(!copy_into_shadow_checked(&mut shadow, 14, &[9, 9, 9, 9]));
    assert_eq!(&shadow[14..16], &[0, 0]);

    // Offset past end and arithmetic overflow do not panic.
    assert!(!copy_into_shadow_checked(&mut shadow, 64, &[7, 7]));
    assert!(!copy_into_shadow_checked(&mut shadow, u64::MAX, &[7, 7]));
    assert!(!copy_into_shadow_checked(
        &mut shadow,
        usize::MAX as u64,
        &[7, 7]
    ));
}

/// The engine's stencil bits (a deferred G-buffer pass's) are set with no test beside the
/// kept bits of the pass's own reference, whatever its test, operation and write mask
/// (tests/projects/builtinfx `deferredStencil.*`: 0xC0 over a Standard object; 0xC2 for
/// Ref 2, 0xC1 for Ref 1 Equal Keep and Ref 1 IncrSat, 0xC8 for Ref 8 WriteMask 0, 0xC0 for
/// Ref 16 and Ref 32).
#[test]
fn engine_stencil_bits_join_the_passes_own() {
    let engine = commands::StateOverride {
        mask: commands::state_mask::ENGINE_STENCIL,
        blend: [0; 7],
        cull: 0,
        offset_units: 0,
        offset_factor: 0.0,
        conservative: false,
        zwrite: false,
        ztest: 0,
        stencil_enabled: false,
        stencil_ref: 0xC0,
        stencil_read_mask: 0x0F,
        stencil_write_mask: 0,
        stencil: [0; 8],
    };
    let mut plain = crate::materials::RenderState::default();
    assert_eq!(apply_override(&mut plain, 0, &engine), 0xC0);
    let s = plain.stencil.expect("the engine's stencil");
    assert_eq!(
        (s.comp, s.pass, s.fail, s.zfail, s.write_mask),
        (8, 2, 0, 0, 0xff)
    );
    let declared = |comp, pass, write_mask| crate::materials::RenderState {
        stencil: Some(crate::materials::StencilState {
            comp,
            pass,
            fail: 0,
            zfail: 0,
            read_mask: 0xff,
            write_mask,
            back: [comp, pass, 0, 0],
        }),
        ..Default::default()
    };
    // Equal with Keep, IncrSat, a zero write mask: the reference's kept bits all the same.
    for (state, reference, drawn) in [
        (declared(3, 0, 0xff), 1, 0xC1),
        (declared(8, 3, 0xff), 1, 0xC1),
        (declared(8, 2, 0), 8, 0xC8),
        (declared(8, 2, 0xff), 16, 0xC0),
        (declared(8, 2, 0xff), 32, 0xC0),
        // An idle block (Always, Keep: no stencil state) keeps its reference too.
        (crate::materials::RenderState::default(), 8, 0xC8),
    ] {
        let mut state = state;
        assert_eq!(apply_override(&mut state, reference, &engine), drawn);
        let s = state.stencil.expect("the engine's stencil");
        assert_eq!((s.comp, s.pass, s.write_mask, s.back[0]), (8, 2, 0xff, 8));
    }
}

/// A packed clear rounds to the channels' bits on a device whose clears round, on Vulkan at a
/// texture's first level only, on Metal at every level (each color by its own packing);
/// elsewhere it stays for the packing to truncate (tests/projects/samplerstates
/// `Packed.*.clear`, `.mip.clear`,
/// `.mrt.clear`, Vulkan and OpenGL Core Editors).
#[test]
fn packed_clears_round_at_the_levels_where_the_device_rounds() {
    use unbound_compat::GraphicsDevice;
    let vulkan = DeviceConventions::of(GraphicsDevice::Vulkan);
    let gl = DeviceConventions::of(GraphicsDevice::OpenGLCore);
    let color = [0.25, 0.5, 0.3, 0.7];
    // 0.5 of 31 rounds to 16 (132/255), of 63 to 32 (130/255); alpha 1 of 1555 rounds to 1.
    assert_eq!(
        packed_clear(vulkan, owned::PACKED_5551, 0, color),
        [66.0 / 255.0, 132.0 / 255.0, 74.0 / 255.0, 1.0]
    );
    assert_eq!(
        packed_clear(vulkan, owned::PACKED_565, 0, color)[1],
        130.0 / 255.0
    );
    assert_eq!(packed_clear(vulkan, owned::PACKED_565, 1, color), color);
    assert_eq!(packed_clear(gl, owned::PACKED_565, 0, color), color);
    assert_eq!(packed_clear(vulkan, 0, 0, color), color);
    // Metal rounds each channel to its nearest level, 4-4-4-4 included (0.7 at half
    // precision is 11 of 15), kept as that level's nearest byte (`metal.jsonl` Packed.*.clear).
    let metal = DeviceConventions::of(GraphicsDevice::Metal);
    let rounded = [68.0 / 255.0, 136.0 / 255.0, 85.0 / 255.0, 187.0 / 255.0];
    assert_eq!(packed_clear(metal, owned::PACKED_4444, 0, color), rounded);
    // A further level rounds there too (`Packed.*.mip.clear`), unlike Vulkan's: 0.25, 0.5,
    // 0.3 read 8/31, 16/31, 9/31 in a 1-5-5-5 target (66, 132, 74 as bytes).
    assert_eq!(packed_clear(metal, owned::PACKED_4444, 1, color), rounded);
    assert_eq!(
        packed_clear(metal, owned::PACKED_5551, 1, color),
        [66.0 / 255.0, 132.0 / 255.0, 74.0 / 255.0, 1.0]
    );
}

#[test]
fn a_renderers_color_of_the_vertices_multiplies_them_as_bytes() {
    let color = [0.657, -0.1, 1.25, 0.5];
    assert_eq!(
        vertex_tint(commands::DrawTint::Vertices, color),
        [168.0 / 255.0, 0.0, 1.0, 128.0 / 255.0]
    );
    // 0.7 * 255 is 178.5 in single precision: rounded up.
    assert_eq!(
        vertex_tint(commands::DrawTint::Vertices, [0.7, f32::NAN, 0.0, 1.0]),
        [179.0 / 255.0, 0.0, 0.0, 1.0]
    );
    assert_eq!(vertex_tint(commands::DrawTint::None, color), color);
    assert_eq!(vertex_tint(commands::DrawTint::Constant, color), [1.0; 4]);
}

#[test]
fn raw_copies_keep_borrowed_storage_boundaries() {
    use wgpu::TextureFormat as F;
    assert!(raw_copy_compatible(F::Bgra8Unorm, F::Bgra8Unorm, true));
    assert!(raw_copy_compatible(
        F::Bgra8UnormSrgb,
        F::Bgra8UnormSrgb,
        true
    ));
    assert!(raw_copy_compatible(F::Rgb9e5Ufloat, F::Rgb9e5Ufloat, true));
    assert!(!raw_copy_compatible(F::Bgra8Unorm, F::Rgba8Unorm, true));
    assert!(!raw_copy_compatible(F::Rgba8Unorm, F::Bgra8Unorm, true));
    assert!(!raw_copy_compatible(F::Bgra8Unorm, F::Bgra8UnormSrgb, true));
    assert!(!raw_copy_compatible(F::Bgra8UnormSrgb, F::Bgra8Unorm, true));
    assert!(!raw_copy_compatible(F::Rgb9e5Ufloat, F::Rgba32Float, true));
    assert!(raw_copy_compatible(F::Rgba8Unorm, F::Rgba8UnormSrgb, true));
    assert!(raw_copy_compatible(F::Rg16Unorm, F::Rg16Unorm, true));
    assert!(raw_copy_compatible(F::Bgra8Unorm, F::Bgra8UnormSrgb, false));
    assert!(raw_copy_compatible(F::Bgra8UnormSrgb, F::Bgra8Unorm, false));
}

/// A read of a screen no pass has started is transparent black over the part of the rect
/// inside the screen, four bytes or floats per pixel.
#[test]
fn unstarted_screen_reads_transparent_black_within_the_screen() {
    let read = UnityRenderer::unstarted_screen((64, 32), [0, 0, 64, 32], false);
    assert_eq!(read.len(), 64 * 32 * 4);
    assert!(read.iter().all(|&b| b == 0));
    assert_eq!(
        UnityRenderer::unstarted_screen((64, 32), [60, 30, 10, 10], true).len(),
        4 * 2 * 16
    );
    assert!(UnityRenderer::unstarted_screen((64, 32), [70, 0, 4, 4], false).is_empty());
}

/// Copies between R8 storages repack their texels; others (RG8 with RGBA8) do not. The
/// screen's blue-first storage and RGBA8 swap channels only where one end is that screen.
#[test]
fn channel_copies_join_r8_and_rgba8_storages() {
    use wgpu::TextureFormat as F;
    for screen in [false, true] {
        assert_eq!(
            channel_copy_kind(F::Rgba8Unorm, F::R8Unorm, screen),
            Some(CopyKind::ToR8)
        );
        assert_eq!(
            channel_copy_kind(F::R8Unorm, F::Rgba8Unorm, screen),
            Some(CopyKind::ToRgba8)
        );
        assert_eq!(
            channel_copy_kind(F::Rgba8UnormSrgb, F::R8Unorm, screen),
            None
        );
        assert_eq!(
            channel_copy_kind(F::R8Unorm, F::Rgba8UnormSrgb, screen),
            None
        );
        assert_eq!(channel_copy_kind(F::Rg8Unorm, F::Rgba8Unorm, screen), None);
        assert_eq!(channel_copy_kind(F::Rgba8Unorm, F::Rg8Unorm, screen), None);
        assert_eq!(channel_copy_kind(F::R8Unorm, F::Rg8Unorm, screen), None);
        assert_eq!(channel_copy_kind(F::Rgba16Float, F::R8Unorm, screen), None);
        assert_eq!(
            channel_copy_kind(F::Bgra8Unorm, F::R8Unorm, screen),
            screen.then_some(CopyKind::ToR8)
        );
        assert_eq!(
            channel_copy_kind(F::Bgra8UnormSrgb, F::Rgba8Unorm, screen),
            None
        );
    }
    assert_eq!(
        channel_copy_kind(F::Bgra8Unorm, F::Rgba8Unorm, true),
        Some(CopyKind::ToRgba8)
    );
    assert_eq!(
        channel_copy_kind(F::Rgba8Unorm, F::Bgra8Unorm, true),
        Some(CopyKind::ToBgra8)
    );
    assert_eq!(channel_copy_kind(F::Bgra8Unorm, F::Rgba8Unorm, false), None);
    assert_eq!(channel_copy_kind(F::Rgba8Unorm, F::Bgra8Unorm, false), None);
}

#[test]
fn alpha_channel_copies_extract_alpha_into_r8_or_fallback_rgba8() {
    use wgpu::TextureFormat as F;
    assert_eq!(
        alpha_channel_copy_kind(F::Rgba8Unorm, F::R8Unorm),
        Some(CopyKind::AlphaToR8)
    );
    assert_eq!(
        alpha_channel_copy_kind(F::Rgba8UnormSrgb, F::R8Unorm),
        Some(CopyKind::AlphaToR8)
    );
    assert_eq!(
        alpha_channel_copy_kind(F::Rgba8Unorm, F::Rgba8Unorm),
        Some(CopyKind::AlphaToRgba8)
    );
    assert_eq!(alpha_channel_copy_kind(F::R8Unorm, F::R8Unorm), None);
    assert_eq!(alpha_channel_copy_kind(F::Rgba8Unorm, F::Rg8Unorm), None);
}

#[test]
fn packed_copies_preserve_same_format_and_reinterpret_cross_packed_bits() {
    use wgpu::MetalPackedFormat as P;
    use wgpu::TextureFormat as F;
    // Matching declared format between expanded Texture2D and native Metal packed target.
    assert_eq!(
        packed_copy_plan(
            true,
            owned::PACKED_565,
            P::None,
            F::Rgba8Unorm,
            owned::PACKED_565,
            P::B5g6r5Unorm,
            F::Rg8Unorm,
        ),
        Some(PackedCopyPlan::Storage(CopyKind::ToMetalB5g6r5))
    );
    assert_eq!(
        packed_copy_plan(
            true,
            owned::PACKED_565,
            P::B5g6r5Unorm,
            F::Rg8Unorm,
            owned::PACKED_565,
            P::None,
            F::Rgba8Unorm,
        ),
        Some(PackedCopyPlan::Storage(CopyKind::ToRgba8))
    );
    assert_eq!(
        packed_copy_plan(
            true,
            owned::PACKED_4444,
            P::None,
            F::Rgba8Unorm,
            owned::PACKED_4444,
            P::Abgr4Unorm,
            F::Rg8Unorm,
        ),
        Some(PackedCopyPlan::Storage(CopyKind::ToMetalAbgr4))
    );
    assert_eq!(
        packed_copy_plan(
            true,
            owned::PACKED_5551,
            P::None,
            F::Rgba8Unorm,
            owned::PACKED_5551,
            P::A1bgr5Unorm,
            F::Rg8Unorm,
        ),
        Some(PackedCopyPlan::Storage(CopyKind::ToMetalA1bgr5))
    );
    // Differing 16-bit packed formats on Metal copy raw 16-bit packed words without color
    // conversion (e.g. RGBA4444 -> RGB565, ARGB4444 RT -> RGB565 RT, Texture2D -> Texture2D).
    assert_eq!(
        packed_copy_plan(
            true,
            owned::PACKED_4444,
            P::None,
            F::Rgba8Unorm,
            owned::PACKED_565,
            P::B5g6r5Unorm,
            F::Rg8Unorm,
        ),
        Some(PackedCopyPlan::Bits {
            source: owned::PACKED_4444,
            destination: owned::PACKED_565,
            destination_format: F::Rg8Unorm,
            destination_packed: P::B5g6r5Unorm,
        })
    );
    assert_eq!(
        packed_copy_plan(
            true,
            owned::PACKED_4444,
            P::Abgr4Unorm,
            F::Rg8Unorm,
            owned::PACKED_565,
            P::B5g6r5Unorm,
            F::Rg8Unorm,
        ),
        Some(PackedCopyPlan::Bits {
            source: owned::PACKED_4444,
            destination: owned::PACKED_565,
            destination_format: F::Rg8Unorm,
            destination_packed: P::B5g6r5Unorm,
        })
    );
    assert_eq!(
        packed_copy_plan(
            true,
            owned::PACKED_565,
            P::B5g6r5Unorm,
            F::Rg8Unorm,
            owned::PACKED_4444,
            P::None,
            F::Rgba8Unorm,
        ),
        Some(PackedCopyPlan::Bits {
            source: owned::PACKED_565,
            destination: owned::PACKED_4444,
            destination_format: F::Rgba8Unorm,
            destination_packed: P::None,
        })
    );
    // Non-packed 8-bit formats (RGBA32 -> RGB565, RGB565 -> RGBA32) are not silently
    // color-converted.
    assert_eq!(
        packed_copy_plan(
            true,
            0,
            P::None,
            F::Rgba8Unorm,
            owned::PACKED_565,
            P::B5g6r5Unorm,
            F::Rg8Unorm,
        ),
        None
    );
    assert_eq!(
        packed_copy_plan(
            true,
            owned::PACKED_565,
            P::B5g6r5Unorm,
            F::Rg8Unorm,
            0,
            P::None,
            F::Rgba8Unorm,
        ),
        None
    );
    // Non-Metal devices do not run Metal raw-word packed reinterpretation.
    assert_eq!(
        packed_copy_plan(
            false,
            owned::PACKED_4444,
            P::None,
            F::Rgba8Unorm,
            owned::PACKED_565,
            P::None,
            F::Rgba8Unorm,
        ),
        None
    );

    // Every cross-packed pair generates valid WGSL with all placeholders substituted.
    for src in [owned::PACKED_565, owned::PACKED_5551, owned::PACKED_4444] {
        for dst in [owned::PACKED_565, owned::PACKED_5551, owned::PACKED_4444] {
            if src == dst {
                continue;
            }
            let wgsl = UnityRenderer::packed_bits_shader_source(src, dst);
            assert!(
                !wgsl.contains("PACK_EXPR"),
                "unsubstituted placeholder in {wgsl}"
            );
            assert!(wgsl.contains("let word: u32 = "));
            assert!(wgsl.contains("return vec4<f32>("));
        }
    }
}

/// A copy between a B8G8R8A8 texture and a red-first one, where the device stores the first
/// blue first (Metal), trades red and blue between RGBA8 storages, sRGB or not
/// (tests/projects/cmdbuffers metal.jsonl `metal.copy.*`, `tarray.slices`); other storages
/// keep their own rule.
#[test]
fn blue_first_copies_trade_red_and_blue_between_rgba8_storages() {
    use wgpu::TextureFormat as F;
    for (a, b) in [
        (F::Rgba8Unorm, F::Rgba8Unorm),
        (F::Rgba8UnormSrgb, F::Rgba8Unorm),
        (F::Rgba8Unorm, F::Rgba8UnormSrgb),
    ] {
        assert_eq!(swapped_copy_kind(a, b), Some(CopyKind::SwapRedBlue));
    }
    assert_eq!(swapped_copy_kind(F::Rgba8Unorm, F::R8Unorm), None);
    assert_eq!(swapped_copy_kind(F::Rgba16Float, F::Rgba8Unorm), None);
    assert_eq!(swapped_copy_kind(F::Bgra8Unorm, F::Rgba8Unorm), None);
}

/// Where `SV_VertexID` reads the index without the base vertex (Metal, tests/projects/
/// cmdbuffers metal.jsonl `metal.vertexid.*`): a program without vertex inputs drops the
/// base vertex; one with them binds its buffers from it, the same vertices; a negative base
/// vertex or one past the buffers stays.
#[test]
fn direct_draws_bind_from_the_base_vertex_where_ids_leave_it_out() {
    assert_eq!(first_vertex_binding(0, true, 90), (0, 0));
    assert_eq!(first_vertex_binding(9, false, 90), (0, 0));
    assert_eq!(first_vertex_binding(-2, false, 90), (0, 0));
    assert_eq!(first_vertex_binding(9, true, 90), (0, 9));
    assert_eq!(first_vertex_binding(89, true, 90), (0, 89));
    assert_eq!(first_vertex_binding(90, true, 90), (90, 0));
    assert_eq!(first_vertex_binding(-2, true, 90), (-2, 0));
}

/// A grab of the blue-first screen, an RGBA8 target, and each native 16-bit packed target of
/// the same size do not share a texture (copies between differing storages are invalid);
/// alternating between them keeps each. A multisampled target's fetch copy has its own as well.
#[test]
fn grabs_keep_their_source_storage() {
    use wgpu::MetalPackedFormat as P;
    use wgpu::TextureFormat as F;
    let mut slots = GrabSlots::default();
    assert!(!slots.contains(handle::PLAIN_MAX));
    let rgba = slots.handle("_GrabTexture", F::Rgba8Unorm, P::None, 1);
    let bgra = slots.handle("_GrabTexture", F::Bgra8Unorm, P::None, 1);
    let samples = slots.handle("_GrabTexture", F::Rgba8Unorm, P::None, 4);
    let p565 = slots.handle("_GrabTexture", F::Rg8Unorm, P::B5g6r5Unorm, 1);
    let p5551 = slots.handle("_GrabTexture", F::Rg8Unorm, P::A1bgr5Unorm, 1);
    let p4444 = slots.handle("_GrabTexture", F::Rg8Unorm, P::Abgr4Unorm, 1);
    let p565_ms = slots.handle("_GrabTexture", F::Rg8Unorm, P::B5g6r5Unorm, 4);
    let p5551_ms = slots.handle("_GrabTexture", F::Rg8Unorm, P::A1bgr5Unorm, 4);
    let p4444_ms = slots.handle("_GrabTexture", F::Rg8Unorm, P::Abgr4Unorm, 4);
    let all = [
        rgba, bgra, samples, p565, p5551, p4444, p565_ms, p5551_ms, p4444_ms,
    ];
    assert_eq!(
        all.iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        all.len()
    );
    for _ in 0..3 {
        assert_eq!(
            slots.handle("_GrabTexture", F::Rgba8UnormSrgb, P::None, 1),
            rgba
        );
        assert_eq!(
            slots.handle("_GrabTexture", F::Bgra8UnormSrgb, P::None, 1),
            bgra
        );
        assert_eq!(
            slots.handle("_GrabTexture", F::Rgba8UnormSrgb, P::None, 4),
            samples
        );
        assert_eq!(
            slots.handle("_GrabTexture", F::Rg8Unorm, P::B5g6r5Unorm, 1),
            p565
        );
        assert_eq!(
            slots.handle("_GrabTexture", F::Rg8Unorm, P::A1bgr5Unorm, 1),
            p5551
        );
        assert_eq!(
            slots.handle("_GrabTexture", F::Rg8Unorm, P::Abgr4Unorm, 1),
            p4444
        );
        assert_eq!(
            slots.handle("_GrabTexture", F::Rg8Unorm, P::B5g6r5Unorm, 4),
            p565_ms
        );
    }
    // Other storages share the red-first slot (`grab` remakes its texture: `same_storage`).
    assert_eq!(
        slots.handle("_GrabTexture", F::Rgba16Float, P::None, 1),
        rgba
    );
    assert_eq!(
        slots.handle("_GrabTexture", F::Rgba16Float, P::None, 2),
        samples
    );
    let named = slots.handle("_Named", F::Rgba8Unorm, P::None, 1);
    assert!(!all.contains(&named));
    assert!(
        slots.contains(rgba)
            && slots.contains(bgra)
            && slots.contains(p4444)
            && slots.contains(named)
    );
    assert!(!slots.contains(named - 1) && !slots.contains(0));
    assert!(same_storage(F::Bgra8Unorm, F::Bgra8UnormSrgb));
    assert!(same_storage(F::Rgba8UnormSrgb, F::Rgba8Unorm));
    assert!(!same_storage(F::Bgra8Unorm, F::Rgba8Unorm));
    assert!(!same_storage(F::Rgba8Unorm, F::Bgra8UnormSrgb));
    assert!(!same_storage(F::Rgba16Float, F::Rgba8Unorm));
}

#[test]
fn forced_anisotropy_spares_level_zero() {
    // Forced on with the default limits (9..16): 1..9 become 9, above 9 stay, 0 opts out.
    let forced = [2, 9, 16];
    assert_eq!(effective_aniso(forced, 0), 1);
    assert_eq!(effective_aniso(forced, 1), 9);
    assert_eq!(effective_aniso(forced, 12), 12);
    assert_eq!(effective_aniso([2, 9, 10], 16), 10);
    // Per texture: as set, up to the maximum; off: none.
    assert_eq!(effective_aniso([1, 9, 16], 4), 4);
    assert_eq!(effective_aniso([1, 9, 2], 4), 2);
    assert_eq!(effective_aniso([0, 9, 16], 16), 1);
}

fn stand_in(extra: bool) -> DrawInputs {
    DrawInputs {
        vertex_inputs: true,
        indirect: false,
        vertex_bytes: INDEXED_VERTICES * size_of::<resources::Vertex>() as u64,
        extra_bytes: extra.then(|| INDEXED_VERTICES * size_of::<resources::ExtraVertex>() as u64),
    }
}

/// A direct list draw of the 65536-vertex stand-in reads a buffer's 16-bit indices: every
/// index value has its vertex, in both vertex buffers.
#[test]
fn the_stand_in_covers_every_16_bit_index() {
    let index = Some((12, true));
    assert_eq!(INDEXED_VERTICES, u64::from(u16::MAX) + 1);
    assert_eq!(
        external_index_refusal(index, (2, 0, 6), 0, &[stand_in(false)]),
        None
    );
    assert_eq!(
        external_index_refusal(index, (2, 3, 3), 0, &[stand_in(true)]),
        None
    );
    assert_eq!(
        external_index_refusal(index, (2, 0, 6), 0, &[stand_in(false), stand_in(true)]),
        None
    );
}

/// Anything else is refused: a vertex short in either buffer, an indirect draw, a missing
/// buffer or one without index usage, a range past its end.
#[test]
fn uncovered_or_unsafe_index_draws_are_refused() {
    let index = Some((12, true));
    let mut short = stand_in(false);
    short.vertex_bytes -= size_of::<resources::Vertex>() as u64;
    let mut short_extra = stand_in(true);
    short_extra.extra_bytes = short_extra
        .extra_bytes
        .map(|e| e - size_of::<resources::ExtraVertex>() as u64);
    let mut indirect = stand_in(false);
    indirect.indirect = true;
    for draws in [
        vec![short],
        vec![short_extra],
        vec![stand_in(false), indirect],
    ] {
        assert!(external_index_refusal(index, (2, 0, 6), 0, &draws).is_some());
    }
    let covered = [stand_in(false)];
    assert!(external_index_refusal(None, (2, 0, 6), 0, &covered).is_some());
    assert!(external_index_refusal(Some((12, false)), (2, 0, 6), 0, &covered).is_some());
    assert!(external_index_refusal(index, (2, 4, 3), 0, &covered).is_some());
    assert!(external_index_refusal(index, (2, 0, 7), 0, &covered).is_some());
    // A base vertex can move a 16-bit index past the stand-in's vertices.
    assert!(external_index_refusal(index, (2, 0, 6), 1, &covered).is_some());
}

/// A strip's pipeline names the index format of what it reads: a buffer's 16-bit indices, or
/// 32-bit ones (a mesh's, or a buffer's); lists name none.
#[test]
fn strip_pipelines_name_the_index_format_they_read() {
    use resources::Topology;
    assert_eq!(
        strip_index(Topology::LineStrip, true),
        Some(wgpu::IndexFormat::Uint16)
    );
    assert_eq!(
        strip_index(Topology::LineStrip, false),
        Some(wgpu::IndexFormat::Uint32)
    );
    for list in [Topology::Triangles, Topology::Lines, Topology::Points] {
        assert_eq!(strip_index(list, true), None);
        assert_eq!(strip_index(list, false), None);
    }
}

/// A draw whose program reads no vertex inputs binds no vertex buffer: it reads 32-bit
/// indices, indirect counts and base vertices whatever its stand-in holds. 32-bit indices
/// still need the buffer to hold them, and a program reading inputs refuses them.
#[test]
fn draws_without_vertex_inputs_read_any_indices() {
    let index = Some((24, true));
    let mut procedural = stand_in(false);
    procedural.vertex_inputs = false;
    procedural.vertex_bytes = 4;
    let mut indirect = DrawInputs { ..procedural };
    indirect.indirect = true;
    for draws in [vec![procedural], vec![indirect]] {
        for size in [2, 4] {
            for base_vertex in [0, 4, -2] {
                assert_eq!(
                    external_index_refusal(index, (size, 0, 6), base_vertex, &draws),
                    None
                );
            }
        }
    }
    let mut procedural = stand_in(false);
    procedural.vertex_inputs = false;
    assert!(external_index_refusal(index, (4, 1, 6), 0, &[procedural]).is_some());
    assert!(external_index_refusal(index, (4, 0, 6), 0, &[stand_in(false)]).is_some());
}

#[test]
fn texture_and_buffer_group_lookups_match_owned_keys_and_disambiguate_defaults() {
    let mut tex_map: hashbrown::HashMap<TextureGroupKey, u32> = Default::default();
    let slots_white = vec![
        TextureSlotKey {
            raw: 42,
            generation: 7,
            default_tag: default_texture_tag("white"),
        },
        TextureSlotKey {
            raw: 0,
            generation: 0,
            default_tag: default_texture_tag("white"),
        },
    ];
    let slots_bump = vec![
        TextureSlotKey {
            raw: 42,
            generation: 7,
            default_tag: default_texture_tag("white"),
        },
        TextureSlotKey {
            raw: 0,
            generation: 0,
            default_tag: default_texture_tag("bump"),
        },
    ];
    tex_map.insert(
        TextureGroupKey {
            program: 3,
            space: 1,
            slots: slots_white.clone(),
        },
        100,
    );
    tex_map.insert(
        TextureGroupKey {
            program: 3,
            space: 1,
            slots: slots_bump.clone(),
        },
        200,
    );
    assert_eq!(
        tex_map.get(&TextureGroupLookup {
            program: 3,
            space: 1,
            slots: &slots_white,
        }),
        Some(&100)
    );
    assert_eq!(
        tex_map.get(&TextureGroupLookup {
            program: 3,
            space: 1,
            slots: &slots_bump,
        }),
        Some(&200)
    );
    assert_eq!(
        tex_map.get(&TextureGroupLookup {
            program: 3,
            space: 0,
            slots: &slots_white,
        }),
        None
    );
    // Different generation invalidates lookup even for the same raw handle.
    let mut stale = slots_white.clone();
    stale[0].generation = 8;
    assert_eq!(
        tex_map.get(&TextureGroupLookup {
            program: 3,
            space: 1,
            slots: &stale,
        }),
        None
    );

    let mut buf_map: hashbrown::HashMap<BufferGroupKey, u32> = Default::default();
    let buf_slots = vec![
        BufferSlotKey {
            handle: 11,
            counter: false,
            texture: false,
        },
        BufferSlotKey {
            handle: 11,
            counter: true,
            texture: false,
        },
    ];
    buf_map.insert(
        BufferGroupKey {
            program: 9,
            slots: buf_slots.clone(),
        },
        300,
    );
    assert_eq!(
        buf_map.get(&BufferGroupLookup {
            program: 9,
            slots: &buf_slots,
        }),
        Some(&300)
    );
    let mut non_counter = buf_slots.clone();
    non_counter[1].counter = false;
    assert_eq!(
        buf_map.get(&BufferGroupLookup {
            program: 9,
            slots: &non_counter,
        }),
        None
    );

    // Every built-in default texture name maps to a distinct non-zero tag (gray/grey share).
    let distinct = [
        "white",
        "black",
        "unbound-unassigned",
        "gray",
        "linearGray",
        "bump",
        "red",
        "unity_NHxRoughness",
    ];
    let mut tags = std::collections::HashSet::new();
    for name in distinct {
        let tag = default_texture_tag(name);
        assert_ne!(tag, 0);
        assert!(tags.insert(tag), "duplicate tag for {name}");
    }
    assert_eq!(default_texture_tag("gray"), default_texture_tag("grey"));
    assert_eq!(
        default_texture_tag("linearGray"),
        default_texture_tag("linearGrey")
    );
}

#[test]
fn global_tex_slot_tracks_additions_and_in_place_updates() {
    let slot = GlobalTexSlot::default();
    let cam_depth = PropName::intern("_CameraDepthTexture");
    let mut globals: Vec<(PropName, owned::PropertyValue)> = Vec::new();
    let mut index = owned::NameIndex::default();
    index.refresh(&globals);
    assert_eq!(slot.find_handle(&globals, &index, cam_depth), 0);

    globals.push((
        "_Other".into(),
        owned::PropertyValue::Texture {
            handle: 11,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    index.refresh(&globals);
    assert_eq!(slot.find_handle(&globals, &index, cam_depth), 0);

    globals.push((
        cam_depth,
        owned::PropertyValue::Texture {
            handle: 42,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    index.refresh(&globals);
    assert_eq!(slot.find_handle(&globals, &index, cam_depth), 42);

    // In-place update is observed immediately via the cached position.
    globals[1].1 = owned::PropertyValue::Texture {
        handle: 99,
        st: [1.0, 1.0, 0.0, 0.0],
    };
    assert_eq!(slot.find_handle(&globals, &index, cam_depth), 99);

    // Overwriting with a non-texture returns 0.
    globals[1].1 = owned::PropertyValue::Float(1.0);
    assert_eq!(slot.find_handle(&globals, &index, cam_depth), 0);
}

#[test]
fn a_draw_property_of_a_texture_name_hides_the_material_texture_whatever_its_type() {
    let detail = PropName::intern("_DetailTex");
    let other = PropName::intern("_OtherTex");
    let texture = |handle| owned::PropertyValue::Texture {
        handle,
        st: [1.0, 1.0, 0.0, 0.0],
    };
    let material = owned::Material {
        properties: vec![("_DetailTex".into(), texture(5))],
        ..Default::default()
    };
    assert_eq!(layered_texture(&[], &material, detail), 5);
    let float = [(detail, owned::PropertyValue::Float(1.0))];
    assert_eq!(layered_texture(&float, &material, detail), 0);
    let last = [(detail, texture(7)), (detail, texture(9))];
    assert_eq!(layered_texture(&last, &material, detail), 9);
    assert_eq!(layered_texture(&float, &material, other), 0);

    // A stale vector property of the same name on the material itself must not shadow the
    // material's texture, while a draw-level float override still hides it.
    let color = PropName::intern("_Color");
    let mat_with_dup = owned::Material {
        properties: vec![
            (color, owned::PropertyValue::Vector([1.0, 1.0, 1.0, 1.0])),
            (color, texture(42)),
        ],
        ..Default::default()
    };
    assert_eq!(layered_texture(&[], &mat_with_dup, color), 42);
    let draw_float = [(color, owned::PropertyValue::Float(1.0))];
    assert_eq!(layered_texture(&draw_float, &mat_with_dup, color), 0);
}

#[test]
fn scan_draw_properties_summarizes_last_wins_main_tex_and_flags() {
    let empty = scan_draw_properties(&[]);
    assert_eq!(empty.main_tex_override, None);
    assert!(!empty.has_texture_override);
    assert!(!empty.has_buffer_override);
    assert!(!empty.has_mesh_batch_limits);
    assert_eq!(empty.mesh_batch_limits, None);

    let props: Vec<(PropName, owned::PropertyValue)> = vec![
        (
            "_MainTex".into(),
            owned::PropertyValue::Texture {
                handle: 10,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ),
        (
            "_MainTex".into(),
            owned::PropertyValue::Texture {
                handle: 20,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ),
        (
            "unity_DOTSInstanceData".into(),
            owned::PropertyValue::Buffer(7),
        ),
        (
            "<MeshInstanceBatchLimits>".into(),
            owned::PropertyValue::Vector([511.0, 1023.0, 16384.0, 0.0]),
        ),
    ];
    let s = scan_draw_properties(&props);
    assert_eq!(s.main_tex_override, Some(20));
    assert!(s.has_texture_override);
    assert!(s.has_buffer_override);
    assert!(!s.has_other_buffer_override);
    assert_eq!(s.dots_data_buffer, 7);
    assert_eq!(s.dots_indirect_vis_buffer, 0);
    assert!(s.has_mesh_batch_limits);
    assert_eq!(s.mesh_batch_limits, Some([511.0, 1023.0, 16384.0, 0.0]));

    // DOTS indirect visibility buffer is recognized alongside `unity_DOTSInstanceData`, while
    // any non-DOTS buffer override or non-buffer shadowing sets `has_other_buffer_override`.
    let dots_both: Vec<(PropName, owned::PropertyValue)> = vec![
        (
            "unity_DOTSInstanceData".into(),
            owned::PropertyValue::Buffer(7),
        ),
        (
            crate::dots::INDIRECT_VISIBILITY_BUFFER.into(),
            owned::PropertyValue::Buffer(9),
        ),
    ];
    let sd = scan_draw_properties(&dots_both);
    assert!(sd.has_buffer_override);
    assert!(!sd.has_other_buffer_override);
    assert_eq!(sd.dots_data_buffer, 7);
    assert_eq!(sd.dots_indirect_vis_buffer, 9);

    let extra_buf: Vec<(PropName, owned::PropertyValue)> = vec![
        (
            "unity_DOTSInstanceData".into(),
            owned::PropertyValue::Buffer(7),
        ),
        ("_CustomBuf".into(), owned::PropertyValue::Buffer(11)),
    ];
    assert!(scan_draw_properties(&extra_buf).has_other_buffer_override);

    let shadowed_dots: Vec<(PropName, owned::PropertyValue)> = vec![
        (
            "unity_DOTSInstanceData".into(),
            owned::PropertyValue::Buffer(7),
        ),
        (
            "unity_DOTSInstanceData".into(),
            owned::PropertyValue::Float(1.0),
        ),
    ];
    let ss = scan_draw_properties(&shadowed_dots);
    assert!(ss.has_other_buffer_override);
    assert_eq!(ss.dots_data_buffer, 0);

    // Trailing non-texture `_MainTex` masks an earlier texture override.
    let masked: Vec<(PropName, owned::PropertyValue)> = vec![
        (
            "_MainTex".into(),
            owned::PropertyValue::Texture {
                handle: 10,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ),
        ("_MainTex".into(), owned::PropertyValue::Float(1.0)),
    ];
    let sm = scan_draw_properties(&masked);
    assert_eq!(sm.main_tex_override, Some(0));
    assert!(sm.has_texture_override);
}

#[test]
fn effective_direct_instances_keeps_zero_marker_unmultiplied() {
    for mult in [1u32, 2, 3, 5] {
        assert_eq!(effective_direct_instances(0, mult), 1);
        assert_eq!(effective_direct_instances(1, mult), mult);
        assert_eq!(effective_direct_instances(2, mult), 2 * mult);
    }
}

#[test]
fn depth_texture_usage_enables_copies_for_single_sample_only() {
    let single = resources::depth_texture_usage(1);
    assert!(single.contains(wgpu::TextureUsages::COPY_SRC));
    assert!(single.contains(wgpu::TextureUsages::COPY_DST));
    assert!(single.contains(wgpu::TextureUsages::RENDER_ATTACHMENT));
    assert!(single.contains(wgpu::TextureUsages::TEXTURE_BINDING));

    let msaa = resources::depth_texture_usage(4);
    assert!(!msaa.contains(wgpu::TextureUsages::COPY_SRC));
    assert!(!msaa.contains(wgpu::TextureUsages::COPY_DST));
    assert!(msaa.contains(wgpu::TextureUsages::RENDER_ATTACHMENT));
}

fn create_headless_test_renderer() -> Option<UnityRenderer> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let adapter = crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[]));
    let compiled = compiled::CompiledPrograms::new(None);
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    Some(UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        true,
        None,
    ))
}

pub(super) fn test_renderer() -> Option<(UnityRenderer, std::sync::MutexGuard<'static, ()>)> {
    let guard = crate::gpu_test_lock();
    Some((create_headless_test_renderer()?, guard))
}

#[test]
fn batched_mid_frame_executes_and_buffer_writes_submit_once_per_frame() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let initial_submits = renderer.submit_count();

    // Interleave multiple execute() batches, CPU material/sampler updates, buffer creates,
    // repeated WAR/WAW BufferData writes, CopyBuffer, and ReleaseBuffer within one frame.
    let mut b1 = CommandBatch::new();
    b1.push(Command::BeginFrame {
        screen_width: 32,
        screen_height: 32,
        color_space: 1,
        fixed_game_view: false,
    });
    b1.push(Command::CreateBuffer {
        handle: 1,
        size: 16,
        usage: 0,
    });
    b1.push(Command::CreateBuffer {
        handle: 2,
        size: 16,
        usage: 0,
    });
    b1.push(Command::CreateBuffer {
        handle: 3,
        size: 16,
        usage: 0,
    });
    let data1 = b1.push_bytes(&[1, 2, 3, 4, 5, 6, 7, 8]);
    b1.push(Command::BufferData {
        handle: 1,
        offset: 0,
        data: data1,
    });
    b1.push(Command::CopyBuffer {
        source: 1,
        source_offset: 0,
        destination: 2,
        destination_offset: 0,
        size: 8,
    });
    renderer.execute(b1);
    // Mid-frame material and sampler mutations must not trigger a GPU submission.
    renderer.apply(Upload::UpdateMaterial(10, owned::Material::default()));
    renderer.apply(Upload::TextureSampler(99, [1, 0, 0, 0, 1]));
    assert_eq!(
        renderer.submit_count(),
        initial_submits,
        "mid-frame batches and CPU-only uploads should stay deferred until EndFrame"
    );

    // Overwrite buffer 1 AFTER CopyBuffer(1 -> 2), then copy updated buffer 1 into buffer 3.
    let mut b2 = CommandBatch::new();
    let data2 = b2.push_bytes(&[10, 20, 30, 40, 50, 60, 70, 80]);
    b2.push(Command::BufferData {
        handle: 1,
        offset: 0,
        data: data2,
    });
    b2.push(Command::CopyBuffer {
        source: 1,
        source_offset: 0,
        destination: 3,
        destination_offset: 0,
        size: 8,
    });
    b2.push(Command::ReleaseBuffer(1));
    b2.push(Command::EndFrame);
    renderer.execute(b2);

    assert_eq!(
        renderer.submit_count(),
        initial_submits + 1,
        "entire frame with interleaved executes and WAR/WAW BufferData must submit once"
    );

    // Verify strict GPU command ordering: buffer 2 got first write, buffer 3 got second write.
    assert_eq!(
        renderer.read_buffer(2, 0, 8).as_deref(),
        Some(&[1u8, 2, 3, 4, 5, 6, 7, 8][..])
    );
    assert_eq!(
        renderer.read_buffer(3, 0, 8).as_deref(),
        Some(&[10u8, 20, 30, 40, 50, 60, 70, 80][..])
    );
}

#[test]
fn read_buffer_and_signal_fence_flush_deferred_work_automatically() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };

    // Direct non-hazard buffer write with no EndFrame requires zero extra submissions and
    // is visible to synchronous read_buffer.
    let before_write = renderer.submit_count();
    let mut b1 = CommandBatch::new();
    b1.push(Command::CreateBuffer {
        handle: 11,
        size: 16,
        usage: 0,
    });
    b1.push(Command::CreateBuffer {
        handle: 12,
        size: 16,
        usage: 0,
    });
    let data1 = b1.push_bytes(&[0xAA, 0xBB, 0xCC, 0xDD]);
    b1.push(Command::BufferData {
        handle: 11,
        offset: 0,
        data: data1,
    });
    renderer.execute(b1);
    assert_eq!(
        renderer.submit_count(),
        before_write,
        "non-hazard BufferData must go straight through queue.write_buffer without submitting"
    );
    assert_eq!(
        renderer.read_buffer(11, 0, 4).as_deref(),
        Some(&[0xAAu8, 0xBB, 0xCC, 0xDD][..])
    );

    // SignalFence must flush queued ops and in-batch StageCopy hazards ahead of the fence.
    let before_fence = renderer.submit_count();
    let mut b2 = CommandBatch::new();
    b2.push(Command::CopyBuffer {
        source: 11,
        source_offset: 0,
        destination: 12,
        destination_offset: 0,
        size: 4,
    });
    let data2 = b2.push_bytes(&[9, 8, 7, 6]);
    b2.push(Command::BufferData {
        handle: 11,
        offset: 0,
        data: data2,
    });
    b2.push(Command::SignalFence(1));
    renderer.execute(b2);
    assert_eq!(
        renderer.submit_count(),
        before_fence + 1,
        "SignalFence must flush pending ops and in-batch StageCopy ahead of the fence marker"
    );
    assert_eq!(
        renderer.read_buffer(12, 0, 4).as_deref(),
        Some(&[0xAAu8, 0xBB, 0xCC, 0xDD][..]),
        "CopyBuffer must observe pre-hazard buffer contents"
    );
    assert_eq!(
        renderer.read_buffer(11, 0, 4).as_deref(),
        Some(&[9u8, 8, 7, 6][..]),
        "in-batch StageCopy hazard must apply after CopyBuffer"
    );
}

#[test]
fn mesh_upload_hazard_flushes_only_when_referenced() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    use crate::protocol::{SubMeshPacket, Vector3};
    let quad = owned::Mesh {
        positions: vec![
            Vector3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            Vector3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            Vector3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
        ],
        normals: vec![],
        tangents: vec![],
        colors: vec![],
        uv: Default::default(),
        indices: vec![0, 1, 2],
        submeshes: vec![SubMeshPacket {
            index_start: 0,
            index_count: 3,
            base_vertex: 0,
            topology: 0,
        }],
    };
    renderer.apply(Upload::UploadMesh(1, quad.clone()));
    renderer.apply(Upload::UploadMesh(2, quad.clone()));
    renderer.apply(Upload::UpdateMaterial(1, owned::Material::default()));
    renderer.flush_deferred();

    let before = renderer.submit_count();
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: 1,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
        ]
        .into(),
    );
    assert_eq!(renderer.submit_count(), before);

    // Uploading unreferenced mesh 2 must NOT flush the deferred draw of mesh 1.
    renderer.apply(Upload::UploadMesh(2, quad.clone()));
    assert_eq!(renderer.submit_count(), before);

    // Re-uploading referenced mesh 1 without compute/GraphicsBuffer bindings detaches into a
    // fresh/pooled GPU buffer instead of forcing a mid-frame flush; the old buffer is retired
    // until submission completes.
    let old_vertex = renderer.resources.meshes[&1].vertex.clone();
    renderer.apply(Upload::UploadMesh(1, quad.clone()));
    assert_eq!(renderer.submit_count(), before);
    assert_ne!(renderer.resources.meshes[&1].vertex, old_vertex);
    assert!(!renderer.batch.retired_mesh_buffers.is_empty());

    // Control: when a referenced mesh has active compute/GraphicsBuffer bindings, re-uploading
    // MUST still flush before overwriting to preserve compute/draw ordering.
    renderer.resources.mesh_buffer_meshes.insert(1);
    renderer.batch.pending_mesh_handles.insert(1);
    renderer.apply(Upload::UploadMesh(1, quad));
    assert_eq!(renderer.submit_count(), before + 1);
    renderer.resources.mesh_buffer_meshes.clear();
}

#[test]
fn release_texture_flushes_pending_mips_without_panicking() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let rt_mip = |defer_mips| owned::Texture {
        width: 8,
        height: 8,
        layers: 1,
        mip_count: 4,
        render_target: true,
        auto_generate_mips: true,
        defer_mips,
        samples: 1,
        ..Default::default()
    };
    renderer.apply(Upload::UploadTexture(10, rt_mip(false)));
    renderer.apply(Upload::UploadTexture(11, rt_mip(false)));

    // Draw/clear into mipmapped target 10, switch away to 11, then release 10 mid-frame.
    // ReleaseTexture must flush before tearing down `self.mipmaps` levels for target 10.
    let before = renderer.submit_count();
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::SetTarget {
                color: 10,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [1.0, 0.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::GenerateMips { texture: 10 },
            Command::SetTarget {
                color: 11,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
        ]
        .into(),
    );
    assert_eq!(renderer.submit_count(), before);

    renderer.apply(Upload::ReleaseTexture(10));
    assert_eq!(
        renderer.submit_count(),
        before + 1,
        "ReleaseTexture must flush pending Op::Mips / auto_mips referencing handle 10"
    );
    renderer.execute(vec![Command::EndFrame].into());
}

#[test]
fn cross_batch_deferred_mips_flushes_on_upload_or_release() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let rt_deferred = owned::Texture {
        width: 8,
        height: 8,
        layers: 1,
        mip_count: 4,
        render_target: true,
        auto_generate_mips: true,
        defer_mips: true,
        samples: 1,
        ..Default::default()
    };
    renderer.apply(Upload::UploadTexture(20, rt_deferred.clone()));
    renderer.apply(Upload::UploadTexture(21, rt_deferred.clone()));

    // Batch 1 renders into deferred-mip target 20 and flushes via SignalFence, clearing
    // `pending_texture_handles` while `pending_mips` still retains target 20's storage.
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::SetTarget {
                color: 20,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.0, 1.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::SignalFence(1),
        ]
        .into(),
    );

    // Batch 2 switches to 21 and clears it, draining 20's `Op::Mips` into `deferred_passes`.
    let before = renderer.submit_count();
    renderer.execute(
        vec![
            Command::SetTarget {
                color: 21,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.0, 0.0, 1.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
        ]
        .into(),
    );
    assert_eq!(renderer.submit_count(), before);

    // Releasing 20 must see its storage in `pending_texture_storage` and flush first.
    renderer.apply(Upload::ReleaseTexture(20));
    assert_eq!(
        renderer.submit_count(),
        before + 1,
        "ReleaseTexture must flush cross-batch Op::Mips drained from pending_mips"
    );
    renderer.execute(vec![Command::EndFrame].into());
}

#[test]
fn begin_frame_coalesces_deferred_offscreen_work_and_preserves_depth_copy() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let depth_rt = owned::Texture {
        width: 8,
        height: 8,
        layers: 1,
        mip_count: 1,
        format: 5,
        render_target: true,
        depth_bits: 24,
        samples: 1,
        ..Default::default()
    };
    renderer.apply(Upload::UploadTexture(30, depth_rt));
    assert!(renderer.fill_depth_copy(30));

    let before = renderer.submit_count();
    // Offscreen batch without EndFrame writes into depth-only target 30.
    renderer.execute(
        vec![
            Command::SetTarget {
                color: 30,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::DEPTH,
                color: [0.0; 4],
                depth: 0.5,
                stencil: 0,
            },
        ]
        .into(),
    );
    assert_eq!(renderer.submit_count(), before);

    // Next frame's BeginFrame coalesces the prior offscreen batch and its depth copy into the
    // new frame's single CommandEncoder/submission instead of splitting the queue.
    renderer.execute(
        vec![Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 1,
            fixed_game_view: false,
        }]
        .into(),
    );
    assert_eq!(
        renderer.submit_count(),
        before,
        "BeginFrame must keep prior offscreen work deferred for the new frame's submission"
    );
    assert!(renderer.targets.depth_target.is_none());
    assert!(
        renderer
            .resources
            .textures
            .get(&30)
            .is_some_and(|t| t.depth_copy_dirty),
        "BeginFrame must preserve depth_copy_dirty across frames until a reader samples texture 30"
    );
    assert!(
        !renderer
            .batch
            .deferred_passes
            .iter()
            .any(|op| matches!(op, Op::DepthCopy(_))),
        "BeginFrame must not eagerly enqueue an unused DepthCopy when nothing has read texture 30"
    );

    renderer.execute(vec![Command::EndFrame].into());
    assert_eq!(
        renderer.submit_count(),
        before + 1,
        "EndFrame must submit the coalesced offscreen work and new frame in one submission"
    );

    // Control: when an unended prior frame already touched the screen, BeginFrame MUST flush
    // it so two screen frames are never merged into one submission.
    let before_screen_flush = renderer.submit_count();
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [1.0, 0.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
        ]
        .into(),
    );
    assert_eq!(renderer.submit_count(), before_screen_flush);
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::EndFrame,
        ]
        .into(),
    );
    assert_eq!(
        renderer.submit_count(),
        before_screen_flush + 2,
        "an unended screen frame must still flush on the next BeginFrame"
    );
}

#[test]
fn async_buffer_readback_preserves_order_wait_and_buffer_reuse() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let hub = renderer.readback_hub();
    let before = renderer.submit_count();
    let mut b1 = CommandBatch::new();
    b1.push(Command::CreateBuffer {
        handle: 101,
        size: 16,
        usage: 0,
    });
    let init_data: Vec<u8> = (1u8..=16).collect();
    let data1 = b1.push_bytes(&init_data);
    b1.push(Command::BufferData {
        handle: 101,
        offset: 0,
        data: data1,
    });
    renderer.execute(b1);

    // Enqueue readback 1 before overwriting and releasing buffer 101.
    let id1 = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Buffer {
        id: id1,
        handle: 101,
        offset: 4,
        size: 8,
    });
    assert_eq!(
        renderer.submit_count(),
        before,
        "async buffer readback must batch into deferred_passes without forcing a submit"
    );
    assert!(matches!(
        hub.try_take(id1),
        crate::protocol::AsyncReadbackPoll::Pending
    ));

    // Overwrite buffer 101 (must stage-copy AFTER readback 1), enqueue readback 2, then release.
    let mut b2 = CommandBatch::new();
    let overwrite_data: Vec<u8> = (100u8..=115).collect();
    let data2 = b2.push_bytes(&overwrite_data);
    b2.push(Command::BufferData {
        handle: 101,
        offset: 0,
        data: data2,
    });
    renderer.execute(b2);
    let id2 = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Buffer {
        id: id2,
        handle: 101,
        offset: 0,
        size: 4,
    });
    renderer.execute(vec![Command::ReleaseBuffer(101), Command::EndFrame].into());
    assert_eq!(
        renderer.submit_count(),
        before + 1,
        "both async readbacks and the intervening overwrite must submit in one frame encoder"
    );

    let data1 = hub.wait(id1, || renderer.flush_deferred());
    let data2 = hub.wait(id2, || renderer.flush_deferred());
    assert_eq!(data1.as_deref(), Some(&[5u8, 6, 7, 8, 9, 10, 11, 12][..]));
    assert_eq!(data2.as_deref(), Some(&[100u8, 101, 102, 103][..]));
    let pooled_after_first_wave = hub.pooled_count();
    assert!(
        pooled_after_first_wave >= 1,
        "completed async readback staging buffers must be recycled into the pool"
    );

    // Reuse a pooled staging buffer via non-blocking poll + try_take.
    let mut b3 = CommandBatch::new();
    b3.push(Command::CreateBuffer {
        handle: 102,
        size: 16,
        usage: 0,
    });
    let data3 = b3.push_bytes(&[0xDE, 0xAD, 0xBE, 0xEF]);
    b3.push(Command::BufferData {
        handle: 102,
        offset: 0,
        data: data3,
    });
    renderer.execute(b3);
    let id3 = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Buffer {
        id: id3,
        handle: 102,
        offset: 0,
        size: 4,
    });
    renderer.execute(vec![Command::EndFrame].into());
    let mut polled = None;
    for _ in 0..2000 {
        hub.poll_nonblocking();
        match hub.try_take(id3) {
            crate::protocol::AsyncReadbackPoll::Ready(bytes) => {
                polled = Some(bytes);
                break;
            }
            crate::protocol::AsyncReadbackPoll::Pending => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            crate::protocol::AsyncReadbackPoll::Error => {
                panic!("unexpected async readback error");
            }
        }
    }
    assert_eq!(polled.as_deref(), Some(&[0xDEu8, 0xAD, 0xBE, 0xEF][..]));
    assert_eq!(
        hub.pooled_count(),
        pooled_after_first_wave,
        "third readback must reuse a pooled staging buffer without growing the pool"
    );
    assert_eq!(hub.in_flight_count(), 0);
}

#[test]
fn async_readback_handles_invalid_handles_same_frame_wait_and_cancel() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let hub = renderer.readback_hub();

    // Invalid buffer & texture handles resolve to Error cleanly without hanging.
    let bad_buf = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Buffer {
        id: bad_buf,
        handle: 9999,
        offset: 0,
        size: 4,
    });
    assert!(matches!(
        hub.try_take(bad_buf),
        crate::protocol::AsyncReadbackPoll::Error
    ));

    let bad_tex = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Texture {
        id: bad_tex,
        texture: 9999,
        mip: 0,
        layer: 0,
        rect: [0, 0, 2, 2],
        options: TextureReadOptions::default(),
    });
    assert!(matches!(
        hub.try_take(bad_tex),
        crate::protocol::AsyncReadbackPoll::Error
    ));

    // Same-frame WaitForCompletion (before EndFrame) must flush deferred_passes and return data.
    let mut b = CommandBatch::new();
    b.push(Command::CreateBuffer {
        handle: 103,
        size: 8,
        usage: 0,
    });
    let data = b.push_bytes(&[7, 8, 9, 10]);
    b.push(Command::BufferData {
        handle: 103,
        offset: 0,
        data,
    });
    renderer.execute(b);
    let same_frame = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Buffer {
        id: same_frame,
        handle: 103,
        offset: 0,
        size: 4,
    });
    assert_eq!(
        hub.wait(same_frame, || renderer.flush_deferred())
            .as_deref(),
        Some(&[7u8, 8, 9, 10][..])
    );

    // Cancelling while Queued and while Mapped leaves zero leaked entries.
    let cancel_queued = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Buffer {
        id: cancel_queued,
        handle: 103,
        offset: 0,
        size: 4,
    });
    hub.cancel(cancel_queued);
    renderer.execute(vec![Command::EndFrame].into());
    assert!(matches!(
        hub.try_take(cancel_queued),
        crate::protocol::AsyncReadbackPoll::Error
    ));

    let cancel_mapped = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Buffer {
        id: cancel_mapped,
        handle: 103,
        offset: 0,
        size: 4,
    });
    renderer.execute(vec![Command::EndFrame].into());
    hub.cancel(cancel_mapped);
    assert_eq!(hub.in_flight_count(), 0);
}

#[test]
fn async_texture_readback_matches_synchronous_decode_across_release() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let hub = renderer.readback_hub();
    let tex = owned::Texture {
        width: 2,
        height: 2,
        layers: 1,
        mip_count: 1,
        format: 0,
        data: vec![
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255,
        ],
        ..Default::default()
    };
    renderer.apply(Upload::UploadTexture(201, tex));
    let expected = renderer
        .read_texture(201, 0, 0, [0, 0, 2, 2], TextureReadOptions::default())
        .expect("sync texture readback");

    let id = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Texture {
        id,
        texture: 201,
        mip: 0,
        layer: 0,
        rect: [0, 0, 2, 2],
        options: TextureReadOptions::default(),
    });
    // Release the texture immediately after enqueueing; the queued copy must still succeed.
    renderer.apply(Upload::ReleaseTexture(201));
    renderer.execute(vec![Command::EndFrame].into());
    let actual = hub
        .wait(id, || renderer.flush_deferred())
        .expect("async texture readback");
    assert_eq!(actual, expected);
    assert_eq!(hub.in_flight_count(), 0);
}

#[test]
fn gpu_backend_async_readback_orders_with_commands_and_waits_without_deadlock() {
    use crate::protocol::{AsyncReadbackPoll, RenderBackend};
    let Some((renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let backend = crate::backend::GpuBackend::new();
    backend.install(renderer);
    let mut b1 = CommandBatch::new();
    b1.push(Command::CreateBuffer {
        handle: 301,
        size: 16,
        usage: 0,
    });
    let data1 = b1.push_bytes(&[11, 22, 33, 44, 55, 66, 77, 88]);
    b1.push(Command::BufferData {
        handle: 301,
        offset: 0,
        data: data1,
    });
    backend.submit_commands(b1);
    let id1 = backend.read_buffer_async(301, 0, 4);
    assert_ne!(id1, 0);
    // Overwrite buffer immediately on game thread before waiting on id1.
    let mut b2 = CommandBatch::new();
    let data2 = b2.push_bytes(&[99, 98, 97, 96]);
    b2.push(Command::BufferData {
        handle: 301,
        offset: 0,
        data: data2,
    });
    backend.submit_commands(b2);
    let id2 = backend.read_buffer_async(301, 0, 4);
    assert_ne!(id2, 0);
    // Waiting on id1 before any EndFrame must flush in FIFO order without deadlocking.
    assert_eq!(
        backend.wait_async_readback(id1).as_deref(),
        Some(&[11u8, 22, 33, 44][..])
    );
    // Poll non-blockingly for id2 until ready.
    let mut got2 = None;
    for _ in 0..2000 {
        backend.poll_async_readbacks();
        match backend.try_take_async_readback(id2) {
            AsyncReadbackPoll::Ready(bytes) => {
                got2 = Some(bytes);
                break;
            }
            AsyncReadbackPoll::Pending => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            AsyncReadbackPoll::Error => panic!("unexpected async readback error for id2"),
        }
    }
    assert_eq!(got2.as_deref(), Some(&[99u8, 98, 97, 96][..]));
}

#[test]
fn gpu_backend_deterministic_readback_poll_completes_on_first_poll() {
    use crate::protocol::{AsyncReadbackPoll, RenderBackend};
    let Some((renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let backend = crate::backend::GpuBackend::new();
    backend.set_deterministic_readback_poll(true);
    backend.install(renderer);

    let mut batch = CommandBatch::new();
    batch.push(Command::CreateBuffer {
        handle: 311,
        size: 16,
        usage: 0,
    });
    let payload = batch.push_bytes(&[7, 0, 0, 0, 12, 0, 0, 0]);
    batch.push(Command::BufferData {
        handle: 311,
        offset: 0,
        data: payload,
    });
    backend.submit_commands(batch);
    let id = backend.read_buffer_async(311, 0, 8);
    assert_ne!(id, 0);

    // In deterministic (headless) mode, a single poll flushes queued copies and waits for
    // mapped staging buffers without needing retries or swapchain pacing.
    backend.poll_async_readbacks();
    match backend.try_take_async_readback(id) {
        AsyncReadbackPoll::Ready(bytes) => {
            assert_eq!(bytes, vec![7, 0, 0, 0, 12, 0, 0, 0]);
        }
        AsyncReadbackPoll::Pending => {
            panic!("expected immediate Ready in deterministic poll mode, got Pending")
        }
        AsyncReadbackPoll::Error => {
            panic!("expected immediate Ready in deterministic poll mode, got Error")
        }
    }
}

#[test]
fn thread_pinned_presenter_async_readbacks_survive_shutdown_and_reinstall() {
    use crate::backend::RenderThreadPresenter;
    use crate::protocol::{AsyncReadbackPoll, RenderBackend};

    let _gpu_lock = crate::gpu_test_lock();
    // Skip cleanly on machines without a headless GPU adapter (matching `test_renderer()`).
    let Some(first_probe) = create_headless_test_renderer() else {
        return;
    };
    drop(first_probe);

    struct NoopPresenter;
    impl RenderThreadPresenter<UnityRenderer> for NoopPresenter {
        fn on_end_frame(&mut self, _renderer: &mut UnityRenderer, _end_frames: usize) {}
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
    }

    let install_pinned = |backend: &crate::backend::GpuBackend| {
        backend
            .install_on_render_thread(|| -> Result<_, String> {
                let renderer =
                    create_headless_test_renderer().ok_or_else(|| "no headless GPU".to_string())?;
                Ok((
                    renderer,
                    Box::new(NoopPresenter) as Box<dyn RenderThreadPresenter<UnityRenderer>>,
                    (),
                ))
            })
            .expect("headless renderer initialized");
    };

    let backend = crate::backend::GpuBackend::new();
    install_pinned(&backend);

    // Run wait + non-blocking poll/take + cancel on generation #1.
    let mut b1 = CommandBatch::new();
    b1.push(Command::CreateBuffer {
        handle: 401,
        size: 16,
        usage: 0,
    });
    let payload1 = b1.push_bytes(&[1, 2, 3, 4, 5, 6, 7, 8]);
    b1.push(Command::BufferData {
        handle: 401,
        offset: 0,
        data: payload1,
    });
    backend.submit_commands(b1);

    let id_wait = backend.read_buffer_async(401, 0, 4);
    let id_poll = backend.read_buffer_async(401, 4, 4);
    let id_cancel = backend.read_buffer_async(401, 0, 4);
    assert_ne!(id_wait, 0);
    assert_ne!(id_poll, 0);
    assert_ne!(id_cancel, 0);

    backend.cancel_async_readback(id_cancel);
    assert_eq!(
        backend.wait_async_readback(id_wait).as_deref(),
        Some(&[1u8, 2, 3, 4][..])
    );

    let mut polled = None;
    for _ in 0..2000 {
        backend.poll_async_readbacks();
        match backend.try_take_async_readback(id_poll) {
            AsyncReadbackPoll::Ready(bytes) => {
                polled = Some(bytes);
                break;
            }
            AsyncReadbackPoll::Pending => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            AsyncReadbackPoll::Error => panic!("unexpected async readback error on gen #1"),
        }
    }
    assert_eq!(polled.as_deref(), Some(&[5u8, 6, 7, 8][..]));

    // Shut down generation #1 and reinstall generation #2 on a new render thread: the
    // readback hub must be cleared on shutdown and replaced with generation #2's hub.
    backend.shutdown_render_thread();
    assert_eq!(backend.read_buffer_async(401, 0, 4), 0);

    install_pinned(&backend);
    let mut b2 = CommandBatch::new();
    b2.push(Command::CreateBuffer {
        handle: 402,
        size: 16,
        usage: 0,
    });
    let payload2 = b2.push_bytes(&[42, 43, 44, 45]);
    b2.push(Command::BufferData {
        handle: 402,
        offset: 0,
        data: payload2,
    });
    backend.submit_commands(b2);
    let id_gen2 = backend.read_buffer_async(402, 0, 4);
    assert_ne!(id_gen2, 0);
    assert_eq!(
        backend.wait_async_readback(id_gen2).as_deref(),
        Some(&[42u8, 43, 44, 45][..])
    );
    backend.shutdown_render_thread();
}

#[test]
fn set_target_fast_path_re_resolves_when_srgb_write_flags_change() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let set_screen = Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    };
    let camera_with_flags = |flags: u32| Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags,
    };

    // Linear project: screen target starts sRGB; NO_SRGB_WRITE + RebindTarget must switch
    // to non-sRGB even though the target handle (0) did not change.
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 1,
                fixed_game_view: false,
            },
            camera_with_flags(0),
            set_screen.clone(),
        ]
        .into(),
    );
    let srgb_fmt = renderer
        .state
        .target
        .as_ref()
        .and_then(|t| t.format)
        .expect("linear screen target format");
    assert!(
        srgb_fmt.is_srgb(),
        "expected sRGB screen format in linear mode, got {srgb_fmt:?}"
    );

    renderer.execute(
        vec![
            camera_with_flags(commands::camera::NO_SRGB_WRITE),
            set_screen.clone(),
        ]
        .into(),
    );
    let non_srgb_fmt = renderer
        .state
        .target
        .as_ref()
        .and_then(|t| t.format)
        .expect("no_srgb_write target format");
    assert!(
        !non_srgb_fmt.is_srgb(),
        "expected non-sRGB screen format after NO_SRGB_WRITE + SetTarget, got {non_srgb_fmt:?}"
    );

    // Control: Gamma project with GAMMA_FRAMEBUFFER_SRGB toggled on must re-resolve to sRGB.
    renderer.execute(
        vec![
            Command::EndFrame,
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 0,
                fixed_game_view: false,
            },
            camera_with_flags(0),
            set_screen.clone(),
        ]
        .into(),
    );
    let gamma_fmt = renderer
        .state
        .target
        .as_ref()
        .and_then(|t| t.format)
        .expect("gamma screen target format");
    assert!(
        !gamma_fmt.is_srgb(),
        "expected non-sRGB screen format in gamma mode, got {gamma_fmt:?}"
    );

    renderer.execute(
        vec![
            camera_with_flags(commands::camera::GAMMA_FRAMEBUFFER_SRGB),
            set_screen,
        ]
        .into(),
    );
    let gamma_srgb_fmt = renderer
        .state
        .target
        .as_ref()
        .and_then(|t| t.format)
        .expect("gamma_framebuffer_srgb target format");
    assert!(
        gamma_srgb_fmt.is_srgb(),
        "expected sRGB screen format after GAMMA_FRAMEBUFFER_SRGB + SetTarget, got {gamma_srgb_fmt:?}"
    );
}

#[test]
fn multi_layer_async_texture_readback_emits_no_redundant_depth_copies() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let hub = renderer.readback_hub();
    let depth_rt = owned::Texture {
        width: 8,
        height: 8,
        layers: 1,
        mip_count: 1,
        format: 5,
        render_target: true,
        depth_bits: 24,
        samples: 1,
        ..Default::default()
    };
    let array_tex = owned::Texture {
        width: 2,
        height: 2,
        layers: 3,
        mip_count: 1,
        format: 0,
        dimension: 5,
        data: vec![0x80; 2 * 2 * 4 * 3],
        ..Default::default()
    };
    renderer.apply(Upload::UploadTexture(401, depth_rt));
    renderer.apply(Upload::UploadTexture(402, array_tex));
    // Materialize `depth_copy` so `SetTarget(401)` tracks it as `depth_target`.
    assert!(renderer.fill_depth_copy(401));

    // Draw into depth-only target 401 so `depth_target` is active and dirty.
    renderer.execute(
        vec![
            Command::SetTarget {
                color: 401,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::DEPTH,
                color: [0.0; 4],
                depth: 0.5,
                stencil: 0,
            },
        ]
        .into(),
    );
    assert_eq!(renderer.targets.depth_target, Some(401));

    let ids: Vec<u64> = (0..3)
        .map(|layer| {
            let id = hub.allocate_queued();
            renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Texture {
                id,
                texture: 402,
                mip: 0,
                layer,
                rect: [0, 0, 2, 2],
                options: TextureReadOptions::default(),
            });
            id
        })
        .collect();
    let depth_copies = renderer
        .batch
        .deferred_passes
        .iter()
        .filter(|op| matches!(op, Op::DepthCopy(_)))
        .count();
    assert_eq!(
        depth_copies, 0,
        "multi-layer async readback of unrelated texture 402 must not emit a DepthCopy for depth target 401"
    );
    assert!(
        renderer
            .resources
            .textures
            .get(&401)
            .is_some_and(|t| t.depth_copy_dirty),
        "depth target 401 remains dirty until a float reader actually samples its depth copy"
    );
    renderer.execute(vec![Command::EndFrame].into());
    for id in ids {
        assert!(hub.wait(id, || renderer.flush_deferred()).is_some());
    }
}

#[test]
fn staging_ring_reuses_chunks_and_preserves_data_across_frames() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    const BYTES: usize = 16 * 1024;
    renderer.execute(
        vec![
            Command::CreateBuffer {
                handle: 501,
                size: BYTES as u64,
                usage: 0,
            },
            Command::CreateBuffer {
                handle: 502,
                size: BYTES as u64,
                usage: 0,
            },
        ]
        .into(),
    );

    for frame in 1u32..=12 {
        let payload: Vec<u8> = (0..BYTES / 4)
            .flat_map(|i| (frame * 10_000 + i as u32).to_le_bytes())
            .collect();
        let mut b = CommandBatch::new();
        b.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 0,
            fixed_game_view: false,
        });
        let data = b.push_bytes(&payload);
        b.push(Command::BufferData {
            handle: 501,
            offset: 0,
            data,
        });
        b.push(Command::CopyBuffer {
            source: 501,
            source_offset: 0,
            destination: 502,
            destination_offset: 0,
            size: BYTES as u64,
        });
        b.push(Command::EndFrame);
        renderer.execute(b);
        let readback = renderer
            .read_buffer(502, 0, BYTES as u64)
            .expect("readback destination buffer");
        assert_eq!(
            readback, payload,
            "staging ring corruption on frame {frame}"
        );
    }
    assert!(
        renderer.batch.staging_ring.allocations() <= 4,
        "StagingRing should reuse chunks across frames, got {} allocations for 12 frames",
        renderer.batch.staging_ring.allocations()
    );
}

#[test]
fn post_end_frame_offscreen_work_coalesces_across_begin_frame_with_readback_order() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let hub = renderer.readback_hub();
    renderer.execute(
        vec![
            Command::CreateBuffer {
                handle: 601,
                size: 16,
                usage: 0,
            },
            Command::CreateBuffer {
                handle: 602,
                size: 16,
                usage: 0,
            },
            Command::CreateBuffer {
                handle: 603,
                size: 16,
                usage: 0,
            },
        ]
        .into(),
    );

    // Complete frame 1 touching the screen so `screen_touched == true`, while
    // `screen_in_pending_batch` resets to `false` on flush.
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.25, 0.5, 0.75, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::EndFrame,
        ]
        .into(),
    );
    assert!(renderer.targets.screen_touched);
    assert!(!renderer.targets.screen_in_pending_batch);
    let submits_after_f1 = renderer.submit_count();

    // Offscreen work queued after Frame 1's EndFrame and before Frame 2's BeginFrame.
    let pattern: Vec<u8> = [111u32, 222, 333, 444]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let mut b_off = CommandBatch::new();
    let data = b_off.push_bytes(&pattern);
    b_off.push(Command::BufferData {
        handle: 601,
        offset: 0,
        data,
    });
    b_off.push(Command::CopyBuffer {
        source: 601,
        source_offset: 0,
        destination: 602,
        destination_offset: 0,
        size: 16,
    });
    renderer.execute(b_off);
    assert_eq!(renderer.submit_count(), submits_after_f1);

    // Frame 2 begins, chains a copy from 602 -> 603, enqueues async readback, and ends.
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::CopyBuffer {
                source: 602,
                source_offset: 0,
                destination: 603,
                destination_offset: 0,
                size: 16,
            },
        ]
        .into(),
    );
    assert_eq!(
        renderer.submit_count(),
        submits_after_f1,
        "post-EndFrame offscreen work must coalesce into Frame 2 instead of flushing at BeginFrame"
    );
    let rb_id = hub.allocate_queued();
    renderer.enqueue_async_readback(readback::AsyncReadbackRequest::Buffer {
        id: rb_id,
        handle: 603,
        offset: 0,
        size: 16,
    });
    renderer.execute(vec![Command::EndFrame].into());
    assert_eq!(
        renderer.submit_count(),
        submits_after_f1 + 1,
        "coalesced pre-BeginFrame work + Frame 2 + async readback must submit in one batch"
    );
    let got = hub
        .wait(rb_id, || renderer.flush_deferred())
        .expect("async readback must complete");
    assert_eq!(got, pattern);
}

#[test]
fn write_mesh_buffer_uses_exact_size_initially_and_pow2_on_growth() {
    let Some((mut renderer, _guard)) = test_renderer() else {
        return;
    };
    let initial = vec![1u8; 3000];
    let buf = renderer.write_mesh_buffer(None, &initial, wgpu::BufferUsages::VERTEX, "test mesh");
    assert_eq!(
        buf.size(),
        3000,
        "initial static mesh upload must not round up to next_power_of_two"
    );

    // Growing an existing dynamic mesh buffer rounds up to next_power_of_two.
    let grown_data = vec![2u8; 5000];
    let grown = renderer.write_mesh_buffer(
        Some(buf),
        &grown_data,
        wgpu::BufferUsages::VERTEX,
        "test mesh",
    );
    assert_eq!(
        grown.size(),
        8192,
        "growing an existing mesh buffer must amortize reallocations via next_power_of_two"
    );
}

fn fullscreen_quad_mesh() -> owned::Mesh {
    use crate::protocol::{SubMeshPacket, Vector3, Vector4};
    owned::Mesh {
        positions: vec![
            Vector3 {
                x: -1.0,
                y: -1.0,
                z: 0.0,
            },
            Vector3 {
                x: 1.0,
                y: -1.0,
                z: 0.0,
            },
            Vector3 {
                x: 1.0,
                y: 1.0,
                z: 0.0,
            },
            Vector3 {
                x: -1.0,
                y: 1.0,
                z: 0.0,
            },
        ],
        normals: vec![],
        tangents: vec![],
        colors: vec![],
        uv: [
            vec![
                Vector4 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 0.0,
                },
                Vector4 {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0,
                    w: 0.0,
                },
                Vector4 {
                    x: 1.0,
                    y: 1.0,
                    z: 0.0,
                    w: 0.0,
                },
                Vector4 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0,
                    w: 0.0,
                },
            ],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![SubMeshPacket {
            index_start: 0,
            index_count: 6,
            base_vertex: 0,
            topology: 0,
        }],
    }
}

fn present_blit_pixel(
    renderer: &mut UnityRenderer,
    frame: &Presented,
    output_format: wgpu::TextureFormat,
) -> [u8; 4] {
    let device = renderer.gpu.device.clone();
    let queue = renderer.gpu.queue.clone();
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test present blit output"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: output_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
    let params = crate::surface::present_params(&device);
    let mode = crate::surface::present_mode_uniform(frame, output_format.is_srgb());
    queue.write_buffer(&params, 0, bytemuck::cast_slice(&mode));
    let bg = crate::surface::create_present_bind_group(
        &device,
        &renderer.shaders.pipelines.blit_layout,
        &sampler,
        frame,
        &params,
    );
    let pipeline = renderer.shaders.pipelines.blit(&device, output_format);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test present blit"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        crate::surface::draw_present(&mut pass, (&pipeline, &bg), (4, 4), frame.size, false);
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test present readback"),
        size: 256 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(4),
            },
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().unwrap();
    let mapped = slice.get_mapped_range().unwrap();
    let px = [mapped[0], mapped[1], mapped[2], mapped[3]];
    drop(mapped);
    readback.unmap();
    px
}

/// Regression test for downlevel adapters without `DownlevelFlags::VIEW_FORMATS` (e.g. OpenGL ES
/// 3.0 on Android). In Linear color space (`color_space == 1`), sRGB color textures, sRGB render
/// targets, the screen target, and present blit must use primary sRGB physical formats so hardware
/// sRGB-to-Linear decode and Linear-to-sRGB encode match Unity 6000.0.71f1 instead of washing out
/// dark/midtone colors by +70..+135/255.
///
/// Unity 6000.0.71f1 GPU player reference values (Linear color space):
/// - Sampling sRGB `[69, 69, 69]` into an sRGB target -> `[69, 69, 69]`
/// - Control: sampling Linear-data `[69, 69, 69]` into an sRGB target -> `[142, 142, 142]`
/// - Clearing sRGB RT to `0.5` -> `[188, 188, 188]`
/// - Control: clearing Linear RT to `0.5` -> `[127, 127, 127]`
#[cfg(feature = "runtime-shader-compile")]
fn test_renderer_with_unlit_shader() -> Option<(
    UnityRenderer,
    std::sync::MutexGuard<'static, ()>,
    std::path::PathBuf,
)> {
    let guard = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let adapter = crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound_srgb_downlevel_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(
        tmp_dir.join("UnlitSample.shader"),
        r#"
Shader "Test/UnlitSample" {
Properties {
    _MainTex ("Texture", 2D) = "gray" {}
}
SubShader {
    Pass {
        Cull Off
        ZWrite Off
        ZTest Always
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        Texture2D _MainTex;
        SamplerState sampler_MainTex;
        struct appdata {
            float4 vertex : POSITION;
            float2 uv : TEXCOORD0;
        };
        struct v2f {
            float4 pos : SV_POSITION;
            float2 uv : TEXCOORD0;
        };
        v2f vert(appdata v) {
            v2f o;
            o.pos = float4(v.vertex.xy, 0.5, 1.0);
            o.uv = v.uv;
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            return _MainTex.Sample(sampler_MainTex, i.uv);
        }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        includes: unbound_shaders::Includes::default(),
        unity_version: 6000071,
        platform_defines: vec!["SHADER_API_MOBILE".into()],
        cache_dir: None,
        device: unbound_graphics::GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    Some((
        UnityRenderer::new(
            adapter,
            device,
            queue,
            resolver,
            compiled,
            presented,
            conventions,
            true,
            None,
        ),
        guard,
        tmp_dir,
    ))
}

#[cfg(feature = "runtime-shader-compile")]
#[test]
fn downlevel_no_view_formats_linear_srgb_sampling_and_render_targets_match_unity() {
    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_unlit_shader() else {
        return;
    };
    renderer.set_view_formats_supported_for_test(false);

    let quad = fullscreen_quad_mesh();
    renderer.apply(Upload::UploadMesh(1, quad));

    // Enter Linear color space first, then upload sRGB and Linear textures and render targets.
    renderer.execute(vec![Command::ColorSpace(1)].into());
    assert!(renderer.targets.color_space_known);
    assert_eq!(renderer.targets.color_space, 1);

    // sRGB Texture2D (format 0) with byte [69, 69, 69, 255].
    renderer.apply(Upload::UploadTexture(
        10,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            data: [69u8, 69, 69, 255].repeat(16),
            ..Default::default()
        },
    ));
    // Control: Linear-data Texture2D (format 1) with byte [69, 69, 69, 255].
    renderer.apply(Upload::UploadTexture(
        11,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 1,
            data: [69u8, 69, 69, 255].repeat(16),
            ..Default::default()
        },
    ));
    // sRGB RenderTexture (format 0).
    renderer.apply(Upload::UploadTexture(
        20,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    // Control: Linear RenderTexture (format 1).
    renderer.apply(Upload::UploadTexture(
        21,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 1,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));

    // Verify primary sRGB physical formats with no alternate sRGB view (no VIEW_FORMATS usage).
    let srgb_tex = &renderer.resources.textures[&10];
    assert_eq!(
        srgb_tex.texture.format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    assert!(srgb_tex.srgb_view.is_none());
    assert!(srgb_tex.is_srgb());

    let lin_tex = &renderer.resources.textures[&11];
    assert_eq!(lin_tex.texture.format(), wgpu::TextureFormat::Rgba8Unorm);
    assert!(!lin_tex.is_srgb());

    let srgb_rt = &renderer.resources.textures[&20];
    assert_eq!(
        srgb_rt.texture.format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    assert!(srgb_rt.srgb_view.is_none());
    assert!(srgb_rt.is_srgb());

    let lin_rt = &renderer.resources.textures[&21];
    assert_eq!(lin_rt.texture.format(), wgpu::TextureFormat::Rgba8Unorm);
    assert!(!lin_rt.is_srgb());

    let draw_with_tex = |tex_handle: u64| {
        let mut mat = owned::Material {
            shader: "Test/UnlitSample".into(),
            ..Default::default()
        };
        if tex_handle != 0 {
            mat.properties.push((
                PropName::intern("_MainTex"),
                owned::PropertyValue::Texture {
                    handle: tex_handle,
                    st: [1.0, 1.0, 0.0, 0.0],
                },
            ));
        }
        mat
    };
    let draw_cmd = |material: u64| {
        Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        })
    };
    renderer.apply(Upload::UpdateMaterial(10, draw_with_tex(10)));
    renderer.apply(Upload::UpdateMaterial(11, draw_with_tex(11)));
    // Material 12 leaves _MainTex unbound so the ShaderLab default "gray" texture is sampled.
    renderer.apply(Upload::UpdateMaterial(12, draw_with_tex(0)));
    let set_target = |color: u64| Command::SetTarget {
        color,
        depth: commands::NO_TEXTURE,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    };

    // 1. Sample sRGB [69] into sRGB RT -> must read back [69] (±1), NOT [142] washout.
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 4,
                screen_height: 4,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::Camera {
                view: IDENTITY,
                projection: IDENTITY,
                flags: 0,
                clip_planes: None,
            },
            set_target(20),
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.0, 0.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            draw_cmd(10),
            // Also draw sRGB [69] to the screen target (handle 0) for present-blit verification.
            set_target(0),
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.0, 0.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            draw_cmd(10),
            Command::EndFrame,
        ]
        .into(),
    );
    let srgb_sampled = renderer
        .read_texture(20, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read sRGB RT");
    assert!(
        (srgb_sampled[0] as i32 - 69).abs() <= 1,
        "sRGB [69] sampled into sRGB RT in Linear mode must match Unity (69), got {:?}",
        srgb_sampled
    );

    // Verify screen target format and present blit on BOTH sRGB and UNORM swapchains (zero
    // double-encoding).
    let screen_slot = renderer.targets.screen_slot;
    assert_eq!(
        renderer.targets.screens[screen_slot]
            .as_ref()
            .unwrap()
            .texture
            .format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    let screen_px = renderer
        .read_texture(0, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read screen");
    assert!(
        (screen_px[0] as i32 - 69).abs() <= 1,
        "screen ReadPixels must return sRGB byte 69, got {:?}",
        screen_px
    );
    let presented = renderer
        .frame
        .presented
        .lock()
        .unwrap()
        .clone()
        .expect("presented frame");
    let blit_srgb = present_blit_pixel(
        &mut renderer,
        &presented,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    );
    let blit_unorm = present_blit_pixel(&mut renderer, &presented, wgpu::TextureFormat::Rgba8Unorm);
    assert!(
        (blit_srgb[0] as i32 - 69).abs() <= 1,
        "present blit into sRGB swapchain must output 69 without double-encoding, got {:?}",
        blit_srgb
    );
    assert!(
        (blit_unorm[0] as i32 - 69).abs() <= 1,
        "present blit into UNORM swapchain must output 69 without double-encoding, got {:?}",
        blit_unorm
    );

    // 2. Control: sample Linear-data [69] into sRGB RT -> must read back [142] (±1).
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 4,
                screen_height: 4,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::Camera {
                view: IDENTITY,
                projection: IDENTITY,
                flags: 0,
                clip_planes: None,
            },
            set_target(20),
            draw_cmd(11),
            // Also sample unbound default "gray" (128/255) into Linear RT (21): in Linear mode,
            // hardware sRGB decode of 128/255 gives ~0.216 (~55/255), NOT 128/255.
            set_target(21),
            draw_cmd(12),
            Command::EndFrame,
        ]
        .into(),
    );
    let linear_sampled = renderer
        .read_texture(20, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read sRGB RT after linear-data draw");
    assert!(
        (linear_sampled[0] as i32 - 142).abs() <= 1,
        "control: Linear-data [69] sampled into sRGB RT must encode to ~142, got {:?}",
        linear_sampled
    );
    let default_gray_linear = renderer
        .read_texture(21, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read Linear RT after default gray draw");
    assert!(
        (default_gray_linear[0] as i32 - 55).abs() <= 2,
        "default 'gray' sampled in Linear mode into Linear RT must decode sRGB (~55), got {:?}",
        default_gray_linear
    );

    // 3. sRGB RT clear(0.5) -> 188 vs Linear RT clear(0.5) -> 127.
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 4,
                screen_height: 4,
                color_space: 1,
                fixed_game_view: false,
            },
            set_target(20),
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.5, 0.5, 0.5, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            set_target(21),
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.5, 0.5, 0.5, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::EndFrame,
        ]
        .into(),
    );
    let rt_srgb_clear = renderer
        .read_texture(20, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read sRGB RT clear");
    let rt_lin_clear = renderer
        .read_texture(21, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read Linear RT clear");
    assert!(
        (rt_srgb_clear[0] as i32 - 188).abs() <= 1,
        "sRGB RT clear(0.5) must match Unity (188), got {:?}",
        rt_srgb_clear
    );
    assert!(
        (rt_lin_clear[0] as i32 - 127).abs() <= 1,
        "control: Linear RT clear(0.5) must match Unity (127), got {:?}",
        rt_lin_clear
    );

    // 4. Control: Gamma color space (color_space == 0) keeps UNORM storage and clear(0.5) == 127.
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 4,
                screen_height: 4,
                color_space: 0,
                fixed_game_view: false,
            },
            set_target(20),
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.5, 0.5, 0.5, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            set_target(21),
            draw_cmd(12),
            Command::EndFrame,
        ]
        .into(),
    );
    assert_eq!(
        renderer.resources.textures[&20].texture.format(),
        wgpu::TextureFormat::Rgba8Unorm,
        "Gamma color space must keep sRGB-flagged RTs in UNORM"
    );
    let gamma_clear = renderer
        .read_texture(20, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read RT in Gamma mode");
    assert!(
        (gamma_clear[0] as i32 - 127).abs() <= 1,
        "control: Gamma RT clear(0.5) must stay 127, got {:?}",
        gamma_clear
    );
    let default_gray_gamma = renderer
        .read_texture(21, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read Linear RT after default gray draw in Gamma mode");
    assert!(
        (default_gray_gamma[0] as i32 - 128).abs() <= 1,
        "control: default 'gray' in Gamma mode must stay un-decoded (~128), got {:?}",
        default_gray_gamma
    );
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

/// Regression test for downlevel (`!VIEW_FORMATS`) edge cases:
/// - Early sRGB texture & RT uploads before the first `BeginFrame { color_space: 1 }` auto-upgrade
///   and release their retained CPU copy once color space is known.
/// - `with_color_space(1)` uploads directly as primary sRGB with zero retained copies.
/// - Compressed sRGB block textures (`ETC2_RGB_COLOR`) use primary `*Srgb` format (hardware or
///   software-decoded fallback).
/// - MSAA sRGB RTs (`samples: 4` when supported) resolve cleanly in `Rgba8UnormSrgb`.
/// - `enableRandomWrite` (`random_write: true`) stays `Rgba8Unorm` without validation panics.
/// - `ResolveFramebuffer` from screen into an sRGB RT succeeds without view-format errors.
#[cfg(feature = "runtime-shader-compile")]
#[test]
fn downlevel_no_view_formats_early_uploads_compressed_msaa_and_random_write() {
    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_unlit_shader() else {
        return;
    };
    renderer.set_view_formats_supported_for_test(false);

    let quad = fullscreen_quad_mesh();
    renderer.apply(Upload::UploadMesh(1, quad));
    let mut mat30 = owned::Material {
        shader: "Test/UnlitSample".into(),
        ..Default::default()
    };
    mat30.properties.push((
        PropName::intern("_MainTex"),
        owned::PropertyValue::Texture {
            handle: 30,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    renderer.apply(Upload::UpdateMaterial(1, mat30));

    // Upload sRGB texture and sRGB RT BEFORE color_space is known (defaults to Gamma 0).
    assert!(!renderer.targets.color_space_known);
    renderer.apply(Upload::UploadTexture(
        30,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            data: [69u8, 69, 69, 255].repeat(16),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        31,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    assert_eq!(
        renderer.resources.textures[&30].texture.format(),
        wgpu::TextureFormat::Rgba8Unorm
    );
    assert_eq!(renderer.resources.early_srgb_uploads.len(), 1);

    // First BeginFrame reveals Linear color space: early uploads must upgrade to Rgba8UnormSrgb
    // and early_srgb_uploads must be drained immediately.
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 4,
                screen_height: 4,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::Camera {
                view: IDENTITY,
                projection: IDENTITY,
                flags: 0,
                clip_planes: None,
            },
            Command::SetTarget {
                color: 31,
                depth: commands::NO_TEXTURE,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: 1,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 30,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::SetTarget {
                color: 0,
                depth: commands::NO_TEXTURE,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: 1,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 30,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::ResolveFramebuffer {
                source: 0,
                destination: 31,
                retained: false,
                screen_camera: true,
                screen_rect: None,
            },
            Command::EndFrame,
        ]
        .into(),
    );
    assert!(renderer.resources.early_srgb_uploads.is_empty());
    assert_eq!(
        renderer.resources.textures[&30].texture.format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    assert_eq!(
        renderer.resources.textures[&31].texture.format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    let resolved_px = renderer
        .read_texture(31, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read resolved sRGB RT");
    assert!(
        (resolved_px[0] as i32 - 69).abs() <= 1,
        "early-uploaded sRGB texture + ResolveFramebuffer must read 69, got {:?}",
        resolved_px
    );

    // Compressed sRGB block texture (ETC2 RGB color, 1 block = 8 bytes for 4x4) in Linear mode:
    // whether hardware ETC2 or software-decoded RGBA8, physical format must be sRGB.
    renderer.apply(Upload::UploadTexture(
        32,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: texture_format::ETC_RGB_COLOR,
            data: vec![0u8; 8],
            ..Default::default()
        },
    ));
    let etc2_tex = &renderer.resources.textures[&32];
    assert!(
        etc2_tex.texture.format().is_srgb(),
        "ETC2 color texture on !VIEW_FORMATS in Linear mode must use primary sRGB format, got {:?}",
        etc2_tex.texture.format()
    );
    assert!(etc2_tex.srgb_view.is_none());
    assert!(
        renderer.resources.early_srgb_uploads.is_empty(),
        "uploads after color_space_known must not retain CPU copies"
    );

    // Control: enableRandomWrite (STORAGE_BINDING) on SRGB_RGBA8 must stay Rgba8Unorm.
    renderer.apply(Upload::UploadTexture(
        33,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            random_write: true,
            samples: 1,
            ..Default::default()
        },
    ));
    assert_eq!(
        renderer.resources.textures[&33].texture.format(),
        wgpu::TextureFormat::Rgba8Unorm,
        "random_write textures cannot use sRGB primary format (WebGPU forbids STORAGE_BINDING on sRGB)"
    );

    // MSAA sRGB RenderTexture (samples = 4 when adapter supports 4x MSAA on Rgba8UnormSrgb).
    let msaa_flags = renderer
        .gpu
        .adapter
        .get_texture_format_features(wgpu::TextureFormat::Rgba8UnormSrgb)
        .flags;
    if msaa_flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4) {
        renderer.apply(Upload::UploadTexture(
            34,
            owned::Texture {
                width: 4,
                height: 4,
                layers: 1,
                mip_count: 1,
                format: 0,
                render_target: true,
                samples: 4,
                ..Default::default()
            },
        ));
        let msaa_rt = &renderer.resources.textures[&34];
        assert_eq!(
            msaa_rt.texture.format(),
            wgpu::TextureFormat::Rgba8UnormSrgb
        );
        let (msaa_view, msaa_srgb) = msaa_rt.msaa.as_ref().expect("4x MSAA attachment");
        assert_eq!(
            msaa_view.texture().format(),
            wgpu::TextureFormat::Rgba8UnormSrgb
        );
        assert!(msaa_srgb.is_none());

        renderer.execute(
            vec![
                Command::BeginFrame {
                    screen_width: 4,
                    screen_height: 4,
                    color_space: 1,
                    fixed_game_view: false,
                },
                Command::SetTarget {
                    color: 34,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.5, 0.5, 0.5, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::EndFrame,
            ]
            .into(),
        );
        let msaa_px = renderer
            .read_texture(34, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
            .expect("read MSAA sRGB RT");
        assert!(
            (msaa_px[0] as i32 - 188).abs() <= 1,
            "4x MSAA sRGB RT clear(0.5) must resolve to 188, got {:?}",
            msaa_px
        );
    }

    // Default "gray" texture must use Rgba8UnormSrgb in Linear mode and Rgba8Unorm in Gamma mode.
    assert_eq!(
        renderer.texture_or_default(0, "gray", 1).texture.format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    assert_eq!(
        renderer.texture_or_default(0, "gray", 0).texture.format(),
        wgpu::TextureFormat::Rgba8Unorm
    );
    assert_eq!(
        renderer
            .texture_or_default(0, "linearGray", 1)
            .texture
            .format(),
        wgpu::TextureFormat::Rgba8Unorm
    );
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn with_color_space_avoids_early_srgb_retention_on_downlevel_adapters() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    renderer.set_view_formats_supported_for_test(false);
    let mut renderer = renderer.with_color_space(1);
    renderer.apply(Upload::UploadTexture(
        40,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            data: [69u8, 69, 69, 255].repeat(16),
            ..Default::default()
        },
    ));
    assert_eq!(
        renderer.resources.textures[&40].texture.format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    assert!(renderer.resources.early_srgb_uploads.is_empty());
}

/// Regression tests for downlevel (`!VIEW_FORMATS`) edge cases:
/// - `CopyTexture` red/blue swap between primary-sRGB textures preserves raw bytes without
///   wgpu pipeline/attachment format mismatches.
/// - `ResolveFramebuffer` with `NO_SRGB_WRITE` on a `screen_camera` intermediate matches the
///   hardware view-formats result without panicking, and reuses cached `repack_textures` entries
///   across frames (including HDR `Rgba16Float` intermediates).
/// - `grab()` keeps Linear (`Rgba8Unorm`) render targets linear while grabbing sRGB targets as sRGB.
/// - Sampler-only `UploadTexture` before `color_space_known` preserves `early_srgb_uploads`
///   tracking for compressed sRGB textures and preserves `sampler_key.filter` across upgrade.
/// - Mid-frame `Command::ColorSpace(1)` re-resolves the active `SetTarget` so an immediate clear
///   writes to the upgraded `Rgba8UnormSrgb` attachment.
#[test]
fn downlevel_no_view_formats_resolve_grab_copy_and_midframe_color_space() {
    let Some((mut ref_renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let run_no_srgb_resolve = |renderer: &mut UnityRenderer| -> (Vec<u8>, usize, usize) {
        renderer.apply(Upload::UploadTexture(
            52,
            owned::Texture {
                width: 4,
                height: 4,
                layers: 1,
                mip_count: 1,
                format: 0,
                render_target: true,
                samples: 1,
                ..Default::default()
            },
        ));
        renderer.apply(Upload::UploadTexture(
            53,
            owned::Texture {
                width: 4,
                height: 4,
                layers: 1,
                mip_count: 1,
                format: 0,
                render_target: true,
                samples: 1,
                ..Default::default()
            },
        ));
        renderer.apply(Upload::UploadTexture(
            54,
            owned::Texture {
                width: 4,
                height: 4,
                layers: 1,
                mip_count: 1,
                format: 2, // Rgba16Float HDR intermediate
                render_target: true,
                samples: 1,
                ..Default::default()
            },
        ));
        let frame_cmds = || {
            vec![
                Command::BeginFrame {
                    screen_width: 4,
                    screen_height: 4,
                    color_space: 1,
                    fixed_game_view: false,
                },
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: 0,
                    clip_planes: None,
                },
                Command::SetTarget {
                    color: 52,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.5, 0.5, 0.5, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::SetTarget {
                    color: 54,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.5, 0.5, 0.5, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: commands::camera::NO_SRGB_WRITE,
                    clip_planes: None,
                },
                Command::ResolveFramebuffer {
                    source: 52,
                    destination: 53,
                    retained: false,
                    screen_camera: true,
                    screen_rect: None,
                },
                Command::ResolveFramebuffer {
                    source: 54,
                    destination: 53,
                    retained: false,
                    screen_camera: true,
                    screen_rect: None,
                },
                Command::ResolveFramebuffer {
                    source: 52,
                    destination: 53,
                    retained: false,
                    screen_camera: true,
                    screen_rect: None,
                },
                Command::EndFrame,
            ]
        };
        renderer.execute(frame_cmds().into());
        let after_first = renderer.targets.repack_textures.len();
        renderer.execute(frame_cmds().into());
        let after_second = renderer.targets.repack_textures.len();
        let px = renderer
            .read_texture(53, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
            .expect("read resolved destination");
        (px, after_first, after_second)
    };

    let (ref_px, _, _) = run_no_srgb_resolve(&mut ref_renderer);
    drop((ref_renderer, _gpu_lock));

    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    renderer.set_view_formats_supported_for_test(false);

    // 1. Compressed early upload + sampler-only update + mid-frame Command::ColorSpace(1).
    renderer.apply(Upload::UploadTexture(
        60,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: texture_format::ETC_RGB_COLOR,
            filter_mode: 1,
            data: vec![0u8; 8],
            ..Default::default()
        },
    ));
    // Sampler-only update before color_space_known must keep handle 60 tracked and update filter.
    renderer.apply(Upload::UploadTexture(
        60,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: texture_format::ETC_RGB_COLOR,
            filter_mode: 0, // Point / Nearest
            data: Vec::new(),
            ..Default::default()
        },
    ));
    assert!(
        renderer.resources.early_srgb_uploads.contains_key(&60),
        "sampler-only upload must keep early compressed sRGB texture tracked"
    );

    // First BeginFrame reveals Linear color space: handle 60 upgrades to sRGB and preserves
    // the filter mode set by the sampler-only upload.
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 4,
                screen_height: 4,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::EndFrame,
        ]
        .into(),
    );
    assert!(
        renderer.resources.textures[&60].texture.format().is_srgb(),
        "compressed texture must upgrade to sRGB on BeginFrame(color_space: 1)"
    );
    assert_eq!(
        renderer.resources.textures[&60].sampler_key.filter, 0,
        "sampler filter mode from sampler-only update must survive sRGB upgrade"
    );

    // Mid-frame Command::ColorSpace(1) after SetTarget(61) in Gamma mode must re-resolve the
    // active target so an immediate Clear(0.5) writes to the upgraded Rgba8UnormSrgb attachment.
    renderer.apply(Upload::UploadTexture(
        61,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 4,
                screen_height: 4,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::SetTarget {
                color: 61,
                depth: commands::NO_TEXTURE,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::ColorSpace(1),
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.5, 0.5, 0.5, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::EndFrame,
        ]
        .into(),
    );
    assert_eq!(
        renderer.resources.textures[&61].texture.format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    let midframe_px = renderer
        .read_texture(61, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read RT cleared after mid-frame ColorSpace(1)");
    assert!(
        (midframe_px[0] as i32 - 188).abs() <= 1,
        "mid-frame ColorSpace(1) must re-resolve active target so Clear(0.5) writes 188, got {midframe_px:?}"
    );

    // 2. ResolveFramebuffer with NO_SRGB_WRITE + HDR intermediate: exact parity & cache reuse.
    let (novf_px, repacks_1, repacks_2) = run_no_srgb_resolve(&mut renderer);
    assert!(
        (novf_px[0] as i32 - ref_px[0] as i32).abs() <= 1,
        "NO_SRGB_WRITE ResolveFramebuffer mismatch: ref={ref_px:?}, novf={novf_px:?}"
    );
    assert_eq!(
        repacks_1, repacks_2,
        "repack_textures must reuse cached sampled entries across frames on !VIEW_FORMATS"
    );

    // 3. CopyTexture red/blue swap between primary-sRGB textures preserves raw sRGB bytes.
    renderer.gpu.conventions.bgra_copies_bytes = true;
    renderer.apply(Upload::UploadTexture(
        50,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            blue_first: true,
            data: [10u8, 20, 200, 255].repeat(16),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        51,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    assert_eq!(
        renderer.resources.textures[&50].texture.format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    assert_eq!(
        renderer.resources.textures[&51].texture.format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 4,
                screen_height: 4,
                color_space: 1,
                fixed_game_view: false,
            },
            Command::CopyTexture {
                source: 50,
                source_slice: 0,
                source_mip: 0,
                source_rect: [0, 0, -1, -1],
                destination: 51,
                destination_slice: 0,
                destination_mip: 0,
                destination_x: 0,
                destination_y: 0,
            },
            Command::EndFrame,
        ]
        .into(),
    );
    let swapped = renderer
        .read_texture(51, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
        .expect("read swapped sRGB copy");
    assert_eq!(
        swapped,
        vec![200, 20, 10, 255],
        "SwapRedBlueSrgb must preserve raw sRGB bytes"
    );

    // 4. grab() keeps Linear RTs as Rgba8Unorm and sRGB RTs as Rgba8UnormSrgb in Linear mode.
    renderer.apply(Upload::UploadTexture(
        55,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 1, // LINEAR_RGBA8
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    let linear_tex = renderer.resources.textures[&55].texture.clone();
    let srgb_tex = renderer.resources.textures[&52].texture.clone();
    assert_eq!(linear_tex.format(), wgpu::TextureFormat::Rgba8Unorm);
    assert_eq!(srgb_tex.format(), wgpu::TextureFormat::Rgba8UnormSrgb);
    let _ = renderer.grab(
        "_TestGrabLinear",
        true,
        Some((linear_tex, 0, 0)),
        (4, 4),
        false,
        wgpu::MetalPackedFormat::None,
    );
    let grab_linear_handle = renderer.targets.grabs.handle(
        "_TestGrabLinear",
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::MetalPackedFormat::None,
        1,
    );
    assert_eq!(
        renderer.resources.textures[&grab_linear_handle]
            .texture
            .format(),
        wgpu::TextureFormat::Rgba8Unorm
    );
    let _ = renderer.grab(
        "_TestGrabSrgb",
        true,
        Some((srgb_tex, 0, 0)),
        (4, 4),
        false,
        wgpu::MetalPackedFormat::None,
    );
    let grab_srgb_handle = renderer.targets.grabs.handle(
        "_TestGrabSrgb",
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::MetalPackedFormat::None,
        1,
    );
    assert_eq!(
        renderer.resources.textures[&grab_srgb_handle]
            .texture
            .format(),
        wgpu::TextureFormat::Rgba8UnormSrgb
    );
}

#[cfg(feature = "runtime-shader-compile")]
fn test_renderer_with_shaders(
    prefix: &str,
    shaders: &[(&str, &str)],
    platform_defines: Vec<String>,
) -> Option<(
    UnityRenderer,
    std::sync::MutexGuard<'static, ()>,
    std::path::PathBuf,
)> {
    let guard = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let adapter = crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound_{prefix}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    for (filename, source) in shaders {
        std::fs::write(tmp_dir.join(filename), source).unwrap();
    }
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        includes: unbound_shaders::Includes::default(),
        unity_version: 6000071,
        platform_defines,
        cache_dir: None,
        device: unbound_graphics::GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    Some((
        UnityRenderer::new(
            adapter,
            device,
            queue,
            resolver,
            compiled,
            presented,
            conventions,
            true,
            None,
        ),
        guard,
        tmp_dir,
    ))
}

#[cfg(feature = "runtime-shader-compile")]
#[test]
fn default_line_premultiply_blend_matches_unity_vs_sprites_default_control() {
    // Exact fragment math and blend state of Unity's `Legacy Shaders/Particles/Alpha Blended Premultiply`
    // (used by `Default-Line` fileID 10306): `color * tex * color.a` with `Blend One OneMinusSrcAlpha`,
    // yielding `src.rgb * a + dst.rgb * (1 - a * a)`.
    const DEFAULT_LINE_PREMUL: &str = r#"
Shader "Test/DefaultLinePremul" {
Properties {
    _MainTex ("Particle Texture", 2D) = "white" {}
}
SubShader {
    Tags { "Queue"="Transparent" "RenderType"="Transparent" }
    Blend One OneMinusSrcAlpha
    ColorMask RGB
    Cull Off ZWrite Off ZTest Always
    Pass {
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        Texture2D _MainTex;
        SamplerState sampler_MainTex;
        struct appdata { float4 vertex : POSITION; float4 color : COLOR; float2 uv : TEXCOORD0; };
        struct v2f { float4 pos : SV_POSITION; float4 color : COLOR; float2 uv : TEXCOORD0; };
        v2f vert(appdata v) {
            v2f o;
            o.pos = float4(v.vertex.xy, 0.5, 1.0);
            o.color = v.color;
            o.uv = v.uv;
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            return i.color * _MainTex.Sample(sampler_MainTex, i.uv) * i.color.a;
        }
        ENDHLSL
    }
}
}
"#;
    // Control: `Sprites/Default` premultiplied straight alpha (`(color.rgb * a, a)` with
    // `Blend One OneMinusSrcAlpha`, yielding `src.rgb * a + dst.rgb * (1 - a)`).
    const SPRITES_DEFAULT_CONTROL: &str = r#"
Shader "Test/SpritesDefaultControl" {
Properties {
    _MainTex ("Sprite Texture", 2D) = "white" {}
}
SubShader {
    Tags { "Queue"="Transparent" "RenderType"="Transparent" }
    Blend One OneMinusSrcAlpha
    Cull Off ZWrite Off ZTest Always
    Pass {
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        Texture2D _MainTex;
        SamplerState sampler_MainTex;
        struct appdata { float4 vertex : POSITION; float4 color : COLOR; float2 uv : TEXCOORD0; };
        struct v2f { float4 pos : SV_POSITION; float4 color : COLOR; float2 uv : TEXCOORD0; };
        v2f vert(appdata v) {
            v2f o;
            o.pos = float4(v.vertex.xy, 0.5, 1.0);
            o.color = v.color;
            o.uv = v.uv;
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            float4 c = i.color * _MainTex.Sample(sampler_MainTex, i.uv);
            c.rgb *= c.a;
            return c;
        }
        ENDHLSL
    }
}
}
"#;

    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "default_line_blend",
        &[
            ("DefaultLinePremul.shader", DEFAULT_LINE_PREMUL),
            ("SpritesDefaultControl.shader", SPRITES_DEFAULT_CONTROL),
        ],
        vec!["SHADER_API_MOBILE".into()],
    ) else {
        return;
    };

    // Translucent red/rose line vertex color with alpha = 0.4 over a pale lilac background.
    let mut quad = fullscreen_quad_mesh();
    quad.colors = vec![
        crate::protocol::Vector4 {
            x: 0.55,
            y: 0.15,
            z: 0.25,
            w: 0.4,
        };
        4
    ];
    renderer.apply(Upload::UploadMesh(1, quad));
    renderer.apply(Upload::UploadTexture(
        30,
        owned::Texture {
            width: 4,
            height: 4,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        1,
        owned::Material {
            shader: "Test/DefaultLinePremul".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        2,
        owned::Material {
            shader: "Test/SpritesDefaultControl".into(),
            ..Default::default()
        },
    ));

    let bg = [0.85_f32, 0.82, 0.92, 1.0];
    let run_pass = |renderer: &mut UnityRenderer, material: u64| -> Vec<u8> {
        renderer.execute(
            vec![
                Command::BeginFrame {
                    screen_width: 4,
                    screen_height: 4,
                    color_space: 0,
                    fixed_game_view: false,
                },
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: 0,
                    clip_planes: None,
                },
                Command::SetTarget {
                    color: 30,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: bg,
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Draw(commands::Draw {
                    mesh: 1,
                    submesh: 0,
                    material,
                    pass: 0,
                    model: IDENTITY,
                    color: [1.0; 4],
                    main_texture: 0,
                    clip: None,
                    raw_winding: false,
                    flip_winding: false,
                    tint: commands::DrawTint::None,
                    properties: commands::ArenaRange::EMPTY,
                }),
                Command::EndFrame,
            ]
            .into(),
        );
        renderer
            .read_texture(30, 0, 0, [1, 1, 1, 1], TextureReadOptions::default())
            .expect("read blended pixel")
    };

    let premul_px = run_pass(&mut renderer, 1);
    let sprite_px = run_pass(&mut renderer, 2);

    // Expected Default-Line premultiply: c * a + bg * (1 - a^2) = c * 0.4 + bg * 0.84
    // R: 0.55*0.4 + 0.85*0.84 = 0.934 -> 238, G: 0.15*0.4 + 0.82*0.84 = 0.7488 -> 191,
    // B: 0.25*0.4 + 0.92*0.84 = 0.8728 -> 223.
    // Expected Sprites/Default control: c * a + bg * (1 - a) = c * 0.4 + bg * 0.60
    // R: 0.55*0.4 + 0.85*0.60 = 0.730 -> 186, G: 0.15*0.4 + 0.82*0.60 = 0.552 -> 141,
    // B: 0.25*0.4 + 0.92*0.60 = 0.652 -> 166.
    for (ch, (&got, &exp)) in premul_px[..3]
        .iter()
        .zip([238u8, 191, 223].iter())
        .enumerate()
    {
        assert!(
            got.abs_diff(exp) <= 2,
            "Default-Line premultiply channel {ch}: got {got}, expected ~{exp} (px={premul_px:?})"
        );
    }
    for (ch, (&got, &exp)) in sprite_px[..3]
        .iter()
        .zip([186u8, 141, 166].iter())
        .enumerate()
    {
        assert!(
            got.abs_diff(exp) <= 2,
            "Sprites/Default control channel {ch}: got {got}, expected ~{exp} (px={sprite_px:?})"
        );
    }
    // Premultiply must stay significantly brighter (+50 RGB) than straight alpha over a light bg.
    assert!(
        premul_px[1] >= sprite_px[1] + 45 && premul_px[2] >= sprite_px[2] + 50,
        "Default-Line premultiply {premul_px:?} must preserve 1-a^2 background vs straight alpha {sprite_px:?}"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(all(feature = "runtime-shader-compile", feature = "desktop"))]
fn tight_sprite_mesh_silhouette_leaves_transparent_corners_untouched_vs_full_rect_control() {
    const OPAQUE_SPRITE_SHADER: &str = r#"
Shader "Test/OpaqueSprite" {
Properties { _MainTex ("Base", 2D) = "white" {} }
SubShader {
    Tags { "Queue"="Geometry" "RenderType"="Opaque" }
    Pass {
        Cull Off
        ZWrite Off
        ZTest Always
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        Texture2D _MainTex;
        SamplerState sampler_MainTex;
        struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
        struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
        v2f vert(appdata v) {
            v2f o;
            o.pos = float4(v.vertex.xy, 0.5, 1.0);
            o.uv = v.uv;
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            float4 c = _MainTex.Sample(sampler_MainTex, i.uv);
            return float4(c.rgb, 1.0);
        }
        ENDHLSL
    }
}
}
"#;

    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "tight_sprite_mesh",
        &[("OpaqueSprite.shader", OPAQUE_SPRITE_SHADER)],
        Vec::new(),
    ) else {
        return;
    };

    // 64x64 sprite texture: opaque white circle (radius 18) centered at (32, 32) on a
    // fully transparent pale-blue RGB background (160, 210, 255, 0). Under an opaque shader,
    // a FullRect quad paints the pale-blue corners, while a Tight polygon silhouette leaves
    // the render target's dark-green background untouched at all four corners.
    let (w, h) = (64usize, 64usize);
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - 31.5;
            let dy = y as f32 - 31.5;
            let i = (y * w + x) * 4;
            if dx * dx + dy * dy <= 18.0 * 18.0 {
                rgba[i..i + 4].copy_from_slice(&[250, 250, 250, 255]);
            } else {
                rgba[i..i + 4].copy_from_slice(&[160, 210, 255, 0]);
            }
        }
    }

    let geom = unbound_assets::sprite_mesh::sprite_geometry_default_packed(
        w as u32,
        h as u32,
        Some(&rgba),
        [0.0, 0.0, 64.0, 64.0],
        [0.5, 0.5],
        32.0,
        1,
        false,
    )
    .expect("tight sprite geometry");
    let sprite_mesh = geom.mesh.expect("tight sprite mesh");
    let tight_mesh = owned::Mesh {
        positions: sprite_mesh
            .vertices
            .iter()
            .map(|v| crate::protocol::Vector3 {
                x: v[0],
                y: v[1],
                z: 0.0,
            })
            .collect(),
        normals: vec![
            crate::protocol::Vector3 {
                x: 0.0,
                y: 0.0,
                z: -1.0
            };
            sprite_mesh.vertices.len()
        ],
        tangents: vec![],
        colors: vec![],
        uv: [
            sprite_mesh
                .uv
                .iter()
                .map(|u| crate::protocol::Vector4 {
                    x: u[0],
                    y: u[1],
                    z: 0.0,
                    w: 0.0,
                })
                .collect(),
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
        ],
        indices: sprite_mesh.triangles.iter().map(|&t| t as u32).collect(),
        submeshes: vec![crate::protocol::SubMeshPacket {
            index_start: 0,
            index_count: sprite_mesh.triangles.len() as i32,
            base_vertex: 0,
            topology: 0,
        }],
    };

    renderer.apply(Upload::UploadMesh(1, tight_mesh));
    renderer.apply(Upload::UploadMesh(2, fullscreen_quad_mesh()));
    renderer.apply(Upload::UploadTexture(
        10,
        owned::Texture {
            width: w as i32,
            height: h as i32,
            layers: 1,
            mip_count: 1,
            format: 0,
            data: rgba,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        30,
        owned::Texture {
            width: 64,
            height: 64,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    let mut sprite_mat = owned::Material {
        shader: "Test/OpaqueSprite".into(),
        ..Default::default()
    };
    sprite_mat.properties.push((
        PropName::intern("_MainTex"),
        owned::PropertyValue::Texture {
            handle: 10,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    renderer.apply(Upload::UpdateMaterial(1, sprite_mat));

    let bg = [0.1_f32, 0.45, 0.15, 1.0];
    let render_mesh = |renderer: &mut UnityRenderer, mesh: u64| -> Vec<u8> {
        renderer.execute(
            vec![
                Command::BeginFrame {
                    screen_width: 64,
                    screen_height: 64,
                    color_space: 0,
                    fixed_game_view: false,
                },
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: 0,
                    clip_planes: None,
                },
                Command::SetTarget {
                    color: 30,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: bg,
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Draw(commands::Draw {
                    mesh,
                    submesh: 0,
                    material: 1,
                    pass: 0,
                    model: IDENTITY,
                    color: [1.0; 4],
                    main_texture: 10,
                    clip: None,
                    raw_winding: false,
                    flip_winding: false,
                    tint: commands::DrawTint::None,
                    properties: commands::ArenaRange::EMPTY,
                }),
                Command::EndFrame,
            ]
            .into(),
        );
        renderer
            .read_texture(30, 0, 0, [0, 0, 64, 64], TextureReadOptions::default())
            .expect("read rendered sprite target")
    };

    let tight_img = render_mesh(&mut renderer, 1);
    let full_img = render_mesh(&mut renderer, 2);
    let px = |buf: &[u8], x: usize, y: usize| -> [u8; 4] {
        let i = (y * 64 + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };

    // Center pixel (32, 32) is covered white in both Tight and FullRect renders.
    let tight_center = px(&tight_img, 32, 32);
    let full_center = px(&full_img, 32, 32);
    assert!(
        tight_center[0] >= 240 && tight_center[1] >= 240 && tight_center[2] >= 240,
        "Tight mesh center should render white sprite interior: {tight_center:?}"
    );
    assert!(
        full_center[0] >= 240 && full_center[1] >= 240 && full_center[2] >= 240,
        "FullRect control center should render white sprite interior: {full_center:?}"
    );

    // All four corners must stay clear dark-green background for Tight mesh, whereas FullRect
    // leaks the pale-blue RGB of transparent texels onto every corner.
    for &(cx, cy) in &[(2usize, 2usize), (61, 2), (2, 61), (61, 61)] {
        let tc = px(&tight_img, cx, cy);
        let fc = px(&full_img, cx, cy);
        assert!(
            tc[0].abs_diff(26) <= 3 && tc[1].abs_diff(115) <= 3 && tc[2].abs_diff(38) <= 3,
            "Tight mesh corner ({cx},{cy}) must keep untouched background, got {tc:?}"
        );
        assert!(
            fc[0].abs_diff(160) <= 3 && fc[1].abs_diff(210) <= 3 && fc[2].abs_diff(255) <= 3,
            "FullRect control corner ({cx},{cy}) should paint transparent texel RGB, got {fc:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "runtime-shader-compile")]
fn fixed_dpi_scaled_begin_frame_allocates_scaled_screen_and_presents_to_physical_surface() {
    const VERTEX_COLOR_SHADER: &str = r#"
Shader "Test/FixedDpiVertexColor" {
    SubShader {
        Pass {
            ZWrite Off
            ZTest Always
            Cull Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; float4 color : COLOR; };
            struct v2f { float4 pos : SV_POSITION; float4 color : COLOR; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = float4(v.vertex.xy, 0.5, 1.0);
                o.color = v.color;
                return o;
            }
            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDHLSL
        }
    }
}
"#;
    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "fixed_dpi_scaled_screen",
        &[("FixedDpiVertexColor.shader", VERTEX_COLOR_SHADER)],
        Vec::new(),
    ) else {
        return;
    };

    // 1080x2400 @ 420dpi -> FixedDPI target 320dpi scales by 0.7619 -> 823x1829; test a
    // proportionally scaled screen target (64x142) and verify full-surface physical present.
    assert_eq!(
        crate::surface::presentation_rect((1080, 2400), (823, 1829), false),
        [0.0, 0.0, 1080.0, 2400.0],
        "FixedDPI scaled backbuffer must stretch across the entire physical swapchain"
    );

    let scaled_w = 64u32;
    let scaled_h = 142u32;
    let quad = owned::Mesh {
        positions: vec![
            crate::protocol::Vector3 {
                x: -1.0,
                y: -1.0,
                z: 0.0,
            },
            crate::protocol::Vector3 {
                x: 1.0,
                y: -1.0,
                z: 0.0,
            },
            crate::protocol::Vector3 {
                x: 1.0,
                y: 1.0,
                z: 0.0,
            },
            crate::protocol::Vector3 {
                x: -1.0,
                y: 1.0,
                z: 0.0,
            },
        ],
        normals: vec![],
        tangents: vec![],
        colors: vec![
            crate::protocol::Vector4 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            crate::protocol::Vector4 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
                w: 1.0,
            },
            crate::protocol::Vector4 {
                x: 0.0,
                y: 0.0,
                z: 1.0,
                w: 1.0,
            },
            crate::protocol::Vector4 {
                x: 1.0,
                y: 1.0,
                z: 0.0,
                w: 1.0,
            },
        ],
        uv: Default::default(),
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![crate::protocol::SubMeshPacket {
            index_start: 0,
            index_count: 6,
            base_vertex: 0,
            topology: 0,
        }],
    };
    renderer.apply(Upload::UploadMesh(1, quad));
    let mat = owned::Material {
        shader: "Test/FixedDpiVertexColor".into(),
        render_queue: 2000,
        ..Default::default()
    };
    renderer.apply(Upload::UpdateMaterial(1, mat));

    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: scaled_w as i32,
                screen_height: scaled_h as i32,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::Camera {
                view: IDENTITY,
                projection: IDENTITY,
                flags: 0,
                clip_planes: None,
            },
            Command::SetTarget {
                color: 0,
                depth: commands::NO_TEXTURE,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.0, 0.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: 1,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::EndFrame,
        ]
        .into(),
    );

    let presented = renderer
        .frame
        .presented
        .lock()
        .unwrap()
        .clone()
        .expect("presented frame");
    assert_eq!(
        presented.size,
        (scaled_w, scaled_h),
        "presented backbuffer must allocate at FixedDPI-scaled dimensions"
    );

    let pixels = renderer
        .read_texture(
            0,
            0,
            0,
            [0, 0, scaled_w as i32, scaled_h as i32],
            TextureReadOptions::default(),
        )
        .expect("read scaled screen backbuffer");
    let px = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * scaled_w as usize + x) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    };
    let bottom_left = px(1, 1);
    let bottom_right = px(scaled_w as usize - 2, 1);
    let top_right = px(scaled_w as usize - 2, scaled_h as usize - 2);
    let top_left = px(1, scaled_h as usize - 2);
    assert!(
        bottom_left[0] > 200 && bottom_left[1] < 40 && bottom_left[2] < 40,
        "bottom-left corner should be red, got {bottom_left:?}"
    );
    assert!(
        bottom_right[1] > 200 && bottom_right[0] < 40 && bottom_right[2] < 40,
        "bottom-right corner should be green, got {bottom_right:?}"
    );
    assert!(
        top_right[2] > 200 && top_right[0] < 40 && top_right[1] < 40,
        "top-right corner should be blue, got {top_right:?}"
    );
    assert!(
        top_left[0] > 200 && top_left[1] > 200 && top_left[2] < 40,
        "top-left corner should be yellow, got {top_left:?}"
    );

    // Blit the scaled frame into an UNORM swapchain target; center interpolates the 4 corners
    // to ~(128, 128, 64, 255).
    let blitted = present_blit_pixel(&mut renderer, &presented, wgpu::TextureFormat::Rgba8Unorm);
    assert!(
        blitted[0] > 90 && blitted[1] > 90 && blitted[2] > 30 && blitted[3] == 255,
        "present blit of FixedDPI-scaled frame should produce valid interpolated center pixel, got {blitted:?}"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "runtime-shader-compile")]
fn builtin_cube_uv2_lightmap_samples_single_chart_without_smearing() {
    let shader_src = r#"
Shader "Test/LightmapUv2Sample" {
    Properties {
        _LightmapTex ("Lightmap", 2D) = "white" {}
    }
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _LightmapTex;
            SamplerState sampler_LightmapTex;
            struct appdata {
                float4 vertex : POSITION;
                float2 uv : TEXCOORD0;
                float2 uv2 : TEXCOORD1;
            };
            struct v2f {
                float4 pos : SV_POSITION;
                float2 uv2 : TEXCOORD0;
            };
            v2f vert(appdata v) {
                v2f o;
                o.pos = float4(v.vertex.xy, 0.5, 1.0);
                o.uv2 = v.uv2;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return _LightmapTex.Sample(sampler_LightmapTex, i.uv2);
            }
            ENDHLSL
        }
    }
}
"#;
    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "builtin_cube_uv2_lightmap",
        &[("LightmapUv2Sample.shader", shader_src)],
        Vec::new(),
    ) else {
        return;
    };

    // Build a 60x60 lightmap atlas divided into a 3x2 grid of distinct solid colors.
    // Unity's Cube +Y face uv2 occupies U in [0.0041..0.3097], V in [0.3472..0.6528]
    // (column 0, row 1 -> pure green). Every other cell is a distinct non-green color.
    let atlas_w = 60usize;
    let atlas_h = 60usize;
    let cell_colors: [[u8; 4]; 6] = [
        [255, 0, 0, 255],   // col 0, row 0 (V < 0.333)
        [0, 0, 255, 255],   // col 1, row 0
        [255, 255, 0, 255], // col 2, row 0
        [0, 255, 0, 255],   // col 0, row 1 (U in [0..0.333], V in [0.333..0.667]) -> +Y chart
        [255, 0, 255, 255], // col 1, row 1
        [0, 255, 255, 255], // col 2, row 1
    ];
    let mut atlas_rgba = vec![0u8; atlas_w * atlas_h * 4];
    for y in 0..atlas_h {
        let row = if y < 20 {
            0
        } else if y < 40 {
            1
        } else {
            0
        };
        for x in 0..atlas_w {
            let col = (x / 20).min(2);
            let idx = (y * atlas_w + x) * 4;
            atlas_rgba[idx..idx + 4].copy_from_slice(&cell_colors[row * 3 + col]);
        }
    }
    renderer.apply(Upload::UploadTexture(
        10,
        owned::Texture {
            width: atlas_w as i32,
            height: atlas_h as i32,
            layers: 1,
            mip_count: 1,
            format: 0,
            filter_mode: 0,
            data: atlas_rgba,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        30,
        owned::Texture {
            width: 64,
            height: 64,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));

    let make_face_mesh = |uv2: Vec<crate::protocol::Vector4>| owned::Mesh {
        positions: vec![
            crate::protocol::Vector3 {
                x: -1.0,
                y: -1.0,
                z: 0.0,
            },
            crate::protocol::Vector3 {
                x: 1.0,
                y: -1.0,
                z: 0.0,
            },
            crate::protocol::Vector3 {
                x: 1.0,
                y: 1.0,
                z: 0.0,
            },
            crate::protocol::Vector3 {
                x: -1.0,
                y: 1.0,
                z: 0.0,
            },
        ],
        normals: vec![],
        tangents: vec![],
        colors: vec![],
        uv: [
            vec![
                crate::protocol::Vector4 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 0.0,
                },
                crate::protocol::Vector4 {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0,
                    w: 0.0,
                },
                crate::protocol::Vector4 {
                    x: 1.0,
                    y: 1.0,
                    z: 0.0,
                    w: 0.0,
                },
                crate::protocol::Vector4 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0,
                    w: 0.0,
                },
            ],
            uv2,
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![crate::protocol::SubMeshPacket {
            index_start: 0,
            index_count: 6,
            base_vertex: 0,
            topology: 0,
        }],
    };

    // Mesh 1: Unity Cube +Y face uv2 chart.
    let cube_top_uv2 = vec![
        crate::protocol::Vector4 {
            x: 0.0040557664,
            y: 0.34716424,
            z: 0.0,
            w: 0.0,
        },
        crate::protocol::Vector4 {
            x: 0.3097273,
            y: 0.34716424,
            z: 0.0,
            w: 0.0,
        },
        crate::protocol::Vector4 {
            x: 0.3097273,
            y: 0.65283585,
            z: 0.0,
            w: 0.0,
        },
        crate::protocol::Vector4 {
            x: 0.0040557664,
            y: 0.65283585,
            z: 0.0,
            w: 0.0,
        },
    ];
    renderer.apply(Upload::UploadMesh(1, make_face_mesh(cube_top_uv2)));
    // Mesh 2 (control): missing uv2 causes TEXCOORD1 to alias uv0 [0..1]^2 across all charts.
    renderer.apply(Upload::UploadMesh(2, make_face_mesh(vec![])));

    let mut mat = owned::Material {
        shader: "Test/LightmapUv2Sample".into(),
        ..Default::default()
    };
    mat.properties.push((
        PropName::intern("_LightmapTex"),
        owned::PropertyValue::Texture {
            handle: 10,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    renderer.apply(Upload::UpdateMaterial(1, mat));

    let draw_and_read = |renderer: &mut UnityRenderer, mesh: u64| -> Vec<u8> {
        renderer.execute(
            vec![
                Command::BeginFrame {
                    screen_width: 64,
                    screen_height: 64,
                    color_space: 0,
                    fixed_game_view: false,
                },
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: 0,
                    clip_planes: None,
                },
                Command::SetTarget {
                    color: 30,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.0, 0.0, 0.0, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Draw(commands::Draw {
                    mesh,
                    submesh: 0,
                    material: 1,
                    pass: 0,
                    model: IDENTITY,
                    color: [1.0; 4],
                    main_texture: 0,
                    clip: None,
                    raw_winding: false,
                    flip_winding: false,
                    tint: commands::DrawTint::None,
                    properties: commands::ArenaRange::EMPTY,
                }),
                Command::EndFrame,
            ]
            .into(),
        );
        renderer
            .read_texture(30, 0, 0, [0, 0, 64, 64], TextureReadOptions::default())
            .expect("read lightmap target")
    };

    let with_uv2 = draw_and_read(&mut renderer, 1);
    for p in with_uv2.chunks_exact(4) {
        assert!(
            p[0] < 10 && p[1] > 245 && p[2] < 10,
            "Cube +Y face with Unity uv2 must sample only its green lightmap chart, got {p:?}"
        );
    }

    let without_uv2 = draw_and_read(&mut renderer, 2);
    let non_green = without_uv2
        .chunks_exact(4)
        .filter(|p| p[0] > 200 || p[2] > 200)
        .count();
    assert!(
        non_green > 2000,
        "Control without uv2 must smear across other atlas charts (got only {non_green} non-green pixels)"
    );
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "runtime-shader-compile")]
fn null_main_tex_binds_shader_default_white_with_gray_and_black_controls() {
    let shader_src = r#"
Shader "Test/NullTextureDefaults" {
    Properties {
        _MainTex ("Albedo", 2D) = "white" {}
        _GrayTex ("Gray", 2D) = "gray" {}
        _BlackTex ("Black", 2D) = "black" {}
        _Which ("Which", Float) = 0
    }
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            Texture2D _GrayTex;
            SamplerState sampler_GrayTex;
            Texture2D _BlackTex;
            SamplerState sampler_BlackTex;
            float _Which;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = float4(v.vertex.xy, 0.5, 1.0);
                o.uv = v.uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                if (_Which < 0.5) return _MainTex.Sample(sampler_MainTex, i.uv);
                if (_Which < 1.5) return _GrayTex.Sample(sampler_GrayTex, i.uv);
                return _BlackTex.Sample(sampler_BlackTex, i.uv);
            }
            ENDHLSL
        }
    }
}
"#;
    // Also verify bundle stripping retains the Properties defaults for standalone bundles.
    let stripped = unbound_shaders::bundle::strip_shaderlab_for_bundle(shader_src);
    assert!(
        stripped.contains("\"white\""),
        "stripped shader must preserve white default: {stripped}"
    );
    assert!(
        stripped.contains("\"gray\""),
        "stripped shader must preserve gray default: {stripped}"
    );
    assert!(
        stripped.contains("\"black\""),
        "stripped shader must preserve black default: {stripped}"
    );

    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "null_main_tex_defaults",
        &[("NullTextureDefaults.shader", shader_src)],
        Vec::new(),
    ) else {
        return;
    };
    renderer.apply(Upload::UploadMesh(1, fullscreen_quad_mesh()));
    renderer.apply(Upload::UploadTexture(
        30,
        owned::Texture {
            width: 32,
            height: 32,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));

    let sample_default = |renderer: &mut UnityRenderer, mat_id: u64, which: f32| -> [u8; 4] {
        // Explicitly bind null handle 0 on _MainTex / _GrayTex / _BlackTex, matching a
        // material whose serialized texture m_Texture has fileID: 0.
        let mut mat = owned::Material {
            shader: "Test/NullTextureDefaults".into(),
            ..Default::default()
        };
        mat.properties.push((
            PropName::intern("_MainTex"),
            owned::PropertyValue::Texture {
                handle: 0,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        mat.properties.push((
            PropName::intern("_GrayTex"),
            owned::PropertyValue::Texture {
                handle: 0,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        mat.properties.push((
            PropName::intern("_BlackTex"),
            owned::PropertyValue::Texture {
                handle: 0,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        mat.properties.push((
            PropName::intern("_Which"),
            owned::PropertyValue::Float(which),
        ));
        renderer.apply(Upload::UpdateMaterial(mat_id, mat));
        renderer.execute(
            vec![
                Command::BeginFrame {
                    screen_width: 32,
                    screen_height: 32,
                    color_space: 0,
                    fixed_game_view: false,
                },
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: 0,
                    clip_planes: None,
                },
                Command::SetTarget {
                    color: 30,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.5, 0.0, 0.5, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Draw(commands::Draw {
                    mesh: 1,
                    submesh: 0,
                    material: mat_id,
                    pass: 0,
                    model: IDENTITY,
                    color: [1.0; 4],
                    main_texture: 0,
                    clip: None,
                    raw_winding: false,
                    flip_winding: false,
                    tint: commands::DrawTint::None,
                    properties: commands::ArenaRange::EMPTY,
                }),
                Command::EndFrame,
            ]
            .into(),
        );
        let px = renderer
            .read_texture(30, 0, 0, [0, 0, 32, 32], TextureReadOptions::default())
            .expect("read default texture target");
        let center = (16 * 32 + 16) * 4;
        [px[center], px[center + 1], px[center + 2], px[center + 3]]
    };

    let white_px = sample_default(&mut renderer, 1, 0.0);
    let gray_px = sample_default(&mut renderer, 2, 1.0);
    let black_px = sample_default(&mut renderer, 3, 2.0);
    assert_eq!(
        [white_px[0], white_px[1], white_px[2]],
        [255, 255, 255],
        "null _MainTex with \"white\" default must sample solid white, got {white_px:?}"
    );
    assert!(
        (124..=132).contains(&gray_px[0])
            && (124..=132).contains(&gray_px[1])
            && (124..=132).contains(&gray_px[2]),
        "null _GrayTex with \"gray\" default must sample neutral gray, got {gray_px:?}"
    );
    assert_eq!(
        [black_px[0], black_px[1], black_px[2]],
        [0, 0, 0],
        "null _BlackTex with \"black\" default must sample black, got {black_px:?}"
    );
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "runtime-shader-compile")]
fn gamma_legacy_diffuse_tint_and_sh_ambient_readback() {
    let shader_src = r#"
Shader "Test/GammaDiffuseAndSH" {
    Properties {
        _MainTex ("Albedo", 2D) = "white" {}
        _Color ("Color", Color) = (1, 1, 1, 1)
        _Mode ("Mode", Float) = 0
        _NormalY ("NormalY", Float) = 1
    }
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            float4 _Color;
            float _Mode;
            float _NormalY;
            float4 unity_SHAr;
            float4 unity_SHAg;
            float4 unity_SHAb;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = float4(v.vertex.xy, 0.5, 1.0);
                o.uv = v.uv;
                return o;
            }
            float3 linear_to_gamma(float3 linRGB) {
                linRGB = max(linRGB, float3(0.0, 0.0, 0.0));
                return max(1.055 * pow(linRGB, float3(0.416666667, 0.416666667, 0.416666667)) - 0.055, 0.0);
            }
            float4 frag(v2f i) : SV_Target {
                if (_Mode < 0.5) {
                    float4 tex = _MainTex.Sample(sampler_MainTex, i.uv);
                    return float4(tex.rgb * _Color.rgb, 1.0);
                }
                float4 n = float4(0.0, _NormalY, 0.0, 1.0);
                float3 sh = float3(dot(unity_SHAr, n), dot(unity_SHAg, n), dot(unity_SHAb, n));
                #ifdef UNITY_COLORSPACE_GAMMA
                    sh = linear_to_gamma(sh);
                #endif
                return float4(sh, 1.0);
            }
            ENDHLSL
        }
    }
}
"#;
    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "gamma_diffuse_and_sh",
        &[("GammaDiffuseAndSH.shader", shader_src)],
        Vec::new(),
    ) else {
        return;
    };
    renderer.apply(Upload::UploadMesh(1, fullscreen_quad_mesh()));
    // Neutral gray 2x2 texture (140/255) representing a color atlas texel.
    let mut gray_tex = Vec::with_capacity(2 * 2 * 4);
    for _ in 0..4 {
        gray_tex.extend_from_slice(&[140, 140, 140, 255]);
    }
    renderer.apply(Upload::UploadTexture(
        20,
        owned::Texture {
            width: 2,
            height: 2,
            layers: 1,
            mip_count: 1,
            format: 0,
            data: gray_tex,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        30,
        owned::Texture {
            width: 32,
            height: 32,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));

    let draw_case = |renderer: &mut UnityRenderer,
                     mat_id: u64,
                     color_space: i32,
                     camera_flags: u32,
                     mode: f32,
                     color: [f32; 4],
                     normal_y: f32|
     -> [u8; 4] {
        let mut mat = owned::Material {
            shader: "Test/GammaDiffuseAndSH".into(),
            ..Default::default()
        };
        mat.properties.push((
            PropName::intern("_MainTex"),
            owned::PropertyValue::Texture {
                handle: 20,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        mat.properties.push((
            PropName::intern("_Color"),
            owned::PropertyValue::Vector(color),
        ));
        mat.properties
            .push((PropName::intern("_Mode"), owned::PropertyValue::Float(mode)));
        mat.properties.push((
            PropName::intern("_NormalY"),
            owned::PropertyValue::Float(normal_y),
        ));
        renderer.apply(Upload::UpdateMaterial(mat_id, mat));
        renderer.execute(
            vec![
                Command::BeginFrame {
                    screen_width: 32,
                    screen_height: 32,
                    color_space,
                    fixed_game_view: false,
                },
                Command::Global(
                    PropName::intern("unity_SHAr"),
                    owned::PropertyValue::Vector([0.0, 0.12, 0.0, 0.25]),
                ),
                Command::Global(
                    PropName::intern("unity_SHAg"),
                    owned::PropertyValue::Vector([0.0, 0.08, 0.0, 0.20]),
                ),
                Command::Global(
                    PropName::intern("unity_SHAb"),
                    owned::PropertyValue::Vector([0.0, 0.04, 0.0, 0.15]),
                ),
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: camera_flags,
                    clip_planes: None,
                },
                Command::SetTarget {
                    color: 30,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.0, 0.0, 0.0, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Draw(commands::Draw {
                    mesh: 1,
                    submesh: 0,
                    material: mat_id,
                    pass: 0,
                    model: IDENTITY,
                    color: [1.0; 4],
                    main_texture: 0,
                    clip: None,
                    raw_winding: false,
                    flip_winding: false,
                    tint: commands::DrawTint::None,
                    properties: commands::ArenaRange::EMPTY,
                }),
                Command::EndFrame,
            ]
            .into(),
        );
        let px = renderer
            .read_texture(30, 0, 0, [0, 0, 32, 32], TextureReadOptions::default())
            .expect("read gamma diffuse/SH target");
        let center = (16 * 32 + 16) * 4;
        [px[center], px[center + 1], px[center + 2], px[center + 3]]
    };

    // 1. Legacy textured diffuse tint (0.5882353) vs white override control (1.0) in Gamma space.
    let legacy_tinted = draw_case(
        &mut renderer,
        1,
        0,
        0,
        0.0,
        [0.5882353, 0.5882353, 0.5882353, 1.0],
        1.0,
    );
    let white_control = draw_case(&mut renderer, 2, 0, 0, 0.0, [1.0, 1.0, 1.0, 1.0], 1.0);
    assert!(
        (80..=85).contains(&legacy_tinted[0])
            && (80..=85).contains(&legacy_tinted[1])
            && (80..=85).contains(&legacy_tinted[2]),
        "legacy diffuse tint 0.588 on 140/255 albedo must read back ~82, got {legacy_tinted:?}"
    );
    assert!(
        (138..=142).contains(&white_control[0])
            && (138..=142).contains(&white_control[1])
            && (138..=142).contains(&white_control[2]),
        "white diffuse control on 140/255 albedo must read back ~140, got {white_control:?}"
    );

    // 2. Gamma-space ShadeSH9 (UNITY_COLORSPACE_GAMMA defined):
    //    n=(0,+1,0) -> linear (0.37, 0.28, 0.19) -> gamma ~(164, 145, 121)
    //    n=(0,-1,0) -> linear (0.13, 0.12, 0.11) -> gamma ~(101, 98, 94)
    let sh_up_gamma = draw_case(&mut renderer, 3, 0, 0, 1.0, [1.0; 4], 1.0);
    let sh_down_gamma = draw_case(&mut renderer, 4, 0, 0, 1.0, [1.0; 4], -1.0);
    assert!(
        (sh_up_gamma[0] as i32 - 164).abs() <= 2
            && (sh_up_gamma[1] as i32 - 145).abs() <= 2
            && (sh_up_gamma[2] as i32 - 121).abs() <= 2,
        "Gamma SH upper hemisphere must match LinearToGammaSpace(0.37,0.28,0.19)~(164,145,121), got {sh_up_gamma:?}"
    );
    assert!(
        (sh_down_gamma[0] as i32 - 101).abs() <= 2
            && (sh_down_gamma[1] as i32 - 98).abs() <= 2
            && (sh_down_gamma[2] as i32 - 94).abs() <= 2,
        "Gamma SH lower hemisphere must match LinearToGammaSpace(0.13,0.12,0.11)~(101,98,94), got {sh_down_gamma:?}"
    );

    // 3. Controls in Linear color space (color_space == 1, UNITY_COLORSPACE_GAMMA undefined):
    //    - sRGB RT encodes linear (0.37, 0.28, 0.19) once -> ~(164, 144, 121), not double-gamma.
    //    - NO_SRGB_WRITE RT stores raw linear (0.37, 0.28, 0.19) -> ~(94, 71, 48).
    let sh_up_linear_srgb = draw_case(&mut renderer, 5, 1, 0, 1.0, [1.0; 4], 1.0);
    assert!(
        (sh_up_linear_srgb[0] as i32 - 164).abs() <= 2
            && (sh_up_linear_srgb[1] as i32 - 144).abs() <= 2
            && (sh_up_linear_srgb[2] as i32 - 121).abs() <= 2,
        "Linear SH into sRGB RT must encode once ~(164,144,121) without double-gamma, got {sh_up_linear_srgb:?}"
    );
    let sh_up_linear_raw = draw_case(
        &mut renderer,
        6,
        1,
        commands::camera::NO_SRGB_WRITE,
        1.0,
        [1.0; 4],
        1.0,
    );
    assert!(
        (sh_up_linear_raw[0] as i32 - 94).abs() <= 2
            && (sh_up_linear_raw[1] as i32 - 71).abs() <= 2
            && (sh_up_linear_raw[2] as i32 - 48).abs() <= 2,
        "Linear SH with NO_SRGB_WRITE must skip LinearToGammaSpace and read ~(94,71,48), got {sh_up_linear_raw:?}"
    );
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn deferred_fullscreen_quad_raw_winding_not_culled_when_camera_looks_away_from_origin() {
    // Mirrors `Hidden/Internal-DeferredReflections` Pass 0/1: default `Cull Back`, clip-space quad
    // drawn with `model = (P * V)^-1` so `UnityObjectToClipPos(v) = P * V * model * v = v`.
    // When the camera sits off-origin looking away from (0,0,0), `det(upper3x3((P * V)^-1)) < 0`.
    // Without `raw_winding: true`, the executor treats the negative upper-3x3 determinant as a
    // mirrored transform and flips front-face winding, backface-culling 100% of the quad.
    let shader_src = r#"Shader "UnboundTest/DeferredQuadCullBack" {
    SubShader {
        Pass {
            ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4x4 unity_ObjectToWorld;
            float4x4 unity_MatrixVP;
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = mul(unity_MatrixVP, mul(unity_ObjectToWorld, float4(v.vertex.xyz, 1.0)));
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return float4(0.2, 0.6, 1.0, 1.0);
            }
            ENDHLSL
        }
    }
}
"#;
    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "deferred_quad_raw_winding",
        &[("DeferredQuadCullBack.shader", shader_src)],
        Vec::new(),
    ) else {
        return;
    };

    // Clip-space quad matching FrameBuilder.MotionQuad (`s_QuadPositions` + `s_QuadTriangles`),
    // front-facing in CW (Unity's default front face under Y-flipped clip space).
    use crate::protocol::{SubMeshPacket, Vector3};
    let quad = owned::Mesh {
        positions: vec![
            Vector3 {
                x: -1.0,
                y: -1.0,
                z: 0.5,
            },
            Vector3 {
                x: -1.0,
                y: 1.0,
                z: 0.5,
            },
            Vector3 {
                x: 1.0,
                y: 1.0,
                z: 0.5,
            },
            Vector3 {
                x: 1.0,
                y: -1.0,
                z: 0.5,
            },
        ],
        normals: vec![],
        tangents: vec![],
        colors: vec![],
        uv: Default::default(),
        indices: vec![0, 1, 2, 2, 3, 0],
        submeshes: vec![SubMeshPacket {
            index_start: 0,
            index_count: 6,
            base_vertex: 0,
            topology: 0,
        }],
        ..Default::default()
    };
    renderer.apply(Upload::UploadMesh(1, quad));
    renderer.apply(Upload::UploadTexture(
        30,
        owned::Texture {
            width: 32,
            height: 32,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        1,
        owned::Material {
            shader: "UnboundTest/DeferredQuadCullBack".into(),
            ..Default::default()
        },
    ));

    // Off-origin camera looking away from world origin (0,0,0): eye = (-15, 3, 10), target = (-25, -3, 0).
    let normalize = |v: [f64; 3]| -> [f64; 3] {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let cross = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let dot = |a: [f64; 3], b: [f64; 3]| -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] };
    let eye = [-15.0_f64, 3.0, 10.0];
    let target = [-25.0_f64, -3.0, 0.0];
    let f = normalize([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
    // Unity world space is left-handed (+X right = cross(+Y, +Z_fwd)), while Camera.worldToCameraMatrix
    // maps into right-handed camera space (-Z forward), so det(view) = -1.
    let s = normalize(cross([0.0, 1.0, 0.0], f));
    let u = cross(f, s);
    // Column-major Unity worldToCameraMatrix.
    let view_d: [f64; 16] = [
        s[0],
        u[0],
        -f[0],
        0.0,
        s[1],
        u[1],
        -f[1],
        0.0,
        s[2],
        u[2],
        -f[2],
        0.0,
        -dot(s, eye),
        -dot(u, eye),
        dot(f, eye),
        1.0,
    ];
    let near = 0.1_f64;
    let far = 100.0_f64;
    let fy = 1.0 / (60.0_f64.to_radians() * 0.5).tan();
    // Unity camera projection matrix (unflipped Y; the renderer applies target Y convention).
    let proj_d: [f64; 16] = [
        fy,
        0.0,
        0.0,
        0.0,
        0.0,
        fy,
        0.0,
        0.0,
        0.0,
        0.0,
        -(far + near) / (far - near),
        -1.0,
        0.0,
        0.0,
        -(2.0 * far * near) / (far - near),
        0.0,
    ];
    // Column-major 4x4 multiply: vp = proj * view.
    let mut vp = [0.0_f64; 16];
    for c in 0..4 {
        for r in 0..4 {
            vp[c * 4 + r] = (0..4).map(|k| proj_d[k * 4 + r] * view_d[c * 4 + k]).sum();
        }
    }
    // Gauss-Jordan 4x4 inverse of column-major `vp`.
    let mut a = [[0.0_f64; 8]; 4];
    for r in 0..4 {
        for c in 0..4 {
            a[r][c] = vp[c * 4 + r];
        }
        a[r][4 + r] = 1.0;
    }
    for i in 0..4 {
        let mut pivot = i;
        for r in (i + 1)..4 {
            if a[r][i].abs() > a[pivot][i].abs() {
                pivot = r;
            }
        }
        a.swap(i, pivot);
        let div = a[i][i];
        for c in 0..8 {
            a[i][c] /= div;
        }
        for r in 0..4 {
            if r != i {
                let factor = a[r][i];
                for c in 0..8 {
                    a[r][c] -= factor * a[i][c];
                }
            }
        }
    }
    let mut m = [0.0_f32; 16];
    for c in 0..4 {
        for r in 0..4 {
            m[c * 4 + r] = a[r][4 + c] as f32;
        }
    }
    let view: [f32; 16] = view_d.map(|v| v as f32);
    let proj: [f32; 16] = proj_d.map(|v| v as f32);
    let det3 = m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2])
        + m[8] * (m[1] * m[6] - m[5] * m[2]);
    assert!(
        det3 < -1e-4,
        "test camera looking away from origin must yield det(upper3x3((P*V)^-1)) < 0, got {det3}"
    );

    let draw_with = |renderer: &mut UnityRenderer, raw_winding: bool| -> [u8; 4] {
        renderer.execute(
            vec![
                Command::BeginFrame {
                    screen_width: 32,
                    screen_height: 32,
                    color_space: 0,
                    fixed_game_view: false,
                },
                Command::Camera {
                    view,
                    projection: proj,
                    flags: 0,
                    clip_planes: None,
                },
                Command::SetTarget {
                    color: 30,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.0, 0.0, 0.0, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Draw(commands::Draw {
                    mesh: 1,
                    submesh: 0,
                    material: 1,
                    pass: 0,
                    model: m,
                    color: [1.0; 4],
                    main_texture: 0,
                    clip: None,
                    raw_winding,
                    flip_winding: false,
                    tint: commands::DrawTint::None,
                    properties: commands::ArenaRange::EMPTY,
                }),
                Command::EndFrame,
            ]
            .into(),
        );
        let px = renderer
            .read_texture(30, 0, 0, [0, 0, 32, 32], TextureReadOptions::default())
            .expect("read deferred quad target");
        let center = (16 * 32 + 16) * 4;
        [px[center], px[center + 1], px[center + 2], px[center + 3]]
    };

    let fixed_px = draw_with(&mut renderer, true);
    let culled_px = draw_with(&mut renderer, false);
    assert!(
        (fixed_px[0] as i32 - 51).abs() <= 2
            && (fixed_px[1] as i32 - 153).abs() <= 2
            && (fixed_px[2] as i32 - 255).abs() <= 2,
        "raw_winding=true must draw the clip-space quad ~(51,153,255), got {fixed_px:?}"
    );
    assert_eq!(
        culled_px,
        [0, 0, 0, 255],
        "control: raw_winding=false on det3<0 inverse-VP quad must reproduce backface culling"
    );
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "runtime-shader-compile")]
fn grab_pass_named_grab_texture_shares_single_capture_per_camera_while_unnamed_re_grabs() {
    let mk_shader = |name: &str, grab_decl: &str| {
        format!(
            r#"
Shader "Test/{name}" {{
    SubShader {{
        {grab_decl}
        Pass {{
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _GrabTexture;
            SamplerState sampler_GrabTexture;
            struct appdata {{ float4 vertex : POSITION; float2 uv : TEXCOORD0; }};
            struct v2f {{ float4 pos : SV_POSITION; float2 uv : TEXCOORD0; }};
            v2f vert(appdata v) {{
                v2f o;
                o.pos = float4(v.vertex.xy, 0.5, 1.0);
                o.uv = v.uv;
                return o;
            }}
            float4 frag(v2f i) : SV_Target {{
                float4 bg = _GrabTexture.Sample(sampler_GrabTexture, i.uv);
                return float4(saturate(bg.rgb + float3(0.4, 0.4, 0.4)), 1.0);
            }}
            ENDHLSL
        }}
    }}
}}
"#
        )
    };
    let named_src = mk_shader("NamedGrabDefault", r#"GrabPass { "_GrabTexture" }"#);
    let unnamed_src = mk_shader("UnnamedGrabDefault", "GrabPass { }");
    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "grab_pass_named_vs_unnamed",
        &[
            ("NamedGrabDefault.shader", named_src.as_str()),
            ("UnnamedGrabDefault.shader", unnamed_src.as_str()),
        ],
        Vec::new(),
    ) else {
        return;
    };

    renderer.apply(Upload::UploadMesh(1, fullscreen_quad_mesh()));
    renderer.apply(Upload::UploadTexture(
        30,
        owned::Texture {
            width: 32,
            height: 32,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        1,
        owned::Material {
            shader: "Test/NamedGrabDefault".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        2,
        owned::Material {
            shader: "Test/UnnamedGrabDefault".into(),
            ..Default::default()
        },
    ));

    let make_draw = |material: u64| {
        Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material,
            pass: -1,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        })
    };

    let run_two_draws =
        |renderer: &mut UnityRenderer, material: u64, second_camera: bool| -> Vec<u8> {
            let mut cmds = vec![
                Command::BeginFrame {
                    screen_width: 32,
                    screen_height: 32,
                    color_space: 0,
                    fixed_game_view: false,
                },
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: 0,
                    clip_planes: None,
                },
                Command::SetTarget {
                    color: 30,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.1, 0.1, 0.2, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                make_draw(material),
            ];
            if second_camera {
                cmds.push(Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: 0,
                    clip_planes: None,
                });
                cmds.push(Command::SetTarget {
                    color: 30,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                });
            }
            cmds.push(make_draw(material));
            cmds.push(Command::EndFrame);
            renderer.execute(cmds.into());
            renderer
                .read_texture(30, 0, 0, [0, 0, 32, 32], TextureReadOptions::default())
                .expect("read grab pass target")
        };

    let assert_uniform_tiles = |px: &[u8], expected: [u8; 3], label: &str| {
        let mut global_max = 0i32;
        for ty in 0..4usize {
            for tx in 0..4usize {
                let mut tile_max = 0i32;
                for y in (ty * 8)..((ty + 1) * 8) {
                    for x in (tx * 8)..((tx + 1) * 8) {
                        let o = (y * 32 + x) * 4;
                        for c in 0..3 {
                            let d = (px[o + c] as i32 - expected[c] as i32).abs();
                            tile_max = tile_max.max(d);
                            global_max = global_max.max(d);
                        }
                    }
                }
                assert!(
                    tile_max <= 2,
                    "{label}: tile ({tx},{ty}) max diff {tile_max} > 2 vs expected {expected:?}"
                );
            }
        }
        assert!(global_max <= 2, "{label}: global max diff {global_max} > 2");
    };

    // 1. Named GrabPass { "_GrabTexture" } grabs once per camera render:
    //    Both overlapping draws sample clear (0.1, 0.1, 0.2) and output (0.5, 0.5, 0.6) ~= (128, 128, 153).
    let named_px = run_two_draws(&mut renderer, 1, false);
    assert_uniform_tiles(
        &named_px,
        [128, 128, 153],
        "named GrabPass { \"_GrabTexture\" }",
    );

    // 2. Control: Unnamed GrabPass {} grabs before every draw:
    //    Draw 1 outputs (0.5, 0.5, 0.6); draw 2 re-grabs it and outputs (0.9, 0.9, 1.0) ~= (230, 230, 255).
    let unnamed_px = run_two_draws(&mut renderer, 2, false);
    assert_uniform_tiles(&unnamed_px, [230, 230, 255], "unnamed GrabPass {} control");

    // 3. Control: A new Camera resets per-camera named grab cache, so draw 2 re-grabs (0.5, 0.5, 0.6)
    //    and outputs (0.9, 0.9, 1.0) ~= (230, 230, 255).
    let second_cam_px = run_two_draws(&mut renderer, 1, true);
    assert_uniform_tiles(
        &second_cam_px,
        [230, 230, 255],
        "named GrabPass across second camera control",
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[cfg(feature = "runtime-shader-compile")]
#[test]
fn nested_include_reload_updates_live_pixels_and_preserves_unrelated_variants() {
    for extension in ["inc", "h", "hlslinc", "hlsl", "cginc", "custom"] {
        check_live_include_pixels(extension);
    }
}

#[cfg(feature = "runtime-shader-compile")]
fn check_live_include_pixels(extension: &str) {
    let leaf = format!("Nested.{extension}");
    let outer = format!("#include \"{leaf}\"\n");
    let source = r#"Shader "Test/LiveInclude" {
SubShader { Pass {
    Cull Off ZWrite Off ZTest Always
    HLSLPROGRAM
    #pragma vertex V
    #pragma fragment F
    #include "Outer.cginc"
    float4 V(float4 p : POSITION) : SV_POSITION { return float4(p.xy, 0.5, 1); }
    float4 F() : SV_Target { return TINT; }
    ENDHLSL
} }
}"#;
    let control = source
        .replace("LiveInclude", "Unaffected")
        .replace("#include \"Outer.cginc\"", "#define TINT float4(1,1,1,1)");
    let Some((mut renderer, _lock, dir)) = test_renderer_with_shaders(
        "live_include",
        &[
            ("Live.shader", source),
            ("Other.shader", &control),
            ("Outer.cginc", &outer),
            (&leaf, "#define TINT float4(1,0,0,1)\n"),
        ],
        vec![],
    ) else {
        eprintln!("no headless GPU adapter");
        return;
    };
    renderer.apply(Upload::UploadMesh(1, fullscreen_quad_mesh()));
    renderer.apply(Upload::UploadTexture(
        30,
        owned::Texture {
            width: 8,
            height: 8,
            layers: 1,
            mip_count: 1,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    for (id, name) in [(1, "Test/LiveInclude"), (2, "Test/Unaffected")] {
        renderer.apply(Upload::UpdateMaterial(
            id,
            owned::Material {
                shader: name.into(),
                ..Default::default()
            },
        ));
    }
    let draw = |r: &mut UnityRenderer, material| {
        r.execute(
            vec![
                Command::BeginFrame {
                    screen_width: 8,
                    screen_height: 8,
                    color_space: 0,
                    fixed_game_view: false,
                },
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    flags: 0,
                    clip_planes: None,
                },
                Command::SetTarget {
                    color: 30,
                    depth: commands::NO_TEXTURE,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.0; 4],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Draw(commands::Draw {
                    mesh: 1,
                    submesh: 0,
                    material,
                    pass: 0,
                    model: IDENTITY,
                    color: [1.0; 4],
                    main_texture: 0,
                    clip: None,
                    raw_winding: false,
                    flip_winding: false,
                    tint: commands::DrawTint::None,
                    properties: commands::ArenaRange::EMPTY,
                }),
                Command::EndFrame,
            ]
            .into(),
        );
        r.read_texture(30, 0, 0, [0, 0, 8, 8], TextureReadOptions::default())
            .unwrap()
    };
    assert_eq!(draw(&mut renderer, 1), [255, 0, 0, 255].repeat(64));
    let white = draw(&mut renderer, 2);
    assert_eq!(white, [255; 4].repeat(64));
    let masks = renderer.material_stream_masks();
    std::fs::write(dir.join("Unused.h"), "// unused").unwrap();
    assert!(!renderer.refresh_shader_includes(None, &[]));
    assert!(masks.read().unwrap().contains_key(&1));
    let file = dir.join(leaf);
    for tint in [Some("0,1,0,1"), None, Some("0,0,1,1")] {
        match tint {
            Some(rgb) => std::fs::write(&file, format!("#define TINT float4({rgb})\n")).unwrap(),
            None => std::fs::remove_file(&file).unwrap(),
        }
        assert!(
            renderer.refresh_shader_includes(
                Some(&std::collections::HashSet::from([file.clone()])),
                &[]
            )
        );
        // The dependent shader must publish its new streams before packing can omit any.
        assert!(!masks.read().unwrap().contains_key(&1));
        assert_eq!(
            renderer
                .shaders
                .compiled
                .prepared_counts("Test/Unaffected")
                .0,
            1
        );
        assert_eq!(draw(&mut renderer, 2), white);
        let live = draw(&mut renderer, 1);
        renderer.invalidate_shaders();
        assert_eq!(
            live,
            draw(&mut renderer, 1),
            "clean frame differs for {tint:?}"
        );
        match tint {
            Some("0,1,0,1") => assert_eq!(live, [0, 255, 0, 255].repeat(64)),
            None => assert_ne!(live, [0, 255, 0, 255].repeat(64)),
            _ => assert_eq!(live, [0, 0, 255, 255].repeat(64)),
        }
        assert_eq!(draw(&mut renderer, 2), white);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(feature = "runtime-shader-compile")]
fn direct_swapchain_pixel_parity_and_fallback_controls() {
    // Asymmetric shader (X/Y gradient + UV color) so any Y-flip or sRGB/linear mismatch fails
    // immediately on 2x2 tile diff.
    let solid_shader = r#"
Shader "Test/DirectSwapchainGrad" {
    SubShader {
        Pass {
            Cull Off ZWrite On ZTest LEqual
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = float4(v.vertex.xy, 0.5, 1.0);
                o.uv = v.uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return float4(i.uv.x * 0.8 + 0.1, i.uv.y * 0.7 + 0.15, 0.35, 1.0);
            }
            ENDHLSL
        }
    }
}
"#;
    let grab_shader = r#"
Shader "Test/DirectSwapchainGrab" {
    SubShader {
        GrabPass { "_GrabTexture" }
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _GrabTexture;
            SamplerState sampler_GrabTexture;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = float4(v.vertex.xy, 0.5, 1.0);
                o.uv = v.uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return _GrabTexture.Sample(sampler_GrabTexture, i.uv);
            }
            ENDHLSL
        }
    }
}
"#;

    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "direct_swapchain_parity",
        &[
            ("DirectSwapchainGrad.shader", solid_shader),
            ("DirectSwapchainGrab.shader", grab_shader),
        ],
        Vec::new(),
    ) else {
        return;
    };

    renderer.apply(Upload::UploadMesh(1, fullscreen_quad_mesh()));
    renderer.apply(Upload::UpdateMaterial(
        1,
        owned::Material {
            shader: "Test/DirectSwapchainGrad".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        2,
        owned::Material {
            shader: "Test/DirectSwapchainGrab".into(),
            ..Default::default()
        },
    ));

    let make_frame = |color_space: i32, material: u64| -> CommandBatch {
        vec![
            Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space,
                fixed_game_view: false,
            },
            Command::Camera {
                view: IDENTITY,
                projection: IDENTITY,
                flags: 0,
                clip_planes: None,
            },
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR | commands::clear::DEPTH,
                color: [0.1, 0.2, 0.3, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::EndFrame,
        ]
        .into()
    };

    let readback_tex = |renderer: &UnityRenderer, tex: &wgpu::Texture| -> Vec<u8> {
        let buf = renderer.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("direct swapchain parity readback"),
            size: 256 * 8,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = renderer
            .gpu
            .device
            .create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(8),
                },
            },
            wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        renderer.gpu.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = renderer
            .gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mut out = Vec::with_capacity(8 * 8 * 4);
        for y in 0..8 {
            out.extend_from_slice(&data[y * 256..y * 256 + 8 * 4]);
        }
        drop(data);
        buf.unmap();
        out
    };

    let max_tile_2x2_diff = |a: &[u8], b: &[u8]| -> u8 {
        assert_eq!(a.len(), b.len());
        let mut max_diff = 0u8;
        for ty in (0..8).step_by(2) {
            for tx in (0..8).step_by(2) {
                for dy in 0..2 {
                    for dx in 0..2 {
                        let off = ((ty + dy) * 8 + (tx + dx)) * 4;
                        for ch in 0..4 {
                            max_diff = max_diff.max(a[off + ch].abs_diff(b[off + ch]));
                        }
                    }
                }
            }
        }
        max_diff
    };

    // 1. Direct-to-swapchain parity in BOTH Gamma (0) and Linear (1) color spaces.
    //    First, verify COLOR-only clear on a freshly allocated `screen_depth` under non-reversed-Z
    //    (`depth(1.0) == 1.0`): without initial far-plane depth clear, `ZTest LEqual` at z = 0.5
    //    would fail against uninitialized `0.0` depth!
    {
        let prev_reversed_z = renderer.gpu.conventions.reversed_z;
        renderer.gpu.conventions.reversed_z = false;
        let color_only_batch: CommandBatch = vec![
            Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::Camera {
                view: IDENTITY,
                projection: IDENTITY,
                flags: 0,
                clip_planes: None,
            },
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.0, 0.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: 1,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::EndFrame,
        ]
        .into();
        let plan = renderer
            .plan_direct_swapchain(&color_only_batch, 1)
            .expect("COLOR-only fullscreen clear frame must plan direct-to-swapchain");
        let direct_tex = renderer
            .gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("mock swapchain fresh depth"),
                size: wgpu::Extent3d {
                    width: 8,
                    height: 8,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: plan.expected_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
        renderer.set_direct_swapchain_target(Some(DirectSwapchainTarget {
            view: direct_tex.create_view(&Default::default()),
            format: plan.expected_format,
            size: (8, 8),
        }));
        renderer.execute(color_only_batch);
        let px = readback_tex(&renderer, &direct_tex);
        // Gradient quad (`frag` outputs `b = 0.35` -> ~89) must pass `ZTest LEqual` at z = 0.5
        // rather than failing against uninitialized 0.0 depth (which would leave black `b = 0`).
        assert!(
            px[2] > 60,
            "fresh screen_depth on COLOR-only direct frame must clear to far plane so ZTest LEqual passes (got pixel {:?})",
            &px[0..4]
        );
        renderer.gpu.conventions.reversed_z = prev_reversed_z;
    }

    let mut direct_pixels = [Vec::new(), Vec::new()];
    for color_space in [0i32, 1i32] {
        let batch = make_frame(color_space, 1);
        let plan = renderer
            .plan_direct_swapchain(&batch, 1)
            .expect("eligible frame must plan direct-to-swapchain");
        assert_eq!(plan.size, (8, 8));
        assert_eq!(plan.color_space, color_space);

        let direct_tex = renderer
            .gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("mock swapchain"),
                size: wgpu::Extent3d {
                    width: 8,
                    height: 8,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: plan.expected_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
        renderer.set_direct_swapchain_target(Some(DirectSwapchainTarget {
            view: direct_tex.create_view(&Default::default()),
            format: plan.expected_format,
            size: (8, 8),
        }));
        renderer.execute(batch);
        // Zero offscreen `ScreenTarget::texture` allocations while direct-to-swapchain is used.
        assert!(
            renderer.targets.screens.iter().all(Option::is_none),
            "direct-to-swapchain must not allocate offscreen ScreenTarget color ring"
        );
        assert!(renderer.targets.direct_swapchain.is_none());
        direct_pixels[color_space as usize] = readback_tex(&renderer, &direct_tex);
    }

    // 2. Controls: every ineligible command pattern MUST reject direct-to-swapchain cleanly
    //    with exact static guard reasons.
    // 2a. GrabPass material drawn to screen `0`.
    assert_eq!(
        renderer.plan_direct_swapchain(&make_frame(0, 2), 1),
        Err("grab_pass"),
        "GrabPass on screen 0 must fall back to offscreen"
    );
    // 2a-2. Bottom-up screen conventions (`!top_down(true)`, e.g. desktop OpenGL Core).
    {
        let prev_top_down = renderer.gpu.conventions.screen_top_down;
        renderer.gpu.conventions.screen_top_down = false;
        assert_eq!(
            renderer.plan_direct_swapchain(&make_frame(0, 1), 1),
            Err("non_top_down"),
            "bottom-up screen conventions must not use direct-to-swapchain"
        );
        renderer.gpu.conventions.screen_top_down = prev_top_down;
    }
    // 2b. Missing full-screen color clear (CameraClearFlags.Depth / Nothing).
    let no_color_clear: CommandBatch = vec![
        Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        },
        Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        },
        Command::Clear {
            flags: commands::clear::DEPTH,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        },
        Command::EndFrame,
    ]
    .into();
    assert_eq!(
        renderer.plan_direct_swapchain(&no_color_clear, 1),
        Err("no_fullscreen_overwrite")
    );

    // 2c. Partial viewport clear before full clear.
    let partial_clear: CommandBatch = vec![
        Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        },
        Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        },
        Command::Viewport([0.0, 0.0, 4.0, 8.0]),
        Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        },
        Command::EndFrame,
    ]
    .into();
    assert_eq!(
        renderer.plan_direct_swapchain(&partial_clear, 1),
        Err("partial_clear")
    );

    // 2d. `fixed_game_view`, `ViewportTag(true)`, `NO_SRGB_WRITE`, `CopyTexture` from screen 0,
    //     `ResolveTexture` touching 0, `ResolveFramebuffer` with `screen_rect`, MRT `extra`
    //     referencing screen 0, and mid-batch `RenderPipeline` switch.
    let fixed_view: CommandBatch = vec![
        Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: true,
        },
        Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        },
        Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        },
        Command::EndFrame,
    ]
    .into();
    assert_eq!(
        renderer.plan_direct_swapchain(&fixed_view, 1),
        Err("fixed_game_view")
    );

    let scene_view: CommandBatch = vec![
        Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        },
        Command::ViewportTag(true),
        Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        },
        Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        },
        Command::EndFrame,
    ]
    .into();
    assert_eq!(
        renderer.plan_direct_swapchain(&scene_view, 1),
        Err("scene_view")
    );

    let no_srgb_write: CommandBatch = vec![
        Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 1,
            fixed_game_view: false,
        },
        Command::Camera {
            view: IDENTITY,
            projection: IDENTITY,
            flags: commands::camera::NO_SRGB_WRITE,
            clip_planes: None,
        },
        Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        },
        Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        },
        Command::EndFrame,
    ]
    .into();
    assert_eq!(
        renderer.plan_direct_swapchain(&no_srgb_write, 1),
        Err("no_srgb_write")
    );

    let copy_from_screen: CommandBatch = vec![
        Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        },
        Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        },
        Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        },
        Command::CopyTexture {
            source: 0,
            source_slice: 0,
            source_mip: 0,
            source_rect: [0, 0, 8, 8],
            destination: 99,
            destination_slice: 0,
            destination_mip: 0,
            destination_x: 0,
            destination_y: 0,
        },
        Command::EndFrame,
    ]
    .into();
    assert_eq!(
        renderer.plan_direct_swapchain(&copy_from_screen, 1),
        Err("copy_or_resolve_screen")
    );

    for (tex, dst) in [(0u64, 99u64), (99u64, 0u64)] {
        let resolve_screen: CommandBatch = vec![
            Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.0; 4],
                depth: 1.0,
                stencil: 0,
            },
            Command::ResolveTexture {
                texture: tex,
                destination: dst,
            },
            Command::EndFrame,
        ]
        .into();
        assert_eq!(
            renderer.plan_direct_swapchain(&resolve_screen, 1),
            Err("copy_or_resolve_screen"),
            "ResolveTexture touching screen 0 must fall back to offscreen"
        );
    }

    let resolve_fb_rect: CommandBatch = vec![
        Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        },
        Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        },
        Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        },
        Command::ResolveFramebuffer {
            source: 50,
            destination: 60,
            retained: false,
            screen_camera: false,
            screen_rect: Some([0, 0, 8, 8]),
        },
        Command::EndFrame,
    ]
    .into();
    assert_eq!(
        renderer.plan_direct_swapchain(&resolve_fb_rect, 1),
        Err("copy_or_resolve_screen"),
        "ResolveFramebuffer with screen_rect reads screen 0 and must fall back"
    );

    {
        let mut mrt_extra_screen = CommandBatch::default();
        mrt_extra_screen.push(Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        });
        mrt_extra_screen.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        mrt_extra_screen.push(Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        });
        let extra = mrt_extra_screen.push_targets(&[0]);
        mrt_extra_screen.push(Command::SetTarget {
            color: 30,
            depth: 0,
            mip: 0,
            slice: 0,
            extra,
        });
        mrt_extra_screen.push(Command::EndFrame);
        assert_eq!(
            renderer.plan_direct_swapchain(&mrt_extra_screen, 1),
            Err("mrt_extra_screen"),
            "MRT SetTarget with screen 0 in extra attachments must fall back"
        );
    }

    let rp_switch: CommandBatch = vec![
        Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        },
        Command::RenderPipeline(PropName::intern("UniversalPipeline")),
        Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        },
        Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        },
        Command::EndFrame,
    ]
    .into();
    assert_eq!(
        renderer.plan_direct_swapchain(&rp_switch, 1),
        Err("render_pipeline"),
        "mid-batch RenderPipeline rebuild can switch materials to GrabPass and must fall back"
    );

    // 3. Offscreen baseline comparison (Gamma & Linear) -> exact 0-LSB 2x2 tile parity!
    for color_space in [0i32, 1i32] {
        renderer.execute(make_frame(color_space, 1));
        let slot = renderer.targets.screen_slot;
        let offscreen_tex = renderer.targets.screens[slot]
            .as_ref()
            .expect("offscreen screen slot allocated")
            .texture
            .clone();
        let offscreen_px = readback_tex(&renderer, &offscreen_tex);
        assert_eq!(
            max_tile_2x2_diff(&direct_pixels[color_space as usize], &offscreen_px),
            0,
            "direct-to-swapchain and offscreen screen render must match with 0-LSB 2x2 tile diff (color_space={color_space})"
        );
    }

    // 3b. Stale ring-slot guard: after offscreen frames populate `screens[]`, run 4 direct
    //     frames (wrapping the 4-slot ring) and verify a subsequent fallback frame does NOT seed
    //     from stale offscreen pixels and does NOT read stale pixels before touching the screen.
    for _ in 0..4 {
        let batch = make_frame(0, 1);
        let plan = renderer
            .plan_direct_swapchain(&batch, 1)
            .expect("direct frame after offscreen frame must still plan");
        let direct_tex = renderer
            .gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("mock swapchain wrap"),
                size: wgpu::Extent3d {
                    width: 8,
                    height: 8,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: plan.expected_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
        renderer.set_direct_swapchain_target(Some(DirectSwapchainTarget {
            view: direct_tex.create_view(&Default::default()),
            format: plan.expected_format,
            size: (8, 8),
        }));
        renderer.execute(batch);
    }
    assert!(
        renderer.previous_screen().is_none(),
        "previous_screen() must return None after direct-to-swapchain frames"
    );
    // Execute a fallback Depth-only frame (no color clear): must start transparent black, NOT
    // seed stale gradient pixels from the old offscreen slot 5 frames earlier!
    renderer.execute(no_color_clear);
    {
        let slot = renderer.targets.screen_slot;
        let fallback_tex = renderer.targets.screens[slot]
            .as_ref()
            .expect("fallback offscreen screen slot allocated")
            .texture
            .clone();
        let fallback_px = readback_tex(&renderer, &fallback_tex);
        assert!(
            fallback_px.iter().all(|&b| b == 0),
            "fallback frame after direct-to-swapchain must start transparent black, not stale offscreen pixels (first pixel {:?})",
            &fallback_px[0..4]
        );
    }

    // Also verify pre-touch `read_pixels(0)` right after a direct-to-swapchain frame returns None
    // (does not read a stale offscreen slot or fabricate transparent black).
    {
        let batch = make_frame(0, 1);
        let plan = renderer.plan_direct_swapchain(&batch, 1).unwrap();
        let direct_tex = renderer
            .gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("mock swapchain pre-touch"),
                size: wgpu::Extent3d {
                    width: 8,
                    height: 8,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: plan.expected_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
        renderer.set_direct_swapchain_target(Some(DirectSwapchainTarget {
            view: direct_tex.create_view(&Default::default()),
            format: plan.expected_format,
            size: (8, 8),
        }));
        renderer.execute(batch);
        // Begin a new frame without touching screen yet (`screen_touched == false`).
        renderer.execute(
            vec![Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space: 0,
                fixed_game_view: false,
            }]
            .into(),
        );
        assert!(
            renderer.read_pixels(0, [0, 0, 8, 8], false).is_none(),
            "pre-touch read_pixels(0) right after a direct-to-swapchain frame must return None"
        );
        renderer.execute(vec![Command::EndFrame].into());
    }

    // 4. Screen readback (`read_pixels(0)`) works after offscreen fallback and permanently blocks
    //    future direct-to-swapchain planning for this renderer instance.
    renderer.execute(make_frame(0, 1));
    let read_px = renderer
        .read_pixels(0, [0, 0, 8, 8], false)
        .expect("offscreen ReadPixels(0) must succeed");
    assert_eq!(read_px.len(), 8 * 8 * 4);
    assert_eq!(
        renderer.plan_direct_swapchain(&make_frame(0, 1), 1),
        Err("screen_readback"),
        "once screen readback is observed, future frames must stay on offscreen screen ring"
    );

    let _ = std::fs::remove_dir_all(tmp_dir);
}

#[test]
#[cfg(feature = "runtime-shader-compile")]
fn direct_swapchain_urp_final_blit_parity_and_negative_controls() {
    use crate::protocol::{SubMeshPacket, Vector3, Vector4};
    // 1. Offscreen scene gradient shader (writes asymmetric gradient into offscreen RT 200).
    let offscreen_scene_shader = r#"
Shader "Test/OffscreenSceneGrad" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always Blend Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = float4(v.vertex.xy, 0.0, 1.0);
                o.uv = v.uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return float4(i.uv.x * 0.75 + 0.15, i.uv.y * 0.65 + 0.2, 0.42, 0.85);
            }
            ENDHLSL
        }
    }
}
"#;
    // 2. URP FinalBlitPass-style procedural fullscreen triangle (`SV_VertexID`, no Clear on screen 0,
    //    samples `_BlitTexture` and ignores 3D camera matrices).
    let urp_final_blit_shader = r#"
Shader "Test/UrpFinalBlit" {
    Properties { _BlitTexture ("Blit", 2D) = "black" {} }
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always Blend Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _BlitTexture;
            SamplerState sampler_BlitTexture;
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(uint vertexID : SV_VertexID) {
                v2f o;
                float2 uv = float2((vertexID << 1) & 2, vertexID & 2);
                o.pos = float4(uv * 2.0 - 1.0, 0.0, 1.0);
                o.uv = uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return _BlitTexture.Sample(sampler_BlitTexture, i.uv);
            }
            ENDHLSL
        }
    }
}
"#;
    // 3. Graphics.Blit-style unit quad shader (`UnitQuad01` under `Ortho(0,1,0,1,-1,100)`).
    let unit_quad_blit_shader = r#"
Shader "Test/UnitQuadBlit" {
    Properties { _MainTex ("Main", 2D) = "black" {} }
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always Blend Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4x4 unity_ObjectToWorld;
            float4x4 unity_MatrixVP;
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = mul(unity_MatrixVP, mul(unity_ObjectToWorld, float4(v.vertex.xyz, 1.0)));
                o.uv = v.uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return _MainTex.Sample(sampler_MainTex, i.uv);
            }
            ENDHLSL
        }
    }
}
"#;
    // 4. Translucent overlay shader (drawn AFTER FinalBlitPass to test post-blit UI blending, and
    //    used as a negative control when drawn FIRST without clear).
    let blended_overlay_shader = r#"
Shader "Test/BlendedOverlay" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always Blend SrcAlpha OneMinusSrcAlpha
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(uint vertexID : SV_VertexID) {
                v2f o;
                float2 uv = float2((vertexID << 1) & 2, vertexID & 2);
                o.pos = float4(uv * 2.0 - 1.0, 0.0, 1.0);
                o.uv = uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return float4(0.9, 0.1, 0.2, 0.35);
            }
            ENDHLSL
        }
    }
}
"#;
    // 5. Negative controls: ColorMask RGB (missing alpha), ZTest LEqual, fragment discard/clip,
    //    vertex-input-reading shader on procedural mesh, dynamic Blend property.
    let rgb_only_blit = r#"
Shader "Test/RgbOnlyBlit" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always Blend Off ColorMask RGB
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(uint id : SV_VertexID) : SV_POSITION {
                float2 uv = float2((id << 1) & 2, id & 2);
                return float4(uv * 2.0 - 1.0, 0.0, 1.0);
            }
            float4 frag() : SV_Target { return float4(0.2, 0.4, 0.6, 1.0); }
            ENDHLSL
        }
    }
}
"#;
    let ztest_lequal_blit = r#"
Shader "Test/ZTestLEqualBlit" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest LEqual Blend Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(uint id : SV_VertexID) : SV_POSITION {
                float2 uv = float2((id << 1) & 2, id & 2);
                return float4(uv * 2.0 - 1.0, 0.0, 1.0);
            }
            float4 frag() : SV_Target { return float4(0.2, 0.4, 0.6, 1.0); }
            ENDHLSL
        }
    }
}
"#;
    let discard_blit = r#"
Shader "Test/DiscardBlit" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always Blend Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(uint id : SV_VertexID) : SV_POSITION {
                float2 uv = float2((id << 1) & 2, id & 2);
                return float4(uv * 2.0 - 1.0, 0.0, 1.0);
            }
            float4 frag(float4 pos : SV_POSITION) : SV_Target {
                clip(pos.x - 4.0);
                return float4(0.2, 0.4, 0.6, 1.0);
            }
            ENDHLSL
        }
    }
}
"#;
    let pos_reading_shader = r#"
Shader "Test/PosReadingBlit" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always Blend Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; };
            float4 vert(appdata v) : SV_POSITION { return float4(v.vertex.xy, 0.0, 1.0); }
            float4 frag() : SV_Target { return float4(0.3, 0.7, 0.2, 1.0); }
            ENDHLSL
        }
    }
}
"#;
    let dynamic_blend_blit = r#"
Shader "Test/DynamicBlendBlit" {
    Properties { _Src ("Src", Float) = 1 _Dst ("Dst", Float) = 0 }
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always Blend [_Src] [_Dst]
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(uint id : SV_VertexID) : SV_POSITION {
                float2 uv = float2((id << 1) & 2, id & 2);
                return float4(uv * 2.0 - 1.0, 0.0, 1.0);
            }
            float4 frag() : SV_Target { return float4(0.3, 0.7, 0.2, 1.0); }
            ENDHLSL
        }
    }
}
"#;
    let uint_target_blit = r#"
Shader "Test/UintTargetBlit" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always Blend Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(uint id : SV_VertexID) : SV_POSITION {
                float2 uv = float2((id << 1) & 2, id & 2);
                return float4(uv * 2.0 - 1.0, 0.0, 1.0);
            }
            uint4 frag() : SV_Target { return uint4(1, 2, 3, 4); }
            ENDHLSL
        }
    }
}
"#;
    let grab_switch_shader = r#"
Shader "Test/GrabSwitchBlit" {
    SubShader {
        GrabPass { "_GrabTexture" }
        Pass {
            Cull Off ZWrite Off ZTest Always Blend Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(uint id : SV_VertexID) : SV_POSITION {
                float2 uv = float2((id << 1) & 2, id & 2);
                return float4(uv * 2.0 - 1.0, 0.0, 1.0);
            }
            float4 frag() : SV_Target { return float4(1, 1, 1, 1); }
            ENDHLSL
        }
    }
}
"#;

    let Some((mut renderer, _gpu_lock, tmp_dir)) = test_renderer_with_shaders(
        "direct_swapchain_urp_final_blit",
        &[
            ("OffscreenSceneGrad.shader", offscreen_scene_shader),
            ("UrpFinalBlit.shader", urp_final_blit_shader),
            ("UnitQuadBlit.shader", unit_quad_blit_shader),
            ("BlendedOverlay.shader", blended_overlay_shader),
            ("RgbOnlyBlit.shader", rgb_only_blit),
            ("ZTestLEqualBlit.shader", ztest_lequal_blit),
            ("DiscardBlit.shader", discard_blit),
            ("PosReadingBlit.shader", pos_reading_shader),
            ("DynamicBlendBlit.shader", dynamic_blend_blit),
            ("UintTargetBlit.shader", uint_target_blit),
            ("GrabSwitchBlit.shader", grab_switch_shader),
        ],
        Vec::new(),
    ) else {
        return;
    };

    // Meshes:
    // 1 = NDC fullscreen quad `[-1, 1]^2`
    // 2 = URP Blitter procedural 3-vertex all-zero triangle
    // 3 = Graphics.Blit unit quad `[0, 1]^2` at z = 0.1
    // 4 = Partial-screen quad `[-0.5, 0.5]^2`
    renderer.apply(Upload::UploadMesh(1, fullscreen_quad_mesh()));
    renderer.apply(Upload::UploadMesh(
        2,
        owned::Mesh {
            positions: vec![
                Vector3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                };
                3
            ],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: Default::default(),
            indices: vec![0, 1, 2],
            submeshes: vec![SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    let mut unit_uvs: [Vec<Vector4>; 8] = Default::default();
    unit_uvs[0] = vec![
        Vector4 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        },
        Vector4 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        },
        Vector4 {
            x: 1.0,
            y: 1.0,
            z: 0.0,
            w: 0.0,
        },
        Vector4 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
            w: 0.0,
        },
    ];
    renderer.apply(Upload::UploadMesh(
        3,
        owned::Mesh {
            positions: vec![
                Vector3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.1,
                },
                Vector3 {
                    x: 1.0,
                    y: 0.0,
                    z: 0.1,
                },
                Vector3 {
                    x: 1.0,
                    y: 1.0,
                    z: 0.1,
                },
                Vector3 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.1,
                },
            ],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: unit_uvs,
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![SubMeshPacket {
                index_start: 0,
                index_count: 6,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    renderer.apply(Upload::UploadMesh(
        4,
        owned::Mesh {
            positions: vec![
                Vector3 {
                    x: -0.5,
                    y: -0.5,
                    z: 0.0,
                },
                Vector3 {
                    x: 0.5,
                    y: -0.5,
                    z: 0.0,
                },
                Vector3 {
                    x: 0.5,
                    y: 0.5,
                    z: 0.0,
                },
                Vector3 {
                    x: -0.5,
                    y: 0.5,
                    z: 0.0,
                },
            ],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: Default::default(),
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![SubMeshPacket {
                index_start: 0,
                index_count: 6,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));

    // Offscreen RT (handle 200, 8x8 RGBA8).
    renderer.apply(Upload::UploadTexture(
        200,
        owned::Texture {
            width: 8,
            height: 8,
            layers: 1,
            mip_count: 1,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));

    // Materials:
    // 10 = OffscreenSceneGrad
    // 11 = UrpFinalBlit (samples _BlitTexture = 200)
    // 12 = UnitQuadBlit (samples _MainTex = 200)
    // 13 = BlendedOverlay
    // 14 = RgbOnlyBlit
    // 15 = ZTestLEqualBlit
    // 16 = DiscardBlit
    // 17 = PosReadingBlit
    // 18 = DynamicBlendBlit
    for (h, shader) in [
        (10u64, "Test/OffscreenSceneGrad"),
        (11, "Test/UrpFinalBlit"),
        (12, "Test/UnitQuadBlit"),
        (13, "Test/BlendedOverlay"),
        (14, "Test/RgbOnlyBlit"),
        (15, "Test/ZTestLEqualBlit"),
        (16, "Test/DiscardBlit"),
        (17, "Test/PosReadingBlit"),
        (18, "Test/DynamicBlendBlit"),
    ] {
        let mut props = Vec::new();
        if h == 11 {
            props.push((
                PropName::intern("_BlitTexture"),
                owned::PropertyValue::Texture {
                    handle: 200,
                    st: [1.0, 1.0, 0.0, 0.0],
                },
            ));
        } else if h == 12 {
            props.push((
                PropName::intern("_MainTex"),
                owned::PropertyValue::Texture {
                    handle: 200,
                    st: [1.0, 1.0, 0.0, 0.0],
                },
            ));
        }
        renderer.apply(Upload::UpdateMaterial(
            h,
            owned::Material {
                shader: shader.into(),
                properties: props,
                ..Default::default()
            },
        ));
    }

    // Non-identity 3D perspective camera projection (like URP leaves active during FinalBlitPass).
    let perspective_proj: [f32; 16] = [
        1.732, 0.0, 0.0, 0.0, //
        0.0, 1.732, 0.0, 0.0, //
        0.0, 0.0, -1.002, -1.0, //
        0.0, 0.0, -0.2002, 0.0,
    ];
    // Unity Matrix4x4.Ortho(0, 1, 0, 1, -1, 100) in column-major layout.
    let unit_ortho_proj: [f32; 16] = [
        2.0,
        0.0,
        0.0,
        0.0, //
        0.0,
        2.0,
        0.0,
        0.0, //
        0.0,
        0.0,
        -2.0 / 101.0,
        0.0, //
        -1.0,
        -1.0,
        -99.0 / 101.0,
        1.0,
    ];

    let readback_tex = |renderer: &UnityRenderer, tex: &wgpu::Texture| -> Vec<u8> {
        let buf = renderer.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("urp final blit parity readback"),
            size: 256 * 8,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = renderer
            .gpu
            .device
            .create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(8),
                },
            },
            wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        renderer.gpu.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = renderer
            .gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let mapped = slice.get_mapped_range().unwrap();
        let mut pixels = Vec::with_capacity(8 * 8 * 4);
        for row in 0..8 {
            pixels.extend_from_slice(&mapped[row * 256..row * 256 + 8 * 4]);
        }
        drop(mapped);
        buf.unmap();
        pixels
    };

    let max_tile_2x2_diff = |a: &[u8], b: &[u8]| -> u8 {
        let mut max_diff = 0u8;
        for ty in 0..4 {
            for tx in 0..4 {
                for dy in 0..2 {
                    for dx in 0..2 {
                        let p = ((ty * 2 + dy) * 8 + (tx * 2 + dx)) * 4;
                        for c in 0..4 {
                            max_diff = max_diff.max(a[p + c].abs_diff(b[p + c]));
                        }
                    }
                }
            }
        }
        max_diff
    };

    // Helper: create mock swapchain texture pre-filled with stale magenta `[255, 0, 255, 255]` so
    // any missed pixel or stale swapchain leak immediately causes a huge 2x2 tile diff.
    let make_dirty_mock_swapchain = |renderer: &UnityRenderer, format: wgpu::TextureFormat| {
        let tex = renderer
            .gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("dirty mock swapchain"),
                size: wgpu::Extent3d {
                    width: 8,
                    height: 8,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
        let magenta: Vec<u8> = [255u8, 0, 255, 255].repeat(64);
        renderer.gpu.queue.write_texture(
            tex.as_image_copy(),
            &magenta,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8 * 4),
                rows_per_image: Some(8),
            },
            wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        tex
    };

    // Build URP FinalBlitPass frame: offscreen RT 200 draw -> in-batch UpdateMaterial on mat 11 ->
    // SetTarget(0, 0) with NO Clear(COLOR) and perspective camera still bound -> procedural
    // fullscreen triangle blit -> translucent UI overlay on top!
    let make_urp_final_blit_frame = |color_space: i32| -> CommandBatch {
        let mut batch = CommandBatch::default();
        batch.push(Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space,
            fixed_game_view: false,
        });
        batch.push(Command::Camera {
            view: IDENTITY,
            projection: perspective_proj,
            flags: 0,
            clip_planes: None,
        });
        // Render scene into offscreen RT 200.
        batch.push(Command::SetTarget {
            color: 200,
            depth: commands::NO_TEXTURE,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        batch.push(Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material: 10,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        }));
        // In-batch same-shader UpdateMaterial (URP FinalBlitPass sets `_BlitTexture` every frame).
        let props = batch.push_properties([(
            PropName::intern("_BlitTexture"),
            owned::PropertyValue::Texture {
                handle: 200,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        )]);
        batch.push(Command::UpdateMaterial(commands::UpdateMaterial {
            handle: 11,
            shader: PropName::intern("Test/UrpFinalBlit"),
            render_queue: 2000,
            keywords: commands::ArenaRange::EMPTY,
            properties: props,
        }));
        // Bind screen target 0 with NO Clear(COLOR), keeping 3D perspective projection active.
        batch.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
        batch.push(Command::Draw(commands::Draw {
            mesh: 2, // ProceduralTriangle3
            submesh: 0,
            material: 11,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        }));
        // Subsequent blended overlay draw on screen 0 after FinalBlitPass must stay eligible.
        batch.push(Command::Draw(commands::Draw {
            mesh: 2,
            submesh: 0,
            material: 13,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        }));
        batch.push(Command::EndFrame);
        batch
    };

    // 1. URP FinalBlitPass direct-to-swapchain vs offscreen parity in BOTH Gamma (0) and Linear (1),
    //    testing both cold frame 1 and steady-state frame 2+ with dirty magenta swapchain textures!
    let mut urp_direct_px = [Vec::new(), Vec::new()];
    for _pass_iter in 0..2 {
        let batch = make_urp_final_blit_frame(0);
        let plan = renderer
            .plan_direct_swapchain(&batch, 1)
            .expect("Gamma URP FinalBlitPass without Clear(COLOR) must plan direct-to-swapchain");
        let direct_tex = make_dirty_mock_swapchain(&renderer, plan.expected_format);
        renderer.set_direct_swapchain_target(Some(DirectSwapchainTarget {
            view: direct_tex.create_view(&Default::default()),
            format: plan.expected_format,
            size: (8, 8),
        }));
        renderer.execute(batch);
        assert!(
            renderer.targets.screens.iter().all(Option::is_none),
            "URP FinalBlitPass direct-to-swapchain must not allocate offscreen ScreenTarget ring"
        );
        urp_direct_px[0] = readback_tex(&renderer, &direct_tex);
    }
    // Control: switching to Linear (color_space=1) after frame 1 when only the Gamma variant is
    // cached MUST fall back for 1 frame until the exact Linear variant is compiled, then unlock.
    assert_eq!(
        renderer.plan_direct_swapchain(&make_urp_final_blit_frame(1), 1),
        Err("no_fullscreen_overwrite"),
        "switching to uncompiled Linear variant after frame 1 must fall back for 1 frame"
    );
    renderer.execute(make_urp_final_blit_frame(1));
    {
        let batch = make_urp_final_blit_frame(1);
        let plan = renderer
            .plan_direct_swapchain(&batch, 1)
            .expect("Linear URP FinalBlitPass must plan direct-to-swapchain once compiled");
        let direct_tex = make_dirty_mock_swapchain(&renderer, plan.expected_format);
        renderer.set_direct_swapchain_target(Some(DirectSwapchainTarget {
            view: direct_tex.create_view(&Default::default()),
            format: plan.expected_format,
            size: (8, 8),
        }));
        renderer.execute(batch);
        urp_direct_px[1] = readback_tex(&renderer, &direct_tex);
    }

    // 2. Graphics.Blit (`UnitQuad01` + `Ortho(0,1,0,1,-1,100)`, pass -4, NO Clear(COLOR)) parity
    //    in BOTH Gamma (0) and Linear (1).
    let make_unit_quad_blit_frame = |color_space: i32| -> CommandBatch {
        vec![
            Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space,
                fixed_game_view: false,
            },
            Command::Camera {
                view: IDENTITY,
                projection: unit_ortho_proj,
                flags: 0,
                clip_planes: None,
            },
            Command::SetTarget {
                color: 200,
                depth: commands::NO_TEXTURE,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: 10,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Draw(commands::Draw {
                mesh: 3, // UnitQuad01
                submesh: 0,
                material: 12,
                pass: -4,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::EndFrame,
        ]
        .into()
    };
    // Warm material 12 once offscreen (since frame_number > 0 requires compiled variant on steady-state).
    renderer.execute(make_unit_quad_blit_frame(0));
    renderer.execute(make_unit_quad_blit_frame(1));
    let mut unit_direct_px = [Vec::new(), Vec::new()];
    for color_space in [0i32, 1i32] {
        let batch = make_unit_quad_blit_frame(color_space);
        let plan = renderer
            .plan_direct_swapchain(&batch, 1)
            .expect("Graphics.Blit UnitQuad01 without Clear(COLOR) must plan direct-to-swapchain");
        let direct_tex = make_dirty_mock_swapchain(&renderer, plan.expected_format);
        renderer.set_direct_swapchain_target(Some(DirectSwapchainTarget {
            view: direct_tex.create_view(&Default::default()),
            format: plan.expected_format,
            size: (8, 8),
        }));
        renderer.execute(batch);
        unit_direct_px[color_space as usize] = readback_tex(&renderer, &direct_tex);
    }

    // Compare both URP FinalBlitPass and Graphics.Blit direct-to-swapchain outputs against
    // offscreen present with strict 0-LSB 2x2 tile parity in both Gamma and Linear color spaces.
    for color_space in [0i32, 1i32] {
        renderer.execute(make_urp_final_blit_frame(color_space));
        let slot = renderer.targets.screen_slot;
        let off_tex = renderer.targets.screens[slot]
            .as_ref()
            .expect("offscreen screen slot")
            .texture
            .clone();
        let off_px = readback_tex(&renderer, &off_tex);
        assert_eq!(
            max_tile_2x2_diff(&urp_direct_px[color_space as usize], &off_px),
            0,
            "URP FinalBlitPass direct-to-swapchain must match offscreen with 0-LSB 2x2 tile diff (color_space={color_space})"
        );
        // Sanity check that output is not stale magenta or empty black.
        assert_ne!(&off_px[0..4], &[255, 0, 255, 255]);
        assert_ne!(&off_px[0..4], &[0, 0, 0, 0]);

        renderer.execute(make_unit_quad_blit_frame(color_space));
        let slot = renderer.targets.screen_slot;
        let off_tex = renderer.targets.screens[slot]
            .as_ref()
            .expect("offscreen screen slot")
            .texture
            .clone();
        let off_px = readback_tex(&renderer, &off_tex);
        assert_eq!(
            max_tile_2x2_diff(&unit_direct_px[color_space as usize], &off_px),
            0,
            "Graphics.Blit UnitQuad01 direct-to-swapchain must match offscreen with 0-LSB 2x2 tile diff (color_space={color_space})"
        );
    }

    // 3. Negative controls: every unsafe clear-less draw MUST fall back with `no_fullscreen_overwrite`.
    let make_screen_only_draw = |mesh: u64,
                                 material: u64,
                                 projection: [f32; 16],
                                 viewport: [f32; 4],
                                 clip: Option<[f32; 4]>,
                                 state_override: Option<commands::StateOverride>|
     -> CommandBatch {
        let mut cmds = vec![
            Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::Camera {
                view: IDENTITY,
                projection,
                flags: 0,
                clip_planes: None,
            },
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Viewport(viewport),
        ];
        if let Some(o) = state_override {
            cmds.push(Command::StateOverride(Some(o)));
        }
        cmds.push(Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        }));
        cmds.push(Command::EndFrame);
        cmds.into()
    };

    // 3a. Partial-screen mesh without Clear(COLOR).
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(4, 10, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "partial-screen mesh without clear must stay on offscreen fallback"
    );
    // 3b. Blended fullscreen procedural draw without Clear(COLOR).
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(2, 13, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "blended fullscreen draw without clear must stay on offscreen fallback"
    );
    // 3c. Scissored (`draw.clip`) fullscreen draw without Clear(COLOR).
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(
                2,
                11,
                perspective_proj,
                [0.0, 0.0, 8.0, 8.0],
                Some([0.0, 0.0, 4.0, 8.0]),
                None,
            ),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "scissored fullscreen draw without clear must stay on offscreen fallback"
    );
    // 3d. Partial viewport fullscreen draw without Clear(COLOR).
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(2, 11, perspective_proj, [0.0, 0.0, 4.0, 8.0], None, None),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "partial-viewport draw without clear must stay on offscreen fallback"
    );
    // 3e. ColorMask RGB (missing alpha channel write) without Clear(COLOR).
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(2, 14, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "ColorMask RGB fullscreen draw without clear must stay on offscreen fallback"
    );
    // 3f. ZTest LEqual with screen depth bound without Clear(COLOR).
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(2, 15, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "ZTest LEqual fullscreen draw without clear must stay on offscreen fallback"
    );
    // 3g. Fragment `clip()` / `discard` without Clear(COLOR).
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(2, 16, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "discard/clip fullscreen draw without clear must stay on offscreen fallback"
    );
    // 3h. `UnitQuad01` drawn under perspective projection (not unit ortho) without Clear(COLOR).
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(3, 12, perspective_proj, [0.0, 0.0, 8.0, 8.0], None, None),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "UnitQuad01 under perspective projection must stay on offscreen fallback"
    );
    // 3i. `ProceduralTriangle3` paired with a vertex-input-reading shader (compiled ProgramGpu
    //     reports `vertex_inputs == true`). Compile it once offscreen, then verify rejection!
    renderer.execute(make_screen_only_draw(
        2,
        17,
        IDENTITY,
        [0.0, 0.0, 8.0, 8.0],
        None,
        None,
    ));
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(2, 17, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "ProceduralTriangle3 with vertex-input-reading shader must stay on offscreen fallback"
    );
    // 3j. StateOverride enabling alpha blend on an otherwise opaque FinalBlitPass.
    let blend_override = commands::StateOverride {
        mask: commands::state_mask::BLEND,
        blend: [15, 5, 10, 5, 10, 0, 0], // SrcAlpha OneMinusSrcAlpha
        cull: 0,
        offset_units: 0,
        offset_factor: 0.0,
        conservative: false,
        zwrite: false,
        ztest: 8,
        stencil_enabled: false,
        stencil_ref: 0,
        stencil_read_mask: 0xff,
        stencil_write_mask: 0xff,
        stencil: [0; 8],
    };
    assert_eq!(
        renderer.plan_direct_swapchain(
            &make_screen_only_draw(
                2,
                11,
                perspective_proj,
                [0.0, 0.0, 8.0, 8.0],
                None,
                Some(blend_override),
            ),
            1
        ),
        Err("no_fullscreen_overwrite"),
        "StateOverride enabling blend must keep clear-less draw on offscreen fallback"
    );
    // 3k. In-batch UpdateMaterial on dynamic-state shader (`Blend [_Src] [_Dst]`) must fall back.
    {
        // Warm material 18 first so its ProgramGpu is compiled.
        let warm = make_screen_only_draw(2, 18, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None);
        renderer.execute(warm);
        let mut dyn_batch = CommandBatch::default();
        dyn_batch.push(Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        });
        let props = dyn_batch.push_properties([
            (PropName::intern("_Src"), owned::PropertyValue::Float(5.0)),
            (PropName::intern("_Dst"), owned::PropertyValue::Float(10.0)),
        ]);
        dyn_batch.push(Command::UpdateMaterial(commands::UpdateMaterial {
            handle: 18,
            shader: PropName::intern("Test/DynamicBlendBlit"),
            render_queue: 2000,
            keywords: commands::ArenaRange::EMPTY,
            properties: props,
        }));
        dyn_batch.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        dyn_batch.push(Command::Draw(commands::Draw {
            mesh: 2,
            submesh: 0,
            material: 18,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        }));
        dyn_batch.push(Command::EndFrame);
        assert_eq!(
            renderer.plan_direct_swapchain(&dyn_batch, 1),
            Err("no_fullscreen_overwrite"),
            "in-batch UpdateMaterial on dynamic Blend property must stay on offscreen fallback"
        );
    }
    // 3l. Offscreen-only unknown material UpdateMaterial does NOT block FinalBlitPass on screen 0,
    //     whereas drawing that newly updated material onto screen 0 returns Err("material_update").
    {
        let offscreen_new_mat = make_urp_final_blit_frame(0);
        // Prepend a new-material UpdateMaterial used only offscreen (never drawn on screen 0).
        let mut batch = CommandBatch::default();
        batch.push(Command::UpdateMaterial(commands::UpdateMaterial {
            handle: 999,
            shader: PropName::intern("Test/OffscreenSceneGrad"),
            render_queue: 2000,
            keywords: commands::ArenaRange::EMPTY,
            properties: commands::ArenaRange::EMPTY,
        }));
        for cmd in offscreen_new_mat.commands() {
            match cmd {
                Command::UpdateMaterial(u) => {
                    let props = batch.push_properties(
                        offscreen_new_mat.properties(u.properties).iter().cloned(),
                    );
                    batch.push(Command::UpdateMaterial(commands::UpdateMaterial {
                        handle: u.handle,
                        shader: u.shader,
                        render_queue: u.render_queue,
                        keywords: commands::ArenaRange::EMPTY,
                        properties: props,
                    }));
                }
                other => batch.push(other.clone()),
            }
        }
        assert!(
            renderer.plan_direct_swapchain(&batch, 1).is_ok(),
            "offscreen-only new material creation must not disable URP FinalBlitPass direct-to-swapchain"
        );
        // Control: drawing handle 999 on screen 0 MUST return Err("material_update").
        let screen_new_mat: CommandBatch = vec![
            Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::UpdateMaterial(commands::UpdateMaterial {
                handle: 999,
                shader: PropName::intern("Test/OffscreenSceneGrad"),
                render_queue: 2000,
                keywords: commands::ArenaRange::EMPTY,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.0; 4],
                depth: 1.0,
                stencil: 0,
            },
            Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: 999,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::EndFrame,
        ]
        .into();
        assert_eq!(
            renderer.plan_direct_swapchain(&screen_new_mat, 1),
            Err("material_update"),
            "drawing a newly created/rebuilt material onto screen 0 must fall back with material_update"
        );
    }

    // 3m. In-place `UploadMeshPrepacked` downgrading a fullscreen mesh to a partial quad MUST
    //     update `fullscreen_coverage` to `None` (no stale fullscreen acceptance).
    {
        let pack_quad = |max_xy: f32| {
            let positions = [
                [-1.0_f32, -1.0, 0.5],
                [max_xy, -1.0, 0.5],
                [max_xy, max_xy, 0.5],
                [-1.0, max_xy, 0.5],
            ];
            let indices = [0i32, 1, 2, 0, 2, 3];
            let empty: &[[f32; 4]] = &[];
            owned::pack_particle_mesh_soa(
                &positions,
                &[],
                &[],
                &[],
                [empty; 8],
                &indices,
                indices.len(),
            )
        };
        // Upload full NDC quad via UploadMeshPrepacked on handle 50 (compiles / validates), then
        // downgrade handle 50 in-place via UploadMeshPrepacked to a partial quad `[-1, 0.5]^2`.
        renderer.apply(Upload::UploadMeshPrepacked(50, pack_quad(1.0)));
        assert!(
            renderer
                .plan_direct_swapchain(
                    &make_screen_only_draw(50, 10, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
                    1
                )
                .is_ok(),
            "full NDC prepacked quad must qualify for direct-to-swapchain"
        );
        renderer.apply(Upload::UploadMeshPrepacked(50, pack_quad(0.5)));
        assert_eq!(
            renderer.plan_direct_swapchain(
                &make_screen_only_draw(50, 10, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
                1
            ),
            Err("no_fullscreen_overwrite"),
            "in-place UploadMeshPrepacked downgrade to partial quad must invalidate fullscreen_coverage"
        );
    }

    // 3n. Global `Command::Keyword` change in-batch MUST treat the pass as uncompiled so a newly
    //     enabled keyword variant (which could discard/clip via `#include`) falls back.
    {
        let mut kw_batch = CommandBatch::default();
        kw_batch.push(Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        });
        kw_batch.push(Command::Keyword(PropName::intern("_ALPHATEST_ON"), true));
        kw_batch.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        kw_batch.push(Command::Draw(commands::Draw {
            mesh: 2,
            submesh: 0,
            material: 11,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        }));
        kw_batch.push(Command::EndFrame);
        assert_eq!(
            renderer.plan_direct_swapchain(&kw_batch, 1),
            Err("no_fullscreen_overwrite"),
            "in-batch global Command::Keyword must reject cached variant from prior keyword set"
        );
    }

    // 3o. Non-float `SV_Target0` (`uint4` -> `OutputKind::Uint`) MUST be rejected once compiled
    //     (and never draw-skipped silently on screen 0).
    {
        renderer.apply(Upload::UpdateMaterial(
            19,
            owned::Material {
                shader: "Test/UintTargetBlit".into(),
                ..Default::default()
            },
        ));
        renderer.execute(make_screen_only_draw(
            2,
            19,
            IDENTITY,
            [0.0, 0.0, 8.0, 8.0],
            None,
            None,
        ));
        assert_eq!(
            renderer.plan_direct_swapchain(
                &make_screen_only_draw(2, 19, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
                1
            ),
            Err("no_fullscreen_overwrite"),
            "uint4 SV_Target0 shader must be rejected for screen 0 fullscreen overwrite"
        );
    }

    // 3p. URP `_BlitScaleBiasRt` sub-rect blit (non-identity via Draw PropertyBlock or Global)
    //     MUST be rejected, while explicit identity `[1, 1, 0, 0]` stays eligible!
    {
        let make_scale_bias_batch = |global_sb: Option<[f32; 4]>, draw_sb: Option<[f32; 4]>| {
            let mut b = CommandBatch::default();
            b.push(Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space: 0,
                fixed_game_view: false,
            });
            if let Some(g) = global_sb {
                b.push(Command::Global(
                    PropName::intern("_BlitScaleBiasRt"),
                    owned::PropertyValue::Vector(g),
                ));
            }
            b.push(Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            });
            let props = if let Some(d) = draw_sb {
                b.push_properties([(
                    PropName::intern("_BlitScaleBiasRt"),
                    owned::PropertyValue::Vector(d),
                )])
            } else {
                commands::ArenaRange::EMPTY
            };
            b.push(Command::Draw(commands::Draw {
                mesh: 2,
                submesh: 0,
                material: 11,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: props,
            }));
            b.push(Command::EndFrame);
            b
        };
        assert!(
            renderer
                .plan_direct_swapchain(&make_scale_bias_batch(None, Some([1.0, 1.0, 0.0, 0.0])), 1)
                .is_ok(),
            "identity _BlitScaleBiasRt [1,1,0,0] must remain eligible"
        );
        assert_eq!(
            renderer
                .plan_direct_swapchain(&make_scale_bias_batch(None, Some([0.5, 0.5, 0.0, 0.0])), 1),
            Err("no_fullscreen_overwrite"),
            "sub-rect draw _BlitScaleBiasRt must stay on offscreen fallback"
        );
        assert_eq!(
            renderer.plan_direct_swapchain(
                &make_scale_bias_batch(Some([0.5, 1.0, 0.25, 0.0]), None),
                1
            ),
            Err("no_fullscreen_overwrite"),
            "sub-rect global _BlitScaleBiasRt must stay on offscreen fallback"
        );
    }

    // 3q. `ClipNdc` with negative Z (`z = -0.5`) under `IDENTITY` projection + `ZClip On` MUST
    //     fall back (wgpu clips `z < 0`).
    {
        renderer.apply(Upload::UploadMesh(
            51,
            owned::Mesh {
                positions: vec![
                    Vector3 {
                        x: -1.0,
                        y: -1.0,
                        z: -0.5,
                    },
                    Vector3 {
                        x: 1.0,
                        y: -1.0,
                        z: -0.5,
                    },
                    Vector3 {
                        x: 1.0,
                        y: 1.0,
                        z: -0.5,
                    },
                    Vector3 {
                        x: -1.0,
                        y: 1.0,
                        z: -0.5,
                    },
                ],
                normals: Vec::new(),
                tangents: Vec::new(),
                colors: Vec::new(),
                uv: Default::default(),
                indices: vec![0, 1, 2, 0, 2, 3],
                submeshes: vec![SubMeshPacket {
                    index_start: 0,
                    index_count: 6,
                    topology: 0,
                    base_vertex: 0,
                }],
            },
        ));
        assert_eq!(
            renderer.plan_direct_swapchain(
                &make_screen_only_draw(51, 10, IDENTITY, [0.0, 0.0, 8.0, 8.0], None, None),
                1
            ),
            Err("no_fullscreen_overwrite"),
            "ClipNdc quad at z = -0.5 under IDENTITY projection with ZClip On must fall back"
        );
    }

    // 3r. Persistent draw modifier (`Command::DrawShape`) emitted BEFORE `BeginFrame` persists
    //     across `BeginFrame` in `execute.rs` and MUST reject the first screen-0 draw.
    {
        let pre_begin_modifier: CommandBatch = vec![
            Command::DrawShape {
                topology: commands::DRAW_SHAPE_LINES,
                count: 2,
                base_vertex: 0,
            },
            Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Draw(commands::Draw {
                mesh: 2,
                submesh: 0,
                material: 11,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::EndFrame,
        ]
        .into();
        assert_eq!(
            renderer.plan_direct_swapchain(&pre_begin_modifier, 1),
            Err("no_fullscreen_overwrite"),
            "persistent DrawShape emitted before BeginFrame must reject clear-less overwrite"
        );
    }

    // 3s. `Clear(DEPTH)` followed by explicit fullscreen `Clear(COLOR)` overwrites `new_pass`'s
    //     `LoadOp::Clear(TRANSPARENT)` with the exact non-transparent color; and `Clear(DEPTH)`
    //     followed by `FinalBlitPass` succeeds with 0-LSB parity!
    {
        let make_depth_then_color_clear = || -> CommandBatch {
            vec![
                Command::BeginFrame {
                    screen_width: 8,
                    screen_height: 8,
                    color_space: 0,
                    fixed_game_view: false,
                },
                Command::SetTarget {
                    color: 0,
                    depth: 0,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: commands::clear::DEPTH,
                    color: [0.0; 4],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Clear {
                    flags: commands::clear::COLOR,
                    color: [0.2, 0.6, 0.8, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::EndFrame,
            ]
            .into()
        };
        let batch = make_depth_then_color_clear();
        let plan = renderer
            .plan_direct_swapchain(&batch, 1)
            .expect("Clear(DEPTH) + fullscreen Clear(COLOR) must plan direct-to-swapchain");
        let direct_tex = make_dirty_mock_swapchain(&renderer, plan.expected_format);
        renderer.set_direct_swapchain_target(Some(DirectSwapchainTarget {
            view: direct_tex.create_view(&Default::default()),
            format: plan.expected_format,
            size: (8, 8),
        }));
        renderer.execute(batch);
        let direct_px = readback_tex(&renderer, &direct_tex);
        renderer.execute(make_depth_then_color_clear());
        let slot = renderer.targets.screen_slot;
        let off_tex = renderer.targets.screens[slot]
            .as_ref()
            .unwrap()
            .texture
            .clone();
        let off_px = readback_tex(&renderer, &off_tex);
        assert_eq!(
            max_tile_2x2_diff(&direct_px, &off_px),
            0,
            "Clear(DEPTH) + Clear(COLOR) must match offscreen with 0-LSB diff"
        );
        assert!(
            direct_px[2] > 180 && direct_px[3] == 255,
            "explicit Clear(COLOR) must overwrite LoadOp::Clear(TRANSPARENT) (got {:?})",
            &direct_px[0..4]
        );

        let depth_then_blit: CommandBatch = vec![
            Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::DEPTH,
                color: [0.0; 4],
                depth: 1.0,
                stencil: 0,
            },
            Command::Draw(commands::Draw {
                mesh: 2,
                submesh: 0,
                material: 11,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::EndFrame,
        ]
        .into();
        assert!(
            renderer.plan_direct_swapchain(&depth_then_blit, 1).is_ok(),
            "Clear(DEPTH) followed by FinalBlitPass must plan direct-to-swapchain"
        );
    }

    // 3t. Existing clean material switched in-batch to a `GrabPass` shader MUST return
    //     `Err("material_update")` when drawn onto screen `0`.
    {
        let switch_to_grab: CommandBatch = vec![
            Command::BeginFrame {
                screen_width: 8,
                screen_height: 8,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::UpdateMaterial(commands::UpdateMaterial {
                handle: 11,
                shader: PropName::intern("Test/GrabSwitchBlit"),
                render_queue: 2000,
                keywords: commands::ArenaRange::EMPTY,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::COLOR,
                color: [0.0; 4],
                depth: 1.0,
                stencil: 0,
            },
            Command::Draw(commands::Draw {
                mesh: 2,
                submesh: 0,
                material: 11,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                main_texture: 0,
                clip: None,
                raw_winding: false,
                flip_winding: false,
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
            }),
            Command::EndFrame,
        ]
        .into();
        assert_eq!(
            renderer.plan_direct_swapchain(&switch_to_grab, 1),
            Err("material_update"),
            "switching an existing material's shader to GrabPass in-batch must fall back"
        );
    }

    // 3u. Deferred GLES uploads queued before `execute()` drains them: unrelated offscreen mesh
    //     uploads must not break direct-to-swapchain, whereas pending updates targeting the
    //     screen-0 mesh or screen-0 material must reject stale metadata.
    {
        renderer
            .batch
            .pending_gles_uploads
            .push(Upload::ReleaseMesh(999));
        assert!(
            renderer
                .plan_direct_swapchain(&make_urp_final_blit_frame(0), 1)
                .is_ok(),
            "unrelated pending GLES mesh upload must not block direct-to-swapchain"
        );
        renderer.batch.pending_gles_uploads.clear();

        renderer
            .batch
            .pending_gles_uploads
            .push(Upload::ReleaseMesh(2));
        assert_eq!(
            renderer.plan_direct_swapchain(&make_urp_final_blit_frame(0), 1),
            Err("no_fullscreen_overwrite"),
            "pending GLES upload touching screen-0 mesh must reject stale fullscreen_coverage"
        );
        renderer.batch.pending_gles_uploads.clear();

        renderer
            .batch
            .pending_gles_uploads
            .push(Upload::UpdateMaterial(
                11,
                owned::Material {
                    shader: "Test/GrabSwitchBlit".into(),
                    ..Default::default()
                },
            ));
        assert_eq!(
            renderer.plan_direct_swapchain(&make_urp_final_blit_frame(0), 1),
            Err("material_update"),
            "pending GLES material shader switch targeting screen-0 draw must reject"
        );
        renderer.batch.pending_gles_uploads.clear();
    }

    let _ = std::fs::remove_dir_all(tmp_dir);
}
