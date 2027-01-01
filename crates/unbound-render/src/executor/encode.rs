//! Render pass coalescing, command encoding, GPU submission/timing, and pixel/texture readback.

use super::*;
use std::cell::RefCell;

thread_local! {
    /// Reusable scratch buffer for coalescing static-batch `multi_draw` index ranges on
    /// backends without `MULTI_DRAW_INDIRECT` (e.g. OpenGL ES 3.0), avoiding per-frame
    /// heap allocations and keeping `BatchState::multi_draw_ranges` immutable across passes.
    static MULTI_DRAW_COALESCE_SCRATCH: RefCell<Vec<(u32, u32)>> = const { RefCell::new(Vec::new()) };
}

/// Returns whether a static-batch `multi_draw` call can safely sort its index sub-ranges before
/// coalescing contiguous neighbours on non-indirect backends.
///
/// Reordering requires depth-writing with a standard depth-rejecting compare function, no stencil
/// writes, no writable storage buffers, and (for passes with color attachments) no color blending
/// and no framebuffer fetch.
#[inline]
pub(super) fn multi_draw_allow_reorder(
    is_shadow_pass: bool,
    draw_flags: u8,
    framebuffer_fetch: u8,
) -> bool {
    let writes_depth = draw_flags & DRAW_FLAG_WRITES_DEPTH != 0;
    let writes_stencil = draw_flags & DRAW_FLAG_WRITES_STENCIL != 0;
    let writes_buffers = draw_flags & DRAW_FLAG_WRITES_BUFFERS != 0;
    let order_sensitive_ztest = draw_flags & DRAW_FLAG_ORDER_SENSITIVE_ZTEST != 0;
    if !writes_depth || writes_stencil || writes_buffers || order_sensitive_ztest {
        return false;
    }
    if is_shadow_pass {
        // Depth-only pass (`format == None`) has no color attachment, so blend/FBF do not apply.
        true
    } else {
        let blended = draw_flags & DRAW_FLAG_BLENDED != 0;
        !blended && framebuffer_fetch == 0
    }
}

/// Coalesces contiguous `(first_index, index_count)` ranges into `out` (reusing its capacity).
///
/// - When `allow_reorder` is `true` (order-invariant opaque / depth-only / shadow passes), ranges
///   are sorted by `(first_index, index_count)` before merging contiguous neighbours, collapsing
///   front-to-back-reordered static-batch sub-objects back into minimal `draw_indexed` calls.
/// - When `allow_reorder` is `false` (transparent, blended, `ZTest Always`, stencil-writing,
///   framebuffer-fetch, or storage-buffer-writing passes), only already-adjacent contiguous ranges
///   are merged so exact draw order is preserved.
/// - Overlapping or `u32`-overflowing ranges are never merged; zero-count ranges are skipped.
pub(super) fn coalesce_multi_draw_ranges(
    ranges: &[(u32, u32)],
    allow_reorder: bool,
    out: &mut Vec<(u32, u32)>,
) {
    out.clear();
    if ranges.is_empty() {
        return;
    }
    if allow_reorder {
        out.extend(ranges.iter().copied().filter(|&(_, count)| count > 0));
        if out.len() <= 1 {
            return;
        }
        out.sort_unstable_by_key(|&(first, count)| (first, count));
        let mut write = 1usize;
        for read in 1..out.len() {
            let (first, count) = out[read];
            let (prev_first, prev_count) = out[write - 1];
            if prev_first.checked_add(prev_count) == Some(first)
                && first.checked_add(count).is_some()
            {
                out[write - 1].1 = prev_count + count;
            } else {
                out[write] = (first, count);
                write += 1;
            }
        }
        out.truncate(write);
    } else {
        for &(first, count) in ranges {
            if count == 0 {
                continue;
            }
            if let Some(last) = out.last_mut()
                && last.0.checked_add(last.1) == Some(first)
                && first.checked_add(count).is_some()
            {
                last.1 += count;
            } else {
                out.push((first, count));
            }
        }
    }
}

/// Depth/stencil attachment store/read-only policy chosen per `Op::Pass`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DepthPolicy {
    /// Preserve depth/stencil in DRAM for later passes or future frames.
    Store,
    /// Depth/stencil is provably overwritten before any reader or its RT is released mid-frame:
    /// use `StoreOp::Discard` (emits `glInvalidateFramebuffer` on GLES3 and skips DRAM tile
    /// writeback on Metal/Vulkan TBDR GPUs).
    Discard,
    /// Pass neither clears nor writes depth/stencil: bind depth/stencil read-only (`None` ops),
    /// preserving contents 100% while avoiding DRAM depth writeback on Metal/Vulkan TBDR GPUs.
    ReadOnly,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PassAttachmentPolicy {
    pub(super) depth: DepthPolicy,
    /// Bitmask of color slots (`0` = primary, `1..8` = extra `0..7`) whose MSAA attachment uses
    /// `StoreOp::Discard` alongside `resolve_target: Some(...)`.
    pub(super) msaa_discard_mask: u8,
    /// Bitmask of color slots (`0..8`) whose MSAA discard happens at `EndFrame` on a persistent
    /// target (not released or overwritten in-batch), so `discarded_msaa` must record it for
    /// cross-frame `LoadOp::Load` seeding safety.
    pub(super) msaa_mark_discarded_mask: u8,
}

impl Default for PassAttachmentPolicy {
    fn default() -> Self {
        Self {
            depth: DepthPolicy::Store,
            msaa_discard_mask: 0,
            msaa_mark_discarded_mask: 0,
        }
    }
}

/// Sentinel `program_id` used by [`PassStateCache`] for `PassItem::Clear` pipelines, which bind
/// group 0 with a single dynamic offset (`draw_layout`) and share no higher bind groups with
/// compiled shader programs.
const CLEAR_PROGRAM_ID: u32 = u32::MAX;

/// Zero-allocation stack-resident render-pass state cache pre-seeded with WebGPU's guaranteed
/// initial `begin_render_pass` state (`viewport = [0, 0, W, H]`, `scissor = [0, 0, W, H]`,
/// `stencil_reference = 0`).
struct PassStateCache<'a> {
    viewport: [f32; 4],
    raw_scissor: [u32; 4],
    stencil: u32,
    srp_bundle: Option<*const SrpBindBundle>,
    pipeline: Option<&'a wgpu::RenderPipeline>,
    program_id: Option<u32>,
    group0: Option<(
        &'a wgpu::BindGroup,
        [u32; compiled::MAX_UNIFORM_BINDINGS + 1],
        usize,
    )>,
    group1: Option<&'a wgpu::BindGroup>,
    group2: Option<&'a wgpu::BindGroup>,
    group3: Option<&'a wgpu::BindGroup>,
    mesh: Option<(*const resources::GpuMeshBuffers, u32)>,
    mesh_mask: u8,
    vb: [Option<(&'a wgpu::Buffer, u64)>; 8],
    ib: Option<(&'a wgpu::Buffer, wgpu::IndexFormat)>,
    #[cfg(test)]
    stats: TileOptStats,
}

impl<'a> PassStateCache<'a> {
    #[inline]
    fn new(width: u32, height: u32) -> Self {
        Self {
            viewport: [0.0, 0.0, width as f32, height as f32],
            raw_scissor: [0, 0, width, height],
            stencil: 0,
            srp_bundle: None,
            pipeline: None,
            program_id: None,
            group0: None,
            group1: None,
            group2: None,
            group3: None,
            mesh: None,
            mesh_mask: 0,
            vb: [None; 8],
            ib: None,
            #[cfg(test)]
            stats: TileOptStats::default(),
        }
    }

    #[inline]
    fn set_viewport(
        &mut self,
        rp: &mut wgpu::RenderPass<'a>,
        viewport: [f32; 4],
        target_height: u32,
        top_down: bool,
    ) {
        if self.viewport == viewport {
            #[cfg(test)]
            {
                self.stats.state_viewport_skips += 1;
            }
            return;
        }
        let y = if top_down {
            target_height as f32 - viewport[1] - viewport[3]
        } else {
            viewport[1]
        };
        rp.set_viewport(viewport[0], y, viewport[2], viewport[3], 0.0, 1.0);
        self.viewport = viewport;
        #[cfg(test)]
        {
            self.stats.state_viewport_sets += 1;
        }
    }

    #[inline]
    fn set_scissor(
        &mut self,
        rp: &mut wgpu::RenderPass<'a>,
        raw_scissor: [u32; 4],
        target_height: u32,
        top_down: bool,
    ) {
        if self.raw_scissor == raw_scissor {
            #[cfg(test)]
            {
                self.stats.state_scissor_skips += 1;
            }
            return;
        }
        let y = if top_down {
            target_height.saturating_sub(raw_scissor[1] + raw_scissor[3])
        } else {
            raw_scissor[1]
        };
        rp.set_scissor_rect(raw_scissor[0], y, raw_scissor[2], raw_scissor[3]);
        self.raw_scissor = raw_scissor;
        #[cfg(test)]
        {
            self.stats.state_scissor_sets += 1;
        }
    }

    #[inline]
    fn set_stencil(&mut self, rp: &mut wgpu::RenderPass<'a>, stencil: u32) {
        if self.stencil == stencil {
            #[cfg(test)]
            {
                self.stats.state_stencil_skips += 1;
            }
            return;
        }
        rp.set_stencil_reference(stencil);
        self.stencil = stencil;
        #[cfg(test)]
        {
            self.stats.state_stencil_sets += 1;
        }
    }

    #[inline]
    fn set_pipeline(
        &mut self,
        rp: &mut wgpu::RenderPass<'a>,
        pipeline: &'a wgpu::RenderPipeline,
        program_id: u32,
        set_pass_calls: &mut u32,
    ) {
        if self.pipeline == Some(pipeline) {
            #[cfg(test)]
            {
                self.stats.state_pipeline_skips += 1;
            }
            return;
        }
        rp.set_pipeline(pipeline);
        self.pipeline = Some(pipeline);
        if self.program_id != Some(program_id) {
            // Different shader programs may have incompatible bind-group layouts (e.g. dynamic
            // uniform count in group 0), which invalidates all higher bind groups in WebGPU/Vulkan.
            self.group0 = None;
            self.group1 = None;
            self.group2 = None;
            self.group3 = None;
            self.program_id = Some(program_id);
        }
        *set_pass_calls = set_pass_calls.saturating_add(1);
        #[cfg(test)]
        {
            self.stats.state_pipeline_sets += 1;
        }
    }

    #[inline]
    fn set_clear_pipeline(
        &mut self,
        rp: &mut wgpu::RenderPass<'a>,
        pipeline: &'a wgpu::RenderPipeline,
    ) {
        self.srp_bundle = None;
        if self.pipeline != Some(pipeline) {
            rp.set_pipeline(pipeline);
            self.pipeline = Some(pipeline);
            #[cfg(test)]
            {
                self.stats.state_pipeline_sets += 1;
            }
        } else {
            #[cfg(test)]
            {
                self.stats.state_pipeline_skips += 1;
            }
        }
        if self.program_id != Some(CLEAR_PROGRAM_ID) {
            self.group0 = None;
            self.group1 = None;
            self.group2 = None;
            self.group3 = None;
            self.program_id = Some(CLEAR_PROGRAM_ID);
        }
    }

    #[inline]
    fn set_group0(
        &mut self,
        rp: &mut wgpu::RenderPass<'a>,
        bg: &'a wgpu::BindGroup,
        offsets: [u32; compiled::MAX_UNIFORM_BINDINGS + 1],
        count: usize,
    ) {
        let same = self.group0.as_ref().is_some_and(|(prev_bg, po, pc)| {
            *prev_bg == bg && *pc == count && po[..count] == offsets[..count]
        });
        if same {
            #[cfg(test)]
            {
                self.stats.state_bg_skips += 1;
            }
            return;
        }
        rp.set_bind_group(0, bg, &offsets[..count]);
        self.group0 = Some((bg, offsets, count));
        #[cfg(test)]
        {
            self.stats.state_bg_sets += 1;
        }
    }

    #[inline]
    fn set_group1(&mut self, rp: &mut wgpu::RenderPass<'a>, bg: &'a wgpu::BindGroup) {
        if self.group1 == Some(bg) {
            #[cfg(test)]
            {
                self.stats.state_bg_skips += 1;
            }
            return;
        }
        rp.set_bind_group(1, bg, &[]);
        self.group1 = Some(bg);
        #[cfg(test)]
        {
            self.stats.state_bg_sets += 1;
        }
    }

    #[inline]
    fn set_group2(&mut self, rp: &mut wgpu::RenderPass<'a>, bg: &'a wgpu::BindGroup) {
        if self.group2 == Some(bg) {
            #[cfg(test)]
            {
                self.stats.state_bg_skips += 1;
            }
            return;
        }
        rp.set_bind_group(2, bg, &[]);
        self.group2 = Some(bg);
        #[cfg(test)]
        {
            self.stats.state_bg_sets += 1;
        }
    }

    #[inline]
    fn set_group3(&mut self, rp: &mut wgpu::RenderPass<'a>, bg: &'a wgpu::BindGroup) {
        if self.group3 == Some(bg) {
            #[cfg(test)]
            {
                self.stats.state_bg_skips += 1;
            }
            return;
        }
        rp.set_bind_group(3, bg, &[]);
        self.group3 = Some(bg);
        #[cfg(test)]
        {
            self.stats.state_bg_sets += 1;
        }
    }

    #[inline]
    fn set_vb(
        &mut self,
        rp: &mut wgpu::RenderPass<'a>,
        slot: u32,
        buf: &'a wgpu::Buffer,
        off: u64,
    ) {
        let idx = slot as usize;
        if self.vb[idx] == Some((buf, off)) {
            #[cfg(test)]
            {
                self.stats.state_vb_skips += 1;
            }
            return;
        }
        rp.set_vertex_buffer(slot, buf.slice(off..));
        self.vb[idx] = Some((buf, off));
        #[cfg(test)]
        {
            self.stats.state_vb_sets += 1;
        }
    }

    #[inline]
    fn set_ib(
        &mut self,
        rp: &mut wgpu::RenderPass<'a>,
        buf: &'a wgpu::Buffer,
        fmt: wgpu::IndexFormat,
    ) {
        if self.ib == Some((buf, fmt)) {
            #[cfg(test)]
            {
                self.stats.state_ib_skips += 1;
            }
            return;
        }
        rp.set_index_buffer(buf.slice(..), fmt);
        self.ib = Some((buf, fmt));
        #[cfg(test)]
        {
            self.stats.state_ib_sets += 1;
        }
    }
}

pub(super) enum TextureReadPlan {
    Immediate(Option<Vec<u8>>),
    Copy {
        source: wgpu::Texture,
        mip: u32,
        layer: u32,
        x0: u32,
        y0: u32,
        w: u32,
        h: u32,
        row: u32,
        copy_len: u64,
        decode: readback::TextureDecodeParams,
    },
}

impl UnityRenderer {
    /// Encodes and queues the work planned so far (before a GPU fence, readback, or budget overflow).
    /// Returns `true` if a GPU submission was issued.
    pub(super) fn flush_ops(&mut self, ops: &mut Vec<Op>, open: &mut bool) -> bool {
        if ops.is_empty()
            && self.batch.pre_stage_copies.is_empty()
            && self.batch.pre_stage_direct_copies.is_empty()
            && self.batch.pre_stage_mesh_copies.is_empty()
        {
            return false;
        }
        self.process_packed(ops);
        self.encode(std::mem::take(ops));
        self.reset_pending_batch();
        *open = false;
        true
    }

    pub(super) fn recycle_passes_scratch(&mut self, mut passes: Vec<Op>) {
        debug_assert!(passes.is_empty());
        if passes.capacity() > self.batch.passes_scratch.capacity() {
            if passes.capacity() > MAX_POOLED_PASSES_CAP {
                passes.shrink_to(MAX_POOLED_PASSES_CAP);
            }
            self.batch.passes_scratch = passes;
        }
    }

    /// Returns `true` when `p` contains at least one item whose clamped viewport has non-zero area.
    #[inline]
    pub(super) fn pass_has_drawable_items(p: &Pass) -> bool {
        p.items.iter().any(|item| {
            let v = match item {
                PassItem::Clear(_, _, v, _) => clamp_viewport(*v, p.target.width, p.target.height),
                PassItem::Draw(d) => d.viewport,
            };
            v[2] > 0.0 && v[3] > 0.0
        })
    }

    /// Returns `true` when `op` is a render pass with no drawable items, no clears, no resolves,
    /// no deferred mip generation, and no side-effect copies — a pure GPU no-op that can be dropped.
    pub(super) fn is_noop_empty_pass(op: &Op) -> bool {
        matches!(
            op,
            Op::Pass(p)
                if !Self::pass_has_drawable_items(p)
                    && p.args.is_empty()
                    && p.windows.is_empty()
                    && p.seed.is_none()
                    && p.native_depth.is_none()
                    && matches!(p.color_load, wgpu::LoadOp::Load)
                    && p.extra_color_loads
                        .iter()
                        .all(|l| matches!(l, wgpu::LoadOp::Load))
                    && p.depth_clear.is_none()
                    && p.target.resolve.is_none()
                    && !p.target.auto_mips
                    && p.target.native_packed == wgpu::MetalPackedFormat::None
                    && p.target.extra.iter().all(|e| {
                        e.resolve.is_none()
                            && !e.auto_mips
                            && e.native_packed == wgpu::MetalPackedFormat::None
                    })
        )
    }

    /// Folds consecutive empty clear-only render passes into the immediately following draw pass
    /// when that pass binds the same color/resolve/depth attachments (avoiding standalone
    /// clear-store + reload DRAM round-trips on tile-based GPUs, including multi-RT G-buffer and
    /// MSAA clear runs). Never reorders a clear past any draw pass, non-pass op, or kept clear
    /// targeting the same attachment.
    pub(super) fn coalesce_empty_clear_passes(passes: &mut Vec<Op>) -> u64 {
        let len = passes.len();
        if len < 2 {
            return 0;
        }
        let pass_clears_any_color = |p: &Pass| {
            matches!(p.color_load, wgpu::LoadOp::Clear(_))
                || p.extra_color_loads
                    .iter()
                    .any(|l| matches!(l, wgpu::LoadOp::Clear(_)))
        };
        let is_foldable_clear = |op: &Op| match op {
            Op::Pass(p) => {
                // Never fold or drop a pass that generates automatic mipmaps or performs an MSAA
                // resolve on an uncleared (`LoadOp::Load`) attachment — those have observable GPU
                // side effects even when `items` is empty.
                let uncleared_primary_resolve =
                    matches!(p.color_load, wgpu::LoadOp::Load) && p.target.resolve.is_some();
                let uncleared_extra_resolve = p.target.extra.iter().enumerate().any(|(k, e)| {
                    let load = p.extra_color_loads.get(k).copied().unwrap_or(p.color_load);
                    matches!(load, wgpu::LoadOp::Load) && e.resolve.is_some()
                });
                p.items.is_empty()
                    && p.args.is_empty()
                    && p.windows.is_empty()
                    && p.seed.is_none()
                    && p.native_depth.is_none()
                    && !p.target.auto_mips
                    && p.target.native_packed == wgpu::MetalPackedFormat::None
                    && p.target
                        .extra
                        .iter()
                        .all(|e| !e.auto_mips && e.native_packed == wgpu::MetalPackedFormat::None)
                    && !uncleared_primary_resolve
                    && !uncleared_extra_resolve
                    && (pass_clears_any_color(p) || p.depth_clear.is_some())
            }
            _ => false,
        };
        let mut drop_stack = [false; 64];
        let mut drop_heap = Vec::new();
        let drop_mask: &mut [bool] = if len <= drop_stack.len() {
            &mut drop_stack[..len]
        } else {
            drop_heap.resize(len, false);
            &mut drop_heap
        };
        let mut folded_count = 0u64;
        let mut i = 0;
        while i < len {
            if !is_foldable_clear(&passes[i]) {
                i += 1;
                continue;
            }
            let run_start = i;
            let mut j = i + 1;
            while j < len && is_foldable_clear(&passes[j]) {
                j += 1;
            }
            if j < len
                && matches!(
                    &passes[j],
                    Op::Pass(next)
                        if next.seed.is_none()
                            && next.target.native_packed == wgpu::MetalPackedFormat::None
                            && next
                                .target
                                .extra
                                .iter()
                                .all(|e| e.native_packed == wgpu::MetalPackedFormat::None)
                )
            {
                let (prefix, tail) = passes.split_at_mut(j);
                let Op::Pass(next) = &mut tail[0] else {
                    unreachable!();
                };
                let mut blocked_colors_stack: [Option<(&wgpu::TextureView, Option<u32>)>; 16] =
                    [None; 16];
                let mut blocked_colors_len = 0usize;
                let mut blocked_colors_heap: Vec<(&wgpu::TextureView, Option<u32>)> = Vec::new();
                let mut blocked_depths_stack: [Option<&wgpu::TextureView>; 8] = [None; 8];
                let mut blocked_depths_len = 0usize;
                let mut blocked_depths_heap: Vec<&wgpu::TextureView> = Vec::new();

                let is_color_blocked =
                    |view: &wgpu::TextureView,
                     slice: Option<u32>,
                     stack: &[Option<(&wgpu::TextureView, Option<u32>)>],
                     stack_len: usize,
                     heap: &[(&wgpu::TextureView, Option<u32>)]| {
                        stack[..stack_len]
                            .iter()
                            .flatten()
                            .any(|&(v, s)| v == view && s == slice)
                            || heap.iter().any(|&(v, s)| v == view && s == slice)
                    };
                let is_depth_blocked =
                    |view: &wgpu::TextureView,
                     stack: &[Option<&wgpu::TextureView>],
                     stack_len: usize,
                     heap: &[&wgpu::TextureView]| {
                        stack[..stack_len].iter().flatten().any(|&v| v == view)
                            || heap.iter().any(|&v| v == view)
                    };
                let find_matching_slot = |next: &Pass,
                                          view: &wgpu::TextureView,
                                          slice: Option<u32>,
                                          resolve: Option<&wgpu::TextureView>|
                 -> Option<usize> {
                    if next.target.color.as_ref() == Some(view)
                        && next.target.depth_slice == slice
                        && next.target.resolve.as_ref() == resolve
                    {
                        Some(0)
                    } else {
                        next.target
                            .extra
                            .iter()
                            .position(|e| {
                                &e.color == view
                                    && e.depth_slice == slice
                                    && e.resolve.as_ref() == resolve
                            })
                            .map(|k| k + 1)
                    }
                };

                for idx in (run_start..j).rev() {
                    let Op::Pass(p) = &prefix[idx] else {
                        continue;
                    };
                    let clears_depth = p.depth_clear.is_some();
                    let depth_blocked = clears_depth
                        && p.target.depth.as_ref().is_some_and(|dv| {
                            is_depth_blocked(
                                dv,
                                &blocked_depths_stack,
                                blocked_depths_len,
                                &blocked_depths_heap,
                            )
                        });
                    let can_fold_depth = !clears_depth
                        || (!depth_blocked
                            && p.target.depth.is_some()
                            && next.target.depth == p.target.depth);

                    // Match every color attachment that `p` clears (slot 0 + extra slots).
                    let mut matched_slots: [Option<(usize, wgpu::LoadOp<wgpu::Color>)>; 8] =
                        [None; 8];
                    let mut matched_len = 0usize;
                    let mut can_fold_colors = true;

                    if matches!(p.color_load, wgpu::LoadOp::Clear(_)) {
                        if let Some(pv) = p.target.color.as_ref() {
                            if is_color_blocked(
                                pv,
                                p.target.depth_slice,
                                &blocked_colors_stack,
                                blocked_colors_len,
                                &blocked_colors_heap,
                            ) {
                                can_fold_colors = false;
                            } else if let Some(slot) = find_matching_slot(
                                next,
                                pv,
                                p.target.depth_slice,
                                p.target.resolve.as_ref(),
                            ) {
                                matched_slots[matched_len] = Some((slot, p.color_load));
                                matched_len += 1;
                            } else {
                                can_fold_colors = false;
                            }
                        }
                    }
                    if can_fold_colors && !p.target.extra.is_empty() {
                        if p.target.extra.len() >= matched_slots.len() {
                            can_fold_colors = false;
                        } else {
                            for (k, e) in p.target.extra.iter().enumerate() {
                                let op =
                                    p.extra_color_loads.get(k).copied().unwrap_or(p.color_load);
                                if !matches!(op, wgpu::LoadOp::Clear(_)) {
                                    continue;
                                }
                                if is_color_blocked(
                                    &e.color,
                                    e.depth_slice,
                                    &blocked_colors_stack,
                                    blocked_colors_len,
                                    &blocked_colors_heap,
                                ) {
                                    can_fold_colors = false;
                                    break;
                                }
                                if let Some(slot) = find_matching_slot(
                                    next,
                                    &e.color,
                                    e.depth_slice,
                                    e.resolve.as_ref(),
                                ) {
                                    matched_slots[matched_len] = Some((slot, op));
                                    matched_len += 1;
                                } else {
                                    can_fold_colors = false;
                                    break;
                                }
                            }
                        }
                    }

                    if can_fold_colors && can_fold_depth {
                        for &(slot, clear_op) in matched_slots[..matched_len].iter().flatten() {
                            if slot == 0 {
                                if !next.target.extra.is_empty()
                                    && next.extra_color_loads.is_empty()
                                {
                                    next.extra_color_loads = ExtraColorLoads::fill(
                                        next.color_load,
                                        next.target.extra.len(),
                                    );
                                }
                                if matches!(next.color_load, wgpu::LoadOp::Load) {
                                    next.color_load = clear_op;
                                }
                            } else {
                                let extra_idx = slot - 1;
                                if next.extra_color_loads.is_empty() {
                                    next.extra_color_loads = ExtraColorLoads::fill(
                                        next.color_load,
                                        next.target.extra.len(),
                                    );
                                }
                                if matches!(next.extra_color_loads[extra_idx], wgpu::LoadOp::Load) {
                                    next.extra_color_loads[extra_idx] = clear_op;
                                }
                            }
                        }
                        if clears_depth && next.depth_clear.is_none() {
                            next.depth_clear = p.depth_clear;
                        }
                        drop_mask[idx] = true;
                        folded_count += 1;
                    } else {
                        if matches!(p.color_load, wgpu::LoadOp::Clear(_))
                            && let Some(pv) = p.target.color.as_ref()
                        {
                            if blocked_colors_len < blocked_colors_stack.len() {
                                blocked_colors_stack[blocked_colors_len] =
                                    Some((pv, p.target.depth_slice));
                                blocked_colors_len += 1;
                            } else {
                                blocked_colors_heap.push((pv, p.target.depth_slice));
                            }
                        }
                        for (k, e) in p.target.extra.iter().enumerate() {
                            let op = p.extra_color_loads.get(k).copied().unwrap_or(p.color_load);
                            if matches!(op, wgpu::LoadOp::Clear(_)) {
                                if blocked_colors_len < blocked_colors_stack.len() {
                                    blocked_colors_stack[blocked_colors_len] =
                                        Some((&e.color, e.depth_slice));
                                    blocked_colors_len += 1;
                                } else {
                                    blocked_colors_heap.push((&e.color, e.depth_slice));
                                }
                            }
                        }
                        if clears_depth && let Some(dv) = p.target.depth.as_ref() {
                            if blocked_depths_len < blocked_depths_stack.len() {
                                blocked_depths_stack[blocked_depths_len] = Some(dv);
                                blocked_depths_len += 1;
                            } else {
                                blocked_depths_heap.push(dv);
                            }
                        }
                    }
                }
            }
            i = j;
        }
        if folded_count > 0 {
            let mut idx = 0;
            passes.retain(|_| {
                let keep = !drop_mask[idx];
                idx += 1;
                keep
            });
        }
        folded_count
    }

    /// Computes depth/stencil (`Store` / `Discard` / `ReadOnly`) and MSAA color `StoreOp::Discard`
    /// policies for every op in `passes` in a single reverse linear pass (`O(P * A)`), reusing
    /// caller-owned scratch maps so steady-state frames perform zero heap allocations.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn analyze_attachment_policies(
        passes: &[Op],
        closing_frame: bool,
        depth_sampled: &HashSet<wgpu::Texture>,
        released_depth: &HashSet<wgpu::Texture>,
        released_msaa: &HashSet<wgpu::Texture>,
        depth_next: &mut rustc_hash::FxHashMap<wgpu::Texture, DepthNextUse>,
        msaa_next: &mut rustc_hash::FxHashMap<wgpu::Texture, MsaaNextUse>,
        out: &mut [PassAttachmentPolicy],
    ) {
        debug_assert_eq!(passes.len(), out.len());
        depth_next.clear();
        msaa_next.clear();

        let mut next_async_readback: Option<usize> = None;
        let mut next_shader_reader: Option<usize> = None;

        #[allow(clippy::too_many_arguments)]
        let analyze_msaa = |msaa_next: &rustc_hash::FxHashMap<wgpu::Texture, MsaaNextUse>,
                            next_async_readback: Option<usize>,
                            msaa_view: &wgpu::TextureView,
                            resolve_view: Option<&wgpu::TextureView>,
                            format: wgpu::TextureFormat,
                            depth_slice: Option<u32>,
                            native_packed: wgpu::MetalPackedFormat,
                            bind_ms: bool,
                            plugin_shared: bool|
         -> (bool, bool) {
            let Some(resolve_view) = resolve_view else {
                return (false, false);
            };
            if bind_ms || plugin_shared || resources::is_integer(format) {
                return (false, false);
            }
            let msaa_tex = msaa_view.texture();
            if msaa_tex.sample_count() <= 1 {
                return (false, false);
            }
            let (read_before_overwrite, overwritten_in_batch) = match msaa_next.get(msaa_tex) {
                Some(MsaaNextUse::Clear {
                    op_idx,
                    view,
                    depth_slice: clear_ds,
                }) => {
                    if next_async_readback.is_some_and(|ja| ja < *op_idx) {
                        (true, false)
                    } else if view == msaa_view && *clear_ds == depth_slice {
                        (false, true)
                    } else {
                        (true, false)
                    }
                }
                Some(MsaaNextUse::Read(_)) => (true, false),
                None => (next_async_readback.is_some(), false),
            };
            if read_before_overwrite {
                return (false, false);
            }
            if overwritten_in_batch || released_msaa.contains(msaa_tex) {
                return (true, false);
            }
            if closing_frame
                && depth_slice.is_none()
                && msaa_tex.depth_or_array_layers() == 1
                && msaa_tex.mip_level_count() == 1
                && native_packed == wgpu::MetalPackedFormat::None
                && resolve_view.texture().dimension() == wgpu::TextureDimension::D2
                && resolve_view
                    .texture()
                    .usage()
                    .contains(wgpu::TextureUsages::TEXTURE_BINDING)
            {
                return (true, true);
            }
            (false, false)
        };

        let record_msaa_slot =
            |msaa_next: &mut rustc_hash::FxHashMap<wgpu::Texture, MsaaNextUse>,
             idx: usize,
             cv: &wgpu::TextureView,
             depth_slice: Option<u32>,
             load: wgpu::LoadOp<wgpu::Color>| {
                let tex = cv.texture();
                if tex.sample_count() <= 1 {
                    return;
                }
                let is_clear = matches!(load, wgpu::LoadOp::Clear(_));
                if let Some(existing) = msaa_next.get_mut(tex) {
                    match existing {
                        MsaaNextUse::Read(prev_idx) if *prev_idx == idx => return,
                        MsaaNextUse::Clear {
                            op_idx,
                            view,
                            depth_slice: prev_ds,
                        } if *op_idx == idx => {
                            if !is_clear || view != cv || *prev_ds != depth_slice {
                                *existing = MsaaNextUse::Read(idx);
                            }
                            return;
                        }
                        _ => {
                            *existing = if is_clear {
                                MsaaNextUse::Clear {
                                    op_idx: idx,
                                    view: cv.clone(),
                                    depth_slice,
                                }
                            } else {
                                MsaaNextUse::Read(idx)
                            };
                            return;
                        }
                    }
                }
                let entry = if is_clear {
                    MsaaNextUse::Clear {
                        op_idx: idx,
                        view: cv.clone(),
                        depth_slice,
                    }
                } else {
                    MsaaNextUse::Read(idx)
                };
                msaa_next.insert(tex.clone(), entry);
            };

        for (idx, op) in passes.iter().enumerate().rev() {
            let mut policy = PassAttachmentPolicy::default();
            match op {
                Op::Pass(p) => {
                    // 1. Depth / Stencil policy.
                    if let Some(depth_view) = p.target.depth.as_ref() {
                        let can_discard = p.native_depth.is_none()
                            && p.target.format.is_some()
                            && !p.target.depth_bind_ms
                            && !p.target.depth_plugin_shared;
                        let mut discarded = false;
                        if can_discard {
                            let depth_tex = depth_view.texture();
                            let sampled_by_shader =
                                !p.target.screen && depth_sampled.contains(depth_tex);
                            let j_async = next_async_readback;
                            let j_shader = if sampled_by_shader {
                                next_shader_reader
                            } else {
                                None
                            };
                            let (read_before_overwrite, overwritten_in_batch) =
                                match depth_next.get(depth_tex) {
                                    Some(DepthNextUse::Overwrite { op_idx, view }) => {
                                        if j_async.is_some_and(|ja| ja < *op_idx)
                                            || j_shader.is_some_and(|js| js < *op_idx)
                                        {
                                            (true, false)
                                        } else if view == depth_view {
                                            (false, true)
                                        } else {
                                            (true, false)
                                        }
                                    }
                                    Some(DepthNextUse::Read) => (true, false),
                                    None => (j_async.is_some() || j_shader.is_some(), false),
                                };
                            if !read_before_overwrite
                                && (overwritten_in_batch
                                    || (!p.target.screen && released_depth.contains(depth_tex)))
                            {
                                policy.depth = DepthPolicy::Discard;
                                discarded = true;
                            }
                        }
                        if !discarded
                            && p.native_depth.is_none()
                            && p.depth_clear.is_none()
                            && !p.writes_depth
                            && !p.writes_stencil
                        {
                            policy.depth = DepthPolicy::ReadOnly;
                        }
                    }

                    // 2. MSAA color attachment `StoreOp::Discard` policy (slots 0..8).
                    if let (Some(view), Some(format)) = (p.target.color.as_ref(), p.target.format) {
                        let (discard, mark) = analyze_msaa(
                            msaa_next,
                            next_async_readback,
                            view,
                            p.target.resolve.as_ref(),
                            format,
                            p.target.depth_slice,
                            p.target.native_packed,
                            p.target.color_bind_ms,
                            p.target.color_plugin_shared,
                        );
                        if discard {
                            policy.msaa_discard_mask |= 1u8 << 0;
                        }
                        if mark {
                            policy.msaa_mark_discarded_mask |= 1u8 << 0;
                        }
                    }
                    for (k, e) in p.target.extra.iter().enumerate() {
                        if k + 1 >= 8 {
                            break;
                        }
                        let (discard, mark) = analyze_msaa(
                            msaa_next,
                            next_async_readback,
                            &e.color,
                            e.resolve.as_ref(),
                            e.format,
                            e.depth_slice,
                            e.native_packed,
                            e.color_bind_ms,
                            e.color_plugin_shared,
                        );
                        if discard {
                            policy.msaa_discard_mask |= 1u8 << (k + 1);
                        }
                        if mark {
                            policy.msaa_mark_discarded_mask |= 1u8 << (k + 1);
                        }
                    }

                    // Update reverse-pass lookahead state for earlier ops in `passes[..idx]`.
                    if let Some(dv) = p.target.depth.as_ref() {
                        let entry = if p.depth_clear.is_some() {
                            DepthNextUse::Overwrite {
                                op_idx: idx,
                                view: dv.clone(),
                            }
                        } else {
                            DepthNextUse::Read
                        };
                        depth_next.insert(dv.texture().clone(), entry);
                    }
                    if Self::pass_has_drawable_items(p) {
                        next_shader_reader = Some(idx);
                    }
                    if let Some(cv) = p.target.color.as_ref() {
                        record_msaa_slot(msaa_next, idx, cv, p.target.depth_slice, p.color_load);
                    }
                    for (k, e) in p.target.extra.iter().enumerate() {
                        let load = p.extra_color_loads.get(k).copied().unwrap_or(p.color_load);
                        record_msaa_slot(msaa_next, idx, &e.color, e.depth_slice, load);
                    }
                }
                Op::SelectionOutline(o) => {
                    let (discard, mark) = analyze_msaa(
                        msaa_next,
                        next_async_readback,
                        &o.dst_view,
                        o.resolve_view.as_ref(),
                        o.format,
                        None,
                        wgpu::MetalPackedFormat::None,
                        o.bind_ms,
                        o.plugin_shared,
                    );
                    if discard {
                        policy.msaa_discard_mask |= 1u8 << 0;
                    }
                    if mark {
                        policy.msaa_mark_discarded_mask |= 1u8 << 0;
                    }
                    let tex = o.dst_view.texture();
                    if tex.sample_count() > 1 {
                        msaa_next.insert(tex.clone(), MsaaNextUse::Read(idx));
                    }
                }
                Op::DepthCopy(c) => {
                    depth_next.insert(c.depth.texture().clone(), DepthNextUse::Read);
                }
                Op::DepthBlit(b) => {
                    let dst_entry = if !b.format.has_stencil_aspect() {
                        DepthNextUse::Overwrite {
                            op_idx: idx,
                            view: b.destination.clone(),
                        }
                    } else {
                        DepthNextUse::Read
                    };
                    depth_next.insert(b.destination.texture().clone(), dst_entry);
                    // Source read precedes destination overwrite (self-copy reads source).
                    depth_next.insert(b.source.texture().clone(), DepthNextUse::Read);
                }
                Op::Copy(c) => {
                    depth_next.insert(c.source.clone(), DepthNextUse::Read);
                    if c.source.sample_count() > 1 {
                        msaa_next.insert(c.source.clone(), MsaaNextUse::Read(idx));
                    }
                }
                Op::Mips(t, ..) => {
                    depth_next.insert(t.clone(), DepthNextUse::Read);
                }
                Op::AsyncReadback(Some(_)) => {
                    next_async_readback = Some(idx);
                }
                Op::Dispatch(_) => {
                    next_shader_reader = Some(idx);
                }
                _ => {}
            }
            out[idx] = policy;
        }

        // Release refcounted GPU texture/view clones while keeping map capacity warm.
        depth_next.clear();
        msaa_next.clear();
    }

    /// Returns any unused mapped staging chunks and recycles `passes` when an encode batch turns
    /// out to have no GPU work to submit.
    fn discard_empty_batch(&mut self, passes: Vec<Op>) {
        for dc in self.batch.pre_stage_direct_chunks.drain(..) {
            self.batch.staging_ring.return_mapped_unused(dc.chunk);
        }
        self.batch.pre_stage_direct_targets.clear();
        self.batch.pre_stage_direct_bytes = 0;
        let mut upload = self.shaders.compiled.take_mapped_upload();
        for (buf, sz, frame) in upload.unused_mapped.drain(..) {
            self.batch
                .staging_ring
                .return_mapped_unused(staging::AcquiredChunk::from_parts(buf, sz, frame));
        }
        for chunk in upload.chunks {
            self.batch
                .staging_ring
                .recycle(staging::AcquiredChunk::from_parts(
                    chunk.buffer,
                    chunk.size,
                    chunk.last_used_frame,
                ));
        }
        self.recycle_passes_scratch(passes);
    }

    /// Uploads the planned uniforms and staged writes through [`StagingRing`], encodes the passes
    /// into a single `CommandEncoder`, and submits once.
    pub(super) fn encode(&mut self, passes: Vec<Op>) {
        self.encode_frame(passes, false);
    }

    /// Encodes `passes` into a single `CommandEncoder` and submits once. When `closing_frame` is
    /// true and Vulkan timestamp timing is active, brackets the closing timestamp and resolve
    /// inside the same encoder and returns `true`.
    pub(super) fn encode_frame(&mut self, mut passes: Vec<Op>, closing_frame: bool) -> bool {
        let perf_t0 = crate::stage_profile::is_enabled().then(Instant::now);
        if passes.is_empty()
            && self.batch.pre_stage_copies.is_empty()
            && self.batch.pre_stage_direct_copies.is_empty()
            && self.batch.pre_stage_mesh_copies.is_empty()
        {
            self.discard_empty_batch(passes);
            return false;
        }
        if !self.frame.frame_debug_active {
            let before_noop = passes.len();
            passes.retain(|op| !Self::is_noop_empty_pass(op));
            #[cfg(test)]
            {
                self.gpu.tile_opt_stats.dropped_noop_passes +=
                    before_noop.saturating_sub(passes.len()) as u64;
            }
            let _ = before_noop;
        }
        let folded_clears = Self::coalesce_empty_clear_passes(&mut passes);
        #[cfg(test)]
        {
            self.gpu.tile_opt_stats.folded_clear_passes += folded_clears;
        }
        let _ = folded_clears;

        // Skip repeated empty depth-only shadow cascade clears when the depth view is already
        // uniformly clean at the exact requested `(depth_bits, stencil)`, updating clean state
        // in strict command order.
        if !passes.is_empty() {
            let mut skip_stack = [false; 64];
            let mut skip_heap = Vec::new();
            let skip_mask: &mut [bool] = if passes.len() <= skip_stack.len() {
                &mut skip_stack[..passes.len()]
            } else {
                skip_heap.resize(passes.len(), false);
                &mut skip_heap
            };
            let mut any_skipped = false;
            for (idx, op) in passes.iter().enumerate() {
                match op {
                    Op::Pass(p) => {
                        let is_empty_depth_only_clear = !self.frame.frame_debug_active
                            && p.target.format.is_none()
                            && p.target.color.is_none()
                            && p.target.extra.is_empty()
                            && p.native_depth.is_none()
                            && !p.target.depth_plugin_shared
                            && p.args.is_empty()
                            && p.windows.is_empty()
                            && !Self::pass_has_drawable_items(p)
                            && p.depth_clear.is_some();
                        if is_empty_depth_only_clear
                            && let (Some(dv), Some((d, s))) =
                                (p.target.depth.as_ref(), p.depth_clear)
                        {
                            let key = (d.to_bits(), s);
                            if self.targets.clean_depth_only_clear.get(dv) == Some(&key) {
                                skip_mask[idx] = true;
                                any_skipped = true;
                                #[cfg(test)]
                                {
                                    self.gpu.tile_opt_stats.skipped_empty_shadow_passes += 1;
                                }
                            } else {
                                self.targets.clean_depth_only_clear.insert(dv.clone(), key);
                            }
                        } else if let Some(dv) = p.target.depth.as_ref()
                            && (p.depth_clear.is_some() || p.writes_depth || p.writes_stencil)
                        {
                            self.targets
                                .clean_depth_only_clear
                                .retain(|v, _| v.texture() != dv.texture());
                        }
                    }
                    Op::DepthBlit(b) => {
                        self.targets
                            .clean_depth_only_clear
                            .retain(|v, _| v.texture() != b.destination.texture());
                    }
                    Op::Copy(c) => {
                        self.targets
                            .clean_depth_only_clear
                            .retain(|v, _| v.texture() != &c.destination);
                    }
                    _ => {}
                }
            }
            if any_skipped {
                let mut idx = 0usize;
                passes.retain(|_| {
                    let keep = !skip_mask[idx];
                    idx += 1;
                    keep
                });
            }
        }
        if passes.is_empty()
            && self.batch.pre_stage_copies.is_empty()
            && self.batch.pre_stage_direct_copies.is_empty()
            && self.batch.pre_stage_mesh_copies.is_empty()
            && !closing_frame
        {
            self.discard_empty_batch(passes);
            return false;
        }
        let mut policy_stack = [PassAttachmentPolicy::default(); 64];
        let mut policy_heap = Vec::new();
        let policies: &mut [PassAttachmentPolicy] = if passes.len() <= policy_stack.len() {
            &mut policy_stack[..passes.len()]
        } else {
            policy_heap.resize(passes.len(), PassAttachmentPolicy::default());
            &mut policy_heap
        };
        Self::analyze_attachment_policies(
            &passes,
            closing_frame,
            &self.shaders.depth_textures_sampled,
            &self.batch.released_depth_textures,
            &self.batch.released_msaa_textures,
            &mut self.batch.policy_depth_next,
            &mut self.batch.policy_msaa_next,
            policies,
        );
        let device = self.gpu.device.clone();
        const _: () = assert!(size_of::<DrawUniform>() == DRAW_SLOT as usize);
        let draw_bytes_len = self.batch.uniforms.len() * size_of::<DrawUniform>();
        let compiled_has_used = self.shaders.compiled.has_used();
        if draw_bytes_len > 0 || compiled_has_used {
            let bytes = self.batch.uniforms.len().max(1) as u64 * DRAW_SLOT;
            if self
                .batch
                .draw_buffer
                .as_ref()
                .is_none_or(|b| b.size() < bytes)
            {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("unbound draws"),
                    size: staging::rounded_buffer_size(
                        bytes,
                        DRAW_SLOT * 64,
                        device.limits().max_buffer_size,
                    ),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.batch.draw_bind_group =
                    Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("unbound draws"),
                        layout: &self.shaders.pipelines.draw_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &buffer,
                                offset: 0,
                                size: wgpu::BufferSize::new(size_of::<DrawUniform>() as u64),
                            }),
                        }],
                    }));
                self.batch.draw_buffer = Some(buffer);
                self.batch.draw_buffer_gen = self.batch.draw_buffer_gen.wrapping_add(1).max(1);
            }
        }
        let multi_draw_indirect_buf =
            if !self.batch.multi_draw_indirect_args.is_empty() && self.gpu.indirect_execution {
                let bytes = (self.batch.multi_draw_indirect_args.len() * 4) as u64;
                if self
                    .batch
                    .multi_draw_indirect_buf
                    .as_ref()
                    .is_none_or(|b| b.size() < bytes)
                {
                    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("unbound multi-draw indirect args"),
                        size: staging::rounded_buffer_size(
                            bytes,
                            4096,
                            device.limits().max_buffer_size,
                        ),
                        usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    self.batch.multi_draw_indirect_buf = Some(buffer);
                }
                let buf = self.batch.multi_draw_indirect_buf.as_ref().unwrap();
                self.gpu.queue.write_buffer(
                    buf,
                    0,
                    bytemuck::cast_slice(&self.batch.multi_draw_indirect_args),
                );
                Some(buf.clone())
            } else {
                None
            };
        let compiled_buffer = if compiled_has_used {
            self.shaders
                .compiled
                .prepare_buffers_and_groups(
                    &device,
                    self.batch.draw_buffer.as_ref().unwrap(),
                    self.batch.draw_buffer_gen,
                    size_of::<DrawUniform>() as u64,
                )
                .cloned()
        } else {
            None
        };
        let mut compiled_upload = if compiled_buffer.is_some() {
            let mut upload = self.shaders.compiled.take_mapped_upload();
            for (buf, sz, frame) in upload.unused_mapped.drain(..) {
                self.batch
                    .staging_ring
                    .return_mapped_unused(staging::AcquiredChunk::from_parts(buf, sz, frame));
            }
            Some(upload)
        } else {
            None
        };

        let pre_len = self.batch.pre_stage_uploads.len();
        let pre_aligned = pre_len.next_multiple_of(4);
        let in_batch_len = self.batch.staging_uploads.len();
        let in_batch_aligned = in_batch_len.next_multiple_of(4);
        let draw_aligned = draw_bytes_len.next_multiple_of(4);
        let compiled_fallback_len = if compiled_upload.as_ref().is_some_and(|u| u.has_fallback) {
            self.shaders.compiled.data_bytes().len()
        } else {
            0
        };
        let compiled_fallback_aligned = compiled_fallback_len.next_multiple_of(4);
        let compiled_fallback_dst = compiled_upload
            .as_ref()
            .map_or(0, |u| u.fallback_dst_offset);

        let pre_off = 0u64;
        let in_batch_off = pre_aligned as u64;
        let draw_off = in_batch_off + in_batch_aligned as u64;
        let compiled_off = draw_off + draw_aligned as u64;
        let total_upload_bytes = compiled_off + compiled_fallback_aligned as u64;

        if pre_len + in_batch_len > STAGING_HIGH_WATER_BYTES as usize {
            self.batch.staging_high_water_frame = self.frame.frame_number;
        }

        let mut ring_chunk =
            self.batch
                .staging_ring
                .acquire(&device, total_upload_bytes, self.frame.frame_number);
        let mut fallback_pre_buf: Option<wgpu::Buffer> = None;
        let mut fallback_in_batch_buf: Option<wgpu::Buffer> = None;

        let mut mapped_ok = false;
        if let Some(chunk) = ring_chunk.as_ref() {
            if let Ok(mut mapped) = chunk
                .buffer
                .slice(0..total_upload_bytes)
                .get_mapped_range_mut()
            {
                if pre_len > 0 {
                    mapped
                        .slice(..pre_len)
                        .copy_from_slice(&self.batch.pre_stage_uploads);
                    if pre_aligned > pre_len {
                        mapped.slice(pre_len..pre_aligned).fill(0);
                    }
                }
                if in_batch_len > 0 {
                    let s = in_batch_off as usize;
                    mapped
                        .slice(s..s + in_batch_len)
                        .copy_from_slice(&self.batch.staging_uploads);
                    if in_batch_aligned > in_batch_len {
                        mapped.slice(s + in_batch_len..s + in_batch_aligned).fill(0);
                    }
                }
                if draw_bytes_len > 0 {
                    let s = draw_off as usize;
                    mapped
                        .slice(s..s + draw_bytes_len)
                        .copy_from_slice(bytemuck::cast_slice(&self.batch.uniforms));
                }
                if compiled_fallback_len > 0 {
                    let s = compiled_off as usize;
                    mapped
                        .slice(s..s + compiled_fallback_len)
                        .copy_from_slice(self.shaders.compiled.data_bytes());
                    if compiled_fallback_aligned > compiled_fallback_len {
                        mapped
                            .slice(s + compiled_fallback_len..s + compiled_fallback_aligned)
                            .fill(0);
                    }
                }
                drop(mapped);
                chunk.buffer.unmap();
                mapped_ok = true;
            }
        }
        if !mapped_ok {
            ring_chunk = None;
        }
        if ring_chunk.is_none() && total_upload_bytes > 0 {
            // Fallback when total upload exceeds `device.limits().max_buffer_size`.
            if pre_len > 0 {
                let buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("unbound fallback pre-staging"),
                    size: pre_aligned as u64,
                    usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.gpu
                    .queue
                    .write_buffer(&buf, 0, &self.batch.pre_stage_uploads);
                fallback_pre_buf = Some(buf);
            }
            if in_batch_len > 0 {
                let buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("unbound fallback staging"),
                    size: in_batch_aligned as u64,
                    usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.gpu
                    .queue
                    .write_buffer(&buf, 0, &self.batch.staging_uploads);
                fallback_in_batch_buf = Some(buf);
            }
            if draw_bytes_len > 0 {
                self.gpu.queue.write_buffer(
                    self.batch.draw_buffer.as_ref().unwrap(),
                    0,
                    bytemuck::cast_slice(&self.batch.uniforms),
                );
            }
            if compiled_fallback_len > 0 {
                self.gpu.queue.write_buffer(
                    compiled_buffer.as_ref().unwrap(),
                    compiled_fallback_dst,
                    self.shaders.compiled.data_bytes(),
                );
            }
        }

        let draw_bg = self.batch.draw_bind_group.clone();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("unbound commands"),
        });
        if let Some(timing) = self.gpu.vulkan_timing.as_mut() {
            timing.begin_encoder(&mut encoder);
        }
        self.batch.indirect_args.clear_used_ranges(&mut encoder);
        if let Some(upload) = compiled_upload.as_ref()
            && let Some(dst_buf) = compiled_buffer.as_ref()
        {
            for c in &upload.chunks {
                encoder.copy_buffer_to_buffer(&c.buffer, 0, dst_buf, c.dst_offset, c.written);
            }
        }
        let mut direct_pre_chunks = std::mem::take(&mut self.batch.pre_stage_direct_chunks);
        let direct_pre_copies = std::mem::take(&mut self.batch.pre_stage_direct_copies);
        self.batch.pre_stage_direct_targets.clear();
        self.batch.pre_stage_direct_bytes = 0;
        for dc in &direct_pre_chunks {
            dc.chunk.buffer.unmap();
        }
        if !direct_pre_copies.is_empty() {
            for copy in &direct_pre_copies {
                encoder.copy_buffer_to_buffer(
                    &direct_pre_chunks[copy.chunk_idx].chunk.buffer,
                    copy.src_offset,
                    &copy.destination,
                    copy.dst_offset,
                    copy.size,
                );
            }
        }
        let mesh_section_copies = std::mem::take(&mut self.batch.pre_stage_mesh_copies);
        for copy in &mesh_section_copies {
            encoder.copy_buffer_to_buffer(
                &copy.source,
                copy.src_offset,
                &copy.destination,
                copy.dst_offset,
                copy.size,
            );
        }
        if let Some(chunk) = ring_chunk.as_ref() {
            for copy in &self.batch.pre_stage_copies {
                copy.encode(&mut encoder, &chunk.buffer, pre_off);
            }
            if draw_bytes_len > 0 {
                encoder.copy_buffer_to_buffer(
                    &chunk.buffer,
                    draw_off,
                    self.batch.draw_buffer.as_ref().unwrap(),
                    0,
                    draw_aligned as u64,
                );
            }
            if compiled_fallback_len > 0 {
                encoder.copy_buffer_to_buffer(
                    &chunk.buffer,
                    compiled_off,
                    compiled_buffer.as_ref().unwrap(),
                    compiled_fallback_dst,
                    compiled_fallback_aligned as u64,
                );
            }
        } else if let Some(buf) = fallback_pre_buf.as_ref() {
            for copy in &self.batch.pre_stage_copies {
                copy.encode(&mut encoder, buf, 0);
            }
        }
        let mut submitted_readbacks = Vec::new();
        let desaturate_count = passes
            .iter()
            .filter(|op| matches!(op, Op::Desaturate(_)))
            .count() as u32;
        let desaturate_uniform =
            (desaturate_count > 0).then(|| self.ensure_desaturate_uniform(desaturate_count));
        let mut desaturate_slot = 0u32;
        let outline_count = passes
            .iter()
            .filter(|op| matches!(op, Op::SelectionOutline(_)))
            .count() as u32;
        let outline_uniform =
            (outline_count > 0).then(|| self.ensure_selection_outline_uniform(outline_count));
        let mut outline_slot = 0u32;
        let mut op_idx = 0usize;
        while op_idx < passes.len() {
            if matches!(passes[op_idx], Op::Dispatch(_)) {
                let start = op_idx;
                while op_idx < passes.len() && matches!(passes[op_idx], Op::Dispatch(_)) {
                    op_idx += 1;
                }
                let timestamp_writes = self
                    .gpu
                    .vulkan_timing
                    .as_mut()
                    .and_then(|t| t.compute_pass_timestamp_writes());
                compute::encode_batch(
                    &mut encoder,
                    passes[start..op_idx].iter().filter_map(|op| match op {
                        Op::Dispatch(d) => Some(d),
                        _ => None,
                    }),
                    timestamp_writes,
                );
                continue;
            }
            let cur_policy = policies[op_idx];
            let op = &mut passes[op_idx];
            op_idx += 1;
            let pass = match op {
                Op::Pass(pass) => pass,
                Op::StageCopy(copy) => {
                    if let Some(chunk) = ring_chunk.as_ref() {
                        copy.encode(&mut encoder, &chunk.buffer, in_batch_off);
                    } else if let Some(buf) = fallback_in_batch_buf.as_ref() {
                        copy.encode(&mut encoder, buf, 0);
                    }
                    continue;
                }
                Op::Mips(texture, format, packed, layers) => {
                    self.shaders
                        .mipmaps
                        .prepare(&device, texture, *format, *packed);
                    self.shaders.mipmaps.encode(
                        &mut encoder,
                        texture,
                        *format,
                        *packed,
                        0,
                        *layers,
                    );
                    continue;
                }
                Op::AsyncReadback(slot) => {
                    if let Some(req) = slot.take() {
                        req.encode(&mut encoder);
                        submitted_readbacks.push(req);
                    }
                    continue;
                }
                Op::Dispatch(_) => unreachable!(),
                Op::IndirectArgs(copy) => {
                    copy.encode(&mut encoder);
                    continue;
                }
                Op::Window(copy) => {
                    copy.encode(&mut encoder, self.shaders.compiled.uniform_buffer());
                    continue;
                }
                Op::BufferCopy(c) => {
                    compute::encode_copy(&mut encoder, c);
                    continue;
                }
                Op::DepthBlit(b) => {
                    #[cfg(target_os = "linux")]
                    if let Some(native) = &b.native {
                        native.encode(&mut encoder);
                        continue;
                    }
                    let (pipeline, layout) = self.depth_blit_pipeline(
                        b.source_samples > 1,
                        b.samples,
                        b.samples > 1 && b.samples == b.source_samples,
                        b.format,
                        b.resolve_sample,
                        b.flip,
                    );
                    let group = b.group.clone().unwrap_or_else(|| {
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("unbound depth blit"),
                            layout: &layout,
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&b.source),
                            }],
                        })
                    });
                    // Fullscreen `depth_compare: Always` overwrites every depth texel, so
                    // `LoadOp::DontCare` avoids both DRAM depth load and redundant clear; stencil
                    // is untouched (`None` keeps stencil read-only and preserved).
                    let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("unbound depth blit"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &b.destination,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::DontCare(unsafe {
                                    wgpu::LoadOpDontCare::enabled()
                                }),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: self
                            .gpu
                            .vulkan_timing
                            .as_mut()
                            .and_then(|t| t.render_pass_timestamp_writes()),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    rp.set_pipeline(&pipeline);
                    rp.set_bind_group(0, &group, &[]);
                    rp.draw(0..3, 0..1);
                    drop(rp);
                    #[cfg(target_os = "linux")]
                    if let Some(native) = &b.native_after {
                        native.encode(&mut encoder);
                    }
                    continue;
                }
                Op::Desaturate(d) => {
                    let (uniform, stride, cap) = desaturate_uniform.as_ref().unwrap();
                    let offset = desaturate_slot * *stride;
                    desaturate_slot += 1;
                    encoder.copy_texture_to_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &d.src_texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: &d.scratch_texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        d.size,
                    );
                    let (pipeline, layout) = self.desaturate_pipeline(d.format);
                    let mut param_bytes = [0u8; 32];
                    for (i, f) in d.params.iter().enumerate() {
                        param_bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
                    }
                    self.gpu
                        .queue
                        .write_buffer(uniform, u64::from(offset), &param_bytes);
                    let group = self.desaturate_bind_group(
                        d.scratch_id,
                        &d.scratch_view,
                        d.format,
                        &layout,
                        uniform,
                        *cap,
                    );
                    // Fullscreen `blend: None` with `ColorWrites::ALL` overwrites every pixel.
                    let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("unbound desaturate"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &d.dst_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::DontCare(unsafe {
                                    wgpu::LoadOpDontCare::enabled()
                                }),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: self
                            .gpu
                            .vulkan_timing
                            .as_mut()
                            .and_then(|t| t.render_pass_timestamp_writes()),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    rp.set_pipeline(&pipeline);
                    rp.set_bind_group(0, &group, &[offset]);
                    rp.draw(0..3, 0..1);
                    continue;
                }
                Op::SelectionOutline(o) => {
                    let (uniform, stride, cap) = outline_uniform.as_ref().unwrap();
                    let offset = outline_slot * *stride;
                    outline_slot += 1;
                    let (pipeline, layout) = self.selection_outline_pipeline(o.format, o.samples);
                    let mut param_bytes = [0u8; 64];
                    for (i, f) in o.params.iter().enumerate() {
                        param_bytes[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
                    }
                    self.gpu
                        .queue
                        .write_buffer(uniform, u64::from(offset), &param_bytes);
                    let group = self.selection_outline_bind_group(
                        o.mask_handle,
                        o.mask_generation,
                        &o.mask_view,
                        o.format,
                        o.samples,
                        &layout,
                        uniform,
                        *cap,
                    );
                    if let Some(resolve_view) = o.resolve_view.as_ref()
                        && self.targets.discarded_msaa.remove(o.dst_view.texture())
                    {
                        self.encode_msaa_seed_pass(
                            &mut encoder,
                            &o.dst_view,
                            resolve_view,
                            o.format,
                            o.samples,
                        );
                    }
                    let discard_msaa = cur_policy.msaa_discard_mask & 1 != 0;
                    let store_op = if discard_msaa {
                        wgpu::StoreOp::Discard
                    } else {
                        wgpu::StoreOp::Store
                    };
                    #[cfg(test)]
                    if o.resolve_view.is_some() {
                        if discard_msaa {
                            self.gpu.tile_opt_stats.msaa_store_discards += 1;
                        } else {
                            self.gpu.tile_opt_stats.msaa_store_keeps += 1;
                        }
                    }
                    let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("unbound selection outline"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &o.dst_view,
                            depth_slice: None,
                            resolve_target: o.resolve_view.as_ref(),
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: store_op,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: self
                            .gpu
                            .vulkan_timing
                            .as_mut()
                            .and_then(|t| t.render_pass_timestamp_writes()),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    rp.set_pipeline(&pipeline);
                    rp.set_bind_group(0, &group, &[offset]);
                    rp.draw(0..3, 0..1);
                    drop(rp);
                    if cur_policy.msaa_mark_discarded_mask & 1 != 0 {
                        self.targets
                            .discarded_msaa
                            .insert(o.dst_view.texture().clone());
                    }
                    continue;
                }
                Op::DepthCopy(c) => {
                    let filled = resources::filled_depth_copy(c.target.texture().format());
                    let (pipeline, layout) =
                        self.depth_copy_pipeline(c.kind, c.depth.texture().sample_count(), filled);
                    let group = self
                        .shaders
                        .compute_bindings
                        .depth_copy_group(&device, &layout, &c.depth);
                    // Fullscreen `blend: None` with `ColorWrites::ALL` overwrites every texel.
                    let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("unbound depth copy"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &c.target,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::DontCare(unsafe {
                                    wgpu::LoadOpDontCare::enabled()
                                }),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: self
                            .gpu
                            .vulkan_timing
                            .as_mut()
                            .and_then(|t| t.render_pass_timestamp_writes()),
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    rp.set_pipeline(&pipeline);
                    rp.set_bind_group(0, &group, &[]);
                    rp.draw(0..3, 0..1);
                    continue;
                }
                Op::Copy(c) => {
                    // Texels in another storage are drawn into a level of the destination's first.
                    let repacked = c.channels.as_ref().map(|channels| {
                        let (pipeline, group, format, target_packed) = match channels.transfer {
                            ChannelTransfer::Storage(kind) => {
                                let (pipeline, layout) =
                                    self.depth_copy_pipeline(kind, c.source.sample_count(), false);
                                let group =
                                    Self::channel_copy_group(&device, &layout, &channels.source);
                                let target_format = match kind {
                                    CopyKind::Rg8ToRgba8Srgb | CopyKind::SwapRedBlueSrgb => {
                                        wgpu::TextureFormat::Rgba8UnormSrgb
                                    }
                                    CopyKind::Rgba8SrgbToRg8 => wgpu::TextureFormat::Rg8Unorm,
                                    _ => c.destination.format().remove_srgb_suffix(),
                                };
                                (pipeline, group, target_format, kind.native_packed())
                            }
                            ChannelTransfer::PackedBits {
                                source,
                                destination,
                                destination_format,
                                destination_packed,
                            } => {
                                let (pipeline, layout) = self.packed_bits_pipeline(
                                    source,
                                    destination,
                                    destination_format,
                                    destination_packed,
                                );
                                let group =
                                    Self::channel_copy_group(&device, &layout, &channels.source);
                                (pipeline, group, destination_format, destination_packed)
                            }
                            ChannelTransfer::Framebuffer {
                                srgb,
                                display,
                                destination_format,
                                destination_packed,
                            } => {
                                let repack;
                                let (view, software_convert) = if let Some(FramebufferDisplay {
                                    format,
                                    resize_uniform,
                                }) = display
                                {
                                    repack = self.repack_texture(
                                        format,
                                        wgpu::MetalPackedFormat::None,
                                        channels.size,
                                        true,
                                    );
                                    let transfer = if resize_uniform.is_some() {
                                        FramebufferTransfer::ResizeToDisplay
                                    } else {
                                        FramebufferTransfer::LinearToDisplay
                                    };
                                    let (pipeline, group) = self.framebuffer_copy_resources(
                                        &channels.source,
                                        format,
                                        wgpu::MetalPackedFormat::None,
                                        transfer,
                                    );
                                    draw_channel_copy(
                                        &mut encoder,
                                        &repack.target,
                                        &pipeline,
                                        &group,
                                        resize_uniform
                                            .map(|offset| (draw_bg.as_ref().unwrap(), offset)),
                                    );
                                    repack.sample_or_fallback(srgb)
                                } else {
                                    (&channels.source, false)
                                };
                                let transfer = match (srgb, software_convert) {
                                    (true, false) => FramebufferTransfer::SrgbToTexture,
                                    (true, true) => FramebufferTransfer::UnormDisplayToSrgbTexture,
                                    (false, false) => FramebufferTransfer::UnormToTexture,
                                    (false, true) => FramebufferTransfer::SrgbDisplayToUnormTexture,
                                };
                                let (pipeline, group) = self.framebuffer_copy_resources(
                                    view,
                                    destination_format,
                                    destination_packed,
                                    transfer,
                                );
                                (pipeline, group, destination_format, destination_packed)
                            }
                        };
                        let repacked =
                            self.repack_texture(format, target_packed, channels.size, false);
                        draw_channel_copy(&mut encoder, &repacked.target, &pipeline, &group, None);
                        repacked.texture
                    });
                    let (source, source_mip, source_origin) = match &repacked {
                        Some(texture) => (
                            texture,
                            0,
                            wgpu::Origin3d {
                                z: 0,
                                ..c.source_origin
                            },
                        ),
                        None => (&c.source, c.source_mip, c.source_origin),
                    };
                    c.encode_from(&mut encoder, (source, source_mip, source_origin));
                    continue;
                }
            };
            for copy in &pass.args {
                copy.encode(&mut encoder);
            }
            for copy in &pass.windows {
                copy.encode(&mut encoder, self.shaders.compiled.uniform_buffer());
            }
            if let (Some(seed), wgpu::LoadOp::Load) = (&pass.seed, pass.color_load)
                && let Some((texture, ..)) = &pass.target.texture
                && seed.size() == texture.size()
            {
                encoder.copy_texture_to_texture(
                    seed.as_image_copy(),
                    texture.as_image_copy(),
                    texture.size(),
                );
            }
            // Seed any previously discarded persistent MSAA color attachment before a cross-frame
            // `LoadOp::Load` pass, or clear its discarded flag on `LoadOp::Clear`.
            if !self.targets.discarded_msaa.is_empty() {
                if let (Some(msaa_view), Some(resolve_view), Some(format)) = (
                    pass.target.color.as_ref(),
                    pass.target.resolve.as_ref(),
                    pass.target.format,
                ) {
                    let msaa_tex = msaa_view.texture();
                    if matches!(pass.color_load, wgpu::LoadOp::Clear(_)) {
                        self.targets.discarded_msaa.remove(msaa_tex);
                    } else if self.targets.discarded_msaa.remove(msaa_tex) {
                        self.encode_msaa_seed_pass(
                            &mut encoder,
                            msaa_view,
                            resolve_view,
                            format,
                            pass.target.samples,
                        );
                    }
                }
                for (k, e) in pass.target.extra.iter().enumerate() {
                    if let Some(resolve_view) = e.resolve.as_ref() {
                        let op = pass
                            .extra_color_loads
                            .get(k)
                            .copied()
                            .unwrap_or(pass.color_load);
                        let msaa_tex = e.color.texture();
                        if matches!(op, wgpu::LoadOp::Clear(_)) {
                            self.targets.discarded_msaa.remove(msaa_tex);
                        } else if self.targets.discarded_msaa.remove(msaa_tex) {
                            self.encode_msaa_seed_pass(
                                &mut encoder,
                                &e.color,
                                resolve_view,
                                e.format,
                                pass.target.samples,
                            );
                        }
                    }
                }
            }
            // The first color, then the further ones (cleared or loaded alike; integer ones
            // store the clear color's bits or truncate floats as their device does, packed ones
            // round it as their device does).
            let conventions = self.gpu.conventions;
            let load =
                |op: wgpu::LoadOp<wgpu::Color>, format, alpha_one, packed, native_packed, level| {
                    match op {
                        wgpu::LoadOp::Clear(mut c) => {
                            if alpha_one {
                                c.a = 1.0;
                            }
                            let c = if native_packed != wgpu::MetalPackedFormat::None {
                                c
                            } else {
                                let c = resources::unorm8_clear_color(format, c);
                                let [r, g, b, a] = packed_clear(
                                    conventions,
                                    packed,
                                    level,
                                    [c.r as f32, c.g as f32, c.b as f32, c.a as f32],
                                );
                                if packed == 0 {
                                    c
                                } else {
                                    wgpu::Color {
                                        r: r as f64,
                                        g: g as f64,
                                        b: b as f64,
                                        a: a as f64,
                                    }
                                }
                            };
                            wgpu::LoadOp::Clear(resources::integer_clear_with_mode(
                                format,
                                c,
                                conventions.integer_clear_truncates_float,
                            ))
                        }
                        load => load,
                    }
                };
            let mut colors_stack: [Option<wgpu::RenderPassColorAttachment<'_>>; 8] =
                [const { None }; 8];
            let mut colors_len = 0usize;
            let mut colors_overflow: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> = Vec::new();
            let total_colors =
                usize::from(pass.target.color.is_some() && pass.target.format.is_some())
                    + pass.target.extra.len();
            if let Some((view, format)) = pass.target.color.as_ref().zip(pass.target.format) {
                let discard_msaa = cur_policy.msaa_discard_mask & (1u8 << 0) != 0;
                #[cfg(test)]
                if pass.target.resolve.is_some() {
                    if discard_msaa {
                        self.gpu.tile_opt_stats.msaa_store_discards += 1;
                    } else {
                        self.gpu.tile_opt_stats.msaa_store_keeps += 1;
                    }
                }
                let att = Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: pass.target.depth_slice,
                    resolve_target: pass.target.resolve.as_ref(),
                    ops: wgpu::Operations {
                        load: load(
                            pass.color_load,
                            format,
                            pass.target.alpha_one,
                            pass.target.packed,
                            pass.target.native_packed,
                            level_of(&pass.target.texture),
                        ),
                        store: if discard_msaa {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                });
                if total_colors <= colors_stack.len() {
                    colors_stack[colors_len] = att;
                    colors_len += 1;
                } else {
                    colors_overflow.push(att);
                }
            }
            for (idx, e) in pass.target.extra.iter().enumerate() {
                let op = pass
                    .extra_color_loads
                    .get(idx)
                    .copied()
                    .unwrap_or(pass.color_load);
                let discard_msaa =
                    idx + 1 < 8 && (cur_policy.msaa_discard_mask & (1u8 << (idx + 1)) != 0);
                #[cfg(test)]
                if e.resolve.is_some() {
                    if discard_msaa {
                        self.gpu.tile_opt_stats.msaa_store_discards += 1;
                    } else {
                        self.gpu.tile_opt_stats.msaa_store_keeps += 1;
                    }
                }
                let att = Some(wgpu::RenderPassColorAttachment {
                    view: &e.color,
                    depth_slice: e.depth_slice,
                    resolve_target: e.resolve.as_ref(),
                    ops: wgpu::Operations {
                        load: load(
                            op,
                            e.format,
                            e.alpha_one,
                            e.packed,
                            e.native_packed,
                            level_of(&e.texture),
                        ),
                        store: if discard_msaa {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                });
                if total_colors <= colors_stack.len() {
                    colors_stack[colors_len] = att;
                    colors_len += 1;
                } else {
                    colors_overflow.push(att);
                }
            }
            let colors: &[Option<wgpu::RenderPassColorAttachment<'_>>] =
                if total_colors <= colors_stack.len() {
                    &colors_stack[..colors_len]
                } else {
                    &colors_overflow
                };
            let is_shadow_pass = pass.target.format.is_none() && pass.target.depth.is_some();
            self.frame.frame_stats.render_passes =
                self.frame.frame_stats.render_passes.saturating_add(1);
            if is_shadow_pass {
                self.frame.frame_stats.shadow_passes =
                    self.frame.frame_stats.shadow_passes.saturating_add(1);
            }
            let frame_debug_active = self.frame.frame_debug_active;
            let frame_debug_limit = if frame_debug_active {
                crate::frame_debugger::effective_step_limit_for_frame(
                    self.frame.frame_is_scene_view,
                )
            } else {
                0
            };
            let current_debug_pass_idx = if frame_debug_active {
                let idx = self.frame.frame_debug_passes.len() as u32;
                let label = if is_shadow_pass {
                    format!(
                        "Shadows.RenderShadowMap ({}x{})",
                        pass.target.width, pass.target.height
                    )
                } else if pass.target.screen_like {
                    if self.frame.frame_is_scene_view {
                        format!(
                            "Scene Camera ({}x{})",
                            pass.target.width, pass.target.height
                        )
                    } else {
                        format!("Game Camera ({}x{})", pass.target.width, pass.target.height)
                    }
                } else {
                    format!(
                        "RenderTarget Pass ({}x{})",
                        pass.target.width, pass.target.height
                    )
                };
                self.frame
                    .frame_debug_passes
                    .push(crate::frame_debugger::FrameDebugPassInfo {
                        pass_index: idx,
                        label,
                        is_shadow_pass,
                        is_scene_view: self.frame.frame_is_scene_view,
                        width: pass.target.width,
                        height: pass.target.height,
                        samples: pass.target.samples,
                        color_format: pass
                            .target
                            .format
                            .map(|f| format!("{f:?}"))
                            .unwrap_or_else(|| "None".to_string()),
                        depth_format: pass
                            .target
                            .depth_format
                            .map(|f| format!("{f:?}"))
                            .unwrap_or_else(|| "None".to_string()),
                        first_event: self.frame.frame_debug_draw_cursor + 1,
                        draw_count: 0,
                    });
                Some(idx)
            } else {
                None
            };
            let depth_attachment = pass.target.depth.as_ref().map(|depth| {
                let has_stencil = pass
                    .target
                    .depth_format
                    .is_some_and(|f| f.has_stencil_aspect());
                match cur_policy.depth {
                    DepthPolicy::ReadOnly => {
                        #[cfg(test)]
                        {
                            self.gpu.tile_opt_stats.depth_read_only_passes += 1;
                        }
                        wgpu::RenderPassDepthStencilAttachment {
                            view: depth,
                            depth_ops: None,
                            stencil_ops: None,
                        }
                    }
                    DepthPolicy::Discard => {
                        #[cfg(test)]
                        {
                            self.gpu.tile_opt_stats.depth_store_discards += 1;
                        }
                        wgpu::RenderPassDepthStencilAttachment {
                            view: depth,
                            depth_ops: Some(wgpu::Operations {
                                load: match pass.depth_clear {
                                    Some((d, _)) => wgpu::LoadOp::Clear(d),
                                    None => wgpu::LoadOp::Load,
                                },
                                store: wgpu::StoreOp::Discard,
                            }),
                            // Both aspects use `StoreOp::Discard` together so `wgpu-core` never
                            // inserts a diverging-aspect zero-out pass.
                            stencil_ops: has_stencil.then_some(wgpu::Operations {
                                load: match pass.depth_clear {
                                    Some((_, s)) => wgpu::LoadOp::Clear(s),
                                    None => wgpu::LoadOp::Load,
                                },
                                store: wgpu::StoreOp::Discard,
                            }),
                        }
                    }
                    DepthPolicy::Store => {
                        #[cfg(test)]
                        {
                            self.gpu.tile_opt_stats.depth_store_keeps += 1;
                        }
                        wgpu::RenderPassDepthStencilAttachment {
                            view: depth,
                            depth_ops: Some(wgpu::Operations {
                                load: match pass.depth_clear {
                                    Some((d, _)) => wgpu::LoadOp::Clear(d),
                                    None => wgpu::LoadOp::Load,
                                },
                                store: wgpu::StoreOp::Store,
                            }),
                            // A buffer without stencil (16 bits) has no stencil to load or clear.
                            stencil_ops: has_stencil.then_some(wgpu::Operations {
                                load: match pass.depth_clear {
                                    Some((_, s)) => wgpu::LoadOp::Clear(s),
                                    None => wgpu::LoadOp::Load,
                                },
                                store: wgpu::StoreOp::Store,
                            }),
                        }
                    }
                }
            });
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound pass"),
                color_attachments: colors,
                depth_stencil_attachment: depth_attachment,
                timestamp_writes: self
                    .gpu
                    .vulkan_timing
                    .as_mut()
                    .and_then(|t| t.render_pass_timestamp_writes()),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut state_cache = PassStateCache::new(pass.target.width, pass.target.height);
            // Viewports and scissors are bottom-up (Unity's); a target stored top-down counts its
            // rows from the top.
            let target_height = pass.target.height;
            let top_down = self.gpu.conventions.top_down(pass.target.screen_like);
            for item in &pass.items {
                let viewport = match item {
                    PassItem::Clear(_, _, v, _) => {
                        clamp_viewport(*v, pass.target.width, pass.target.height)
                    }
                    PassItem::Draw(d) => d.viewport,
                };
                if viewport[2] <= 0.0 || viewport[3] <= 0.0 {
                    continue;
                }
                state_cache.set_viewport(&mut rp, viewport, target_height, top_down);
                match item {
                    PassItem::Clear(pipeline, offset, _, stencil) => {
                        let raw_s = clamp_rect(viewport, pass.target.width, pass.target.height);
                        state_cache.set_clear_pipeline(&mut rp, pipeline);
                        let mut clear_offsets = [0u32; compiled::MAX_UNIFORM_BINDINGS + 1];
                        clear_offsets[0] = *offset;
                        state_cache.set_group0(
                            &mut rp,
                            draw_bg.as_ref().unwrap(),
                            clear_offsets,
                            1,
                        );
                        state_cache.set_stencil(&mut rp, *stencil);
                        state_cache.set_scissor(&mut rp, raw_s, target_height, top_down);
                        rp.draw(0..3, 0..1);
                    }
                    PassItem::Draw(d) => {
                        let (id, ref program_offsets) = d.program;
                        let Some(uniform_group) = self.shaders.compiled.uniform_group(id) else {
                            continue;
                        };
                        let prev_set_passes = self.frame.frame_stats.set_pass_calls;
                        let mut skip_gpu_draw = false;
                        let debug_event_index = if frame_debug_active {
                            self.frame.frame_debug_draw_cursor =
                                self.frame.frame_debug_draw_cursor.saturating_add(1);
                            let ev = self.frame.frame_debug_draw_cursor;
                            if frame_debug_limit > 0 && ev > frame_debug_limit {
                                skip_gpu_draw = true;
                            }
                            ev
                        } else {
                            0
                        };
                        let (offsets, count) = program_offsets.dynamic_offsets(d.offset);
                        if !skip_gpu_draw {
                            match &d.bindings {
                                DrawBindings::Srp(bundle)
                                    if state_cache.srp_bundle == Some(Arc::as_ptr(bundle)) =>
                                {
                                    #[cfg(test)]
                                    {
                                        state_cache.stats.state_pipeline_skips += 1;
                                        state_cache.stats.state_bg_skips += 1
                                            + u64::from(bundle.texture.is_some())
                                            + u64::from(bundle.buffers.is_some());
                                    }
                                    state_cache.set_group0(&mut rp, uniform_group, offsets, count);
                                }
                                DrawBindings::Srp(bundle) => {
                                    state_cache.set_pipeline(
                                        &mut rp,
                                        &bundle.pipeline,
                                        id,
                                        &mut self.frame.frame_stats.set_pass_calls,
                                    );
                                    state_cache.set_group0(&mut rp, uniform_group, offsets, count);
                                    state_cache.set_group1(&mut rp, &bundle.material);
                                    if let Some(texture) = &bundle.texture {
                                        state_cache.set_group2(&mut rp, texture);
                                    }
                                    if let Some(buffers) = &bundle.buffers {
                                        state_cache.set_group3(&mut rp, buffers);
                                    }
                                    state_cache.srp_bundle = Some(Arc::as_ptr(bundle));
                                }
                                DrawBindings::Owned(owned) => {
                                    let OwnedDrawBindings {
                                        pipeline,
                                        material,
                                        texture,
                                        buffers,
                                    } = owned.as_ref();
                                    state_cache.srp_bundle = None;
                                    state_cache.set_pipeline(
                                        &mut rp,
                                        pipeline,
                                        id,
                                        &mut self.frame.frame_stats.set_pass_calls,
                                    );
                                    state_cache.set_group0(&mut rp, uniform_group, offsets, count);
                                    state_cache.set_group1(&mut rp, material);
                                    if let Some(texture) = texture {
                                        state_cache.set_group2(&mut rp, texture);
                                    }
                                    if let Some(buffers) = buffers {
                                        state_cache.set_group3(&mut rp, buffers);
                                    }
                                }
                            }
                            let mesh_ptr = Arc::as_ptr(&d.mesh);
                            let mesh_key = (mesh_ptr, d.first_bound_vertex);
                            let mask = d.vertex_stream_mask;
                            let override_ib =
                                d.rare.as_deref().and_then(|r| r.override_index.as_ref());
                            let fast_same_mesh = state_cache.mesh == Some(mesh_key)
                                && (mask & !state_cache.mesh_mask) == 0
                                && override_ib.is_none();
                            if fast_same_mesh {
                                #[cfg(test)]
                                {
                                    state_cache.stats.state_vb_skips +=
                                        u64::from(mask.count_ones());
                                    state_cache.stats.state_ib_skips += 1;
                                }
                            } else {
                                let mesh = d.mesh.as_ref();
                                let bind_mask = if state_cache.mesh == Some(mesh_key) {
                                    #[cfg(test)]
                                    {
                                        state_cache.stats.state_vb_skips +=
                                            u64::from((mask & state_cache.mesh_mask).count_ones());
                                    }
                                    mask & !state_cache.mesh_mask
                                } else {
                                    mask
                                };
                                if bind_mask != 0 {
                                    let first = u64::from(d.first_bound_vertex);
                                    let uv_stride = size_of::<resources::Uv0Vertex>() as u64;
                                    if bind_mask & resources::VERTEX_STREAM_POS != 0 {
                                        let off =
                                            first * size_of::<resources::PositionVertex>() as u64;
                                        state_cache.set_vb(&mut rp, 0, &mesh.vertex, off);
                                    }
                                    if bind_mask & resources::VERTEX_STREAM_UV0 != 0 {
                                        let (buf, off) = if mesh.sections.uv0_offset
                                            != resources::SECTION_ABSENT
                                        {
                                            (
                                                &mesh.vertex,
                                                mesh.sections.uv0_offset + first * uv_stride,
                                            )
                                        } else {
                                            (
                                                self.resources
                                                    .zero_uv
                                                    .as_ref()
                                                    .expect("default_uv bound for absent UV0"),
                                                first * uv_stride,
                                            )
                                        };
                                        state_cache.set_vb(&mut rp, 1, buf, off);
                                    }
                                    if bind_mask & resources::VERTEX_STREAM_NT != 0 {
                                        let nt_stride =
                                            size_of::<resources::NormalTangentVertex>() as u64;
                                        let (buf, off) = if mesh.sections.nt_offset
                                            != resources::SECTION_ABSENT
                                        {
                                            (
                                                &mesh.vertex,
                                                mesh.sections.nt_offset + first * nt_stride,
                                            )
                                        } else {
                                            (
                                                self.resources
                                                    .default_nt
                                                    .as_ref()
                                                    .expect("default_nt bound for absent NT"),
                                                first * nt_stride,
                                            )
                                        };
                                        state_cache.set_vb(&mut rp, 2, buf, off);
                                    }
                                    if bind_mask & resources::VERTEX_STREAM_COLOR != 0 {
                                        let (buf, off) = if mesh.sections.color_offset
                                            != resources::SECTION_ABSENT
                                        {
                                            let color_stride = if mesh.sections.color_unorm8 {
                                                4u64
                                            } else {
                                                size_of::<resources::ColorVertex>() as u64
                                            };
                                            (
                                                &mesh.vertex,
                                                mesh.sections.color_offset + first * color_stride,
                                            )
                                        } else {
                                            let color_stride =
                                                size_of::<resources::ColorVertex>() as u64;
                                            (
                                                self.resources
                                                    .white_color
                                                    .as_ref()
                                                    .expect("default_color bound for absent Color"),
                                                first * color_stride,
                                            )
                                        };
                                        state_cache.set_vb(&mut rp, 3, buf, off);
                                    }
                                    if bind_mask & resources::VERTEX_STREAM_UV1 != 0 {
                                        let (buf, off) = if mesh.sections.uv1_offset
                                            != resources::SECTION_ABSENT
                                        {
                                            (
                                                &mesh.vertex,
                                                mesh.sections.uv1_offset + first * uv_stride,
                                            )
                                        } else {
                                            (
                                                self.resources
                                                    .zero_uv
                                                    .as_ref()
                                                    .expect("default_uv bound for absent UV1"),
                                                first * uv_stride,
                                            )
                                        };
                                        state_cache.set_vb(&mut rp, 4, buf, off);
                                    }
                                    if bind_mask & resources::VERTEX_STREAM_UV2 != 0 {
                                        let (buf, off) = if mesh.sections.uv2_offset
                                            != resources::SECTION_ABSENT
                                        {
                                            (
                                                &mesh.vertex,
                                                mesh.sections.uv2_offset + first * uv_stride,
                                            )
                                        } else {
                                            (
                                                self.resources
                                                    .zero_uv
                                                    .as_ref()
                                                    .expect("default_uv bound for absent UV2"),
                                                first * uv_stride,
                                            )
                                        };
                                        state_cache.set_vb(&mut rp, 5, buf, off);
                                    }
                                    if bind_mask & resources::VERTEX_STREAM_UV3 != 0 {
                                        let (buf, off) = if mesh.sections.uv3_offset
                                            != resources::SECTION_ABSENT
                                        {
                                            (
                                                &mesh.vertex,
                                                mesh.sections.uv3_offset + first * uv_stride,
                                            )
                                        } else {
                                            (
                                                self.resources
                                                    .zero_uv
                                                    .as_ref()
                                                    .expect("default_uv bound for absent UV3"),
                                                first * uv_stride,
                                            )
                                        };
                                        state_cache.set_vb(&mut rp, 6, buf, off);
                                    }
                                    if bind_mask & resources::VERTEX_STREAM_EXTRA != 0 {
                                        let extra = mesh.extra.as_ref().unwrap_or_else(|| {
                                            self.resources
                                                .zero_extra
                                                .as_ref()
                                                .expect("zero_extra bound for absent Extra")
                                        });
                                        let off =
                                            first * size_of::<resources::ExtraVertex>() as u64;
                                        state_cache.set_vb(&mut rp, 7, extra, off);
                                    }
                                }
                                let (ib_buf, ib_fmt) = match override_ib {
                                    Some((buf, fmt)) => (buf, *fmt),
                                    None => (&mesh.index, mesh.index_format),
                                };
                                state_cache.set_ib(&mut rp, ib_buf, ib_fmt);
                                if override_ib.is_none() {
                                    if state_cache.mesh == Some(mesh_key) {
                                        state_cache.mesh_mask |= bind_mask;
                                    } else {
                                        state_cache.mesh = Some(mesh_key);
                                        state_cache.mesh_mask = mask;
                                    }
                                } else {
                                    state_cache.mesh = None;
                                    state_cache.mesh_mask = 0;
                                }
                            }
                            state_cache.set_stencil(&mut rp, d.stencil_ref);
                            state_cache.set_scissor(&mut rp, d.scissor, target_height, top_down);
                            let (indirect, multi_draw) = match d.rare.as_deref() {
                                Some(r) => (r.indirect.as_ref(), r.multi_draw),
                                None => (None, None),
                            };
                            match (indirect, multi_draw) {
                                (Some((args, offset, true)), _) => {
                                    rp.draw_indexed_indirect(args, *offset)
                                }
                                (Some((args, offset, false)), _) => rp.draw_indirect(args, *offset),
                                (None, Some(md)) => {
                                    if let Some(mdi_buf) = multi_draw_indirect_buf.as_ref()
                                        && (d.first_instance == 0
                                            || self.gpu.indirect_first_instance)
                                    {
                                        rp.multi_draw_indexed_indirect(
                                            mdi_buf,
                                            md.indirect_byte_offset,
                                            md.range_count,
                                        );
                                    } else {
                                        let inst_range = d.first_instance
                                            ..d.first_instance.saturating_add(d.instances);
                                        let r_start = md.range_start as usize;
                                        let r_end = r_start + md.range_count as usize;
                                        let ranges = &self.batch.multi_draw_ranges[r_start..r_end];
                                        if ranges.len() <= 1 {
                                            for &(first, count) in ranges {
                                                if count > 0 {
                                                    rp.draw_indexed(
                                                        first..first.saturating_add(count),
                                                        0,
                                                        inst_range.clone(),
                                                    );
                                                }
                                            }
                                        } else {
                                            let fbf = self
                                                .shaders
                                                .compiled
                                                .program(d.program.0)
                                                .framebuffer_fetch;
                                            let allow_reorder = multi_draw_allow_reorder(
                                                is_shadow_pass,
                                                d.draw_flags,
                                                fbf,
                                            );
                                            MULTI_DRAW_COALESCE_SCRATCH.with(|cell| {
                                                let mut scratch = cell.borrow_mut();
                                                coalesce_multi_draw_ranges(
                                                    ranges,
                                                    allow_reorder,
                                                    &mut scratch,
                                                );
                                                for &(first, count) in scratch.iter() {
                                                    rp.draw_indexed(
                                                        first..first.saturating_add(count),
                                                        0,
                                                        inst_range.clone(),
                                                    );
                                                }
                                            });
                                        }
                                    }
                                }
                                (None, None) => rp.draw_indexed(
                                    d.range.clone(),
                                    d.base_vertex,
                                    d.first_instance..d.first_instance.saturating_add(d.instances),
                                ),
                            }
                        }
                        let instances = u64::from(d.instances.max(1));
                        let idx_count =
                            if let Some(md) = d.rare.as_deref().and_then(|r| r.multi_draw) {
                                md.total_indices
                            } else {
                                d.range.len() as u64
                            };
                        let tri_count = (idx_count / 3).saturating_mul(instances);
                        let vtx_count = if d.mesh.sections.vertices > 0 {
                            u64::from(d.mesh.sections.vertices)
                        } else {
                            idx_count
                        };
                        if !skip_gpu_draw {
                            self.frame.frame_stats.draw_calls =
                                self.frame.frame_stats.draw_calls.saturating_add(1);
                            self.frame.frame_stats.batches =
                                self.frame.frame_stats.batches.saturating_add(1);
                            self.frame.frame_stats.triangles =
                                self.frame.frame_stats.triangles.saturating_add(tri_count);
                            self.frame.frame_stats.vertices = self
                                .frame
                                .frame_stats
                                .vertices
                                .saturating_add(vtx_count.saturating_mul(instances));
                            if is_shadow_pass {
                                self.frame.frame_stats.shadow_caster_draws =
                                    self.frame.frame_stats.shadow_caster_draws.saturating_add(1);
                            }
                            if frame_debug_active {
                                self.frame.frame_debug_executed_draws =
                                    self.frame.frame_debug_executed_draws.saturating_add(1);
                            }
                        }
                        if frame_debug_active && let Some(pidx) = current_debug_pass_idx {
                            if let Some(pinfo) =
                                self.frame.frame_debug_passes.get_mut(pidx as usize)
                            {
                                pinfo.draw_count = pinfo.draw_count.saturating_add(1);
                            }
                            let set_pass_changed =
                                self.frame.frame_stats.set_pass_calls != prev_set_passes;
                            let (
                                shader_name,
                                pass_name,
                                light_mode,
                                mesh_handle,
                                material_handle,
                                submesh,
                                topology,
                                cull,
                                zwrite,
                                ztest,
                                blend,
                                blend_op,
                                color_mask,
                                stencil_enabled,
                                stencil_ref,
                                wireframe,
                            ) = if let Some(meta) =
                                d.rare.as_deref().and_then(|r| r.debug_meta.as_ref())
                            {
                                (
                                    meta.shader_name.clone(),
                                    meta.pass_name.clone(),
                                    meta.light_mode.clone(),
                                    meta.mesh_handle,
                                    meta.material_handle,
                                    meta.submesh,
                                    meta.topology,
                                    meta.cull,
                                    meta.zwrite,
                                    meta.ztest,
                                    meta.blend,
                                    meta.blend_op,
                                    meta.color_mask,
                                    meta.stencil_enabled,
                                    meta.stencil_ref,
                                    meta.wireframe,
                                )
                            } else {
                                (
                                    "Unknown Shader".to_string(),
                                    "Pass 0".to_string(),
                                    String::new(),
                                    0,
                                    0,
                                    0,
                                    0,
                                    2,
                                    true,
                                    4,
                                    None,
                                    [0, 0],
                                    15,
                                    false,
                                    d.stencil_ref,
                                    false,
                                )
                            };
                            self.frame.frame_debug_events.push(
                                crate::frame_debugger::FrameDebugDrawEvent {
                                    event_index: debug_event_index,
                                    pass_index: pidx,
                                    shader_name,
                                    pass_name,
                                    light_mode,
                                    mesh_handle,
                                    material_handle,
                                    submesh,
                                    vertex_count: vtx_count.min(u64::from(u32::MAX)) as u32,
                                    index_count: idx_count.min(u64::from(u32::MAX)) as u32,
                                    triangle_count: tri_count,
                                    instances: d.instances.max(1),
                                    viewport: d.viewport,
                                    topology,
                                    cull,
                                    zwrite,
                                    ztest,
                                    blend,
                                    blend_op,
                                    color_mask,
                                    stencil_enabled,
                                    stencil_ref,
                                    wireframe,
                                    set_pass_changed,
                                    is_shadow_pass,
                                },
                            );
                        }
                    }
                }
            }
            drop(rp);
            #[cfg(test)]
            {
                let dst = &mut self.gpu.tile_opt_stats;
                let src = &state_cache.stats;
                dst.state_pipeline_sets += src.state_pipeline_sets;
                dst.state_pipeline_skips += src.state_pipeline_skips;
                dst.state_bg_sets += src.state_bg_sets;
                dst.state_bg_skips += src.state_bg_skips;
                dst.state_vb_sets += src.state_vb_sets;
                dst.state_vb_skips += src.state_vb_skips;
                dst.state_ib_sets += src.state_ib_sets;
                dst.state_ib_skips += src.state_ib_skips;
                dst.state_viewport_sets += src.state_viewport_sets;
                dst.state_viewport_skips += src.state_viewport_skips;
                dst.state_scissor_sets += src.state_scissor_sets;
                dst.state_scissor_skips += src.state_scissor_skips;
                dst.state_stencil_sets += src.state_stencil_sets;
                dst.state_stencil_skips += src.state_stencil_skips;
            }
            if cur_policy.msaa_mark_discarded_mask != 0 {
                if cur_policy.msaa_mark_discarded_mask & (1u8 << 0) != 0
                    && let Some(view) = pass.target.color.as_ref()
                {
                    self.targets.discarded_msaa.insert(view.texture().clone());
                }
                for (k, e) in pass.target.extra.iter().enumerate() {
                    if k + 1 < 8 && (cur_policy.msaa_mark_discarded_mask & (1u8 << (k + 1)) != 0) {
                        self.targets
                            .discarded_msaa
                            .insert(e.color.texture().clone());
                    }
                }
            }
            #[cfg(target_os = "linux")]
            if let Some(native) = pass.native_depth.as_ref().and_then(|d| d.native.as_ref()) {
                native.encode(&mut encoder);
            }
            if pass.target.auto_mips {
                if let (Some((texture, layer, _)), Some(format)) =
                    (&pass.target.texture, pass.target.format)
                {
                    self.shaders.mipmaps.prepare(
                        &device,
                        texture,
                        format,
                        pass.target.native_packed,
                    );
                    self.shaders.mipmaps.encode(
                        &mut encoder,
                        texture,
                        format,
                        pass.target.native_packed,
                        *layer,
                        1,
                    );
                }
            }
            for extra in &pass.target.extra {
                if extra.auto_mips {
                    if let Some((texture, layer, _)) = &extra.texture {
                        self.shaders.mipmaps.prepare(
                            &device,
                            texture,
                            extra.format,
                            extra.native_packed,
                        );
                        self.shaders.mipmaps.encode(
                            &mut encoder,
                            texture,
                            extra.format,
                            extra.native_packed,
                            *layer,
                            1,
                        );
                    }
                }
            }
        }
        let closed_vulkan_frame =
            if closing_frame && let Some(timing) = self.gpu.vulkan_timing.as_mut() {
                timing.finish_encoder(&mut encoder);
                true
            } else {
                false
            };
        let cmd_buf = encoder.finish();
        let submission_index = self.submit_timed([cmd_buf]);
        if closed_vulkan_frame && let Some(timing) = self.gpu.vulkan_timing.as_mut() {
            timing.arm_submitted();
        }
        if let Some(chunk) = ring_chunk.take() {
            self.batch.staging_ring.recycle(chunk);
        }
        for dc in direct_pre_chunks.drain(..) {
            self.batch.staging_ring.recycle(dc.chunk);
        }
        if let Some(mut upload) = compiled_upload.take() {
            for c in upload.chunks.drain(..) {
                self.batch
                    .staging_ring
                    .recycle(staging::AcquiredChunk::from_parts(
                        c.buffer,
                        c.size,
                        c.last_used_frame,
                    ));
            }
        }
        if !submitted_readbacks.is_empty() {
            self.resources
                .readback_hub
                .arm_submitted(submitted_readbacks, &submission_index);
        }
        // The next submission's argument copies run after this one's draws.
        self.batch.indirect_args.reset();
        for op in passes.drain(..) {
            if let Op::Pass(mut pass) = op
                && pass.items.capacity() > 0
                && self.batch.pass_item_pool.len() < MAX_POOLED_PASS_ITEMS
            {
                pass.items.clear();
                if pass.items.capacity() > MAX_POOLED_PASS_ITEM_CAP {
                    pass.items.shrink_to(MAX_POOLED_PASS_ITEM_CAP);
                }
                self.batch.pass_item_pool.push_back(pass.items);
            }
        }
        self.recycle_passes_scratch(passes);
        if let Some(t0) = perf_t0 {
            self.frame.perf.encode_us += t0.elapsed().as_micros() as u64;
        }
        closed_vulkan_frame
    }

    pub(crate) fn readback_hub(&self) -> Arc<readback::AsyncReadbackHub> {
        Arc::clone(&self.resources.readback_hub)
    }

    pub(crate) fn vulkan_timing_ring(&self) -> Option<Arc<vulkan_timing::VulkanGpuTimingRing>> {
        self.gpu.vulkan_timing.as_ref().map(|t| t.ring())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn metal_timing_ring(&self) -> Option<Arc<metal_timing::MetalGpuTimingRing>> {
        self.gpu.metal_timing.as_ref().map(|t| t.ring())
    }

    pub(crate) fn graphics_fence_completed_atomic(&self) -> Arc<std::sync::atomic::AtomicU64> {
        Arc::clone(&self.gpu.fence_completed)
    }

    /// Signals a GPU graphics fence sequence after all prior submitted queue work (including
    /// pending `wgpu` staging buffer/texture writes) completes.
    /// On macOS Metal, commits a marker command buffer on the same `MTLCommandQueue` whose
    /// completion handler advances `fence_completed` atomically on Metal's completion thread.
    /// On OpenGL Core and Vulkan, registers a `wgpu::Queue::on_submitted_work_done` callback
    /// polled on `EndFrame` and explicit fence polls.
    pub(super) fn signal_graphics_fence(&mut self, sequence: u64, flush_queue_writes: bool) {
        use std::sync::atomic::Ordering;
        self.gpu.fence_issued = self.gpu.fence_issued.max(sequence);
        if flush_queue_writes {
            // Commit any staged wgpu queue writes (write_buffer / write_texture) to the GPU queue
            // strictly ahead of the fence marker on all backends including Metal.
            self.gpu.queue.submit([]);
        }
        #[cfg(target_os = "macos")]
        if let Some(signaler) = self.gpu.metal_fence_queue.as_ref()
            && signaler.signal(sequence, &self.gpu.fence_completed)
        {
            return;
        }
        let completed = Arc::clone(&self.gpu.fence_completed);
        self.gpu.queue.on_submitted_work_done(move || {
            completed.fetch_max(sequence, Ordering::Release);
        });
    }

    #[cfg(test)]
    pub(crate) fn submit_count(&self) -> u64 {
        self.gpu.submit_count
    }

    /// Submits GPU work to `self.gpu.queue`, bracketing it with hardware Metal GPU timing markers on
    /// macOS when `metal_timing` is active.
    pub(super) fn submit_timed<I>(&mut self, commands: I) -> wgpu::SubmissionIndex
    where
        I: IntoIterator<Item = wgpu::CommandBuffer>,
    {
        self.gpu.submit_count += 1;
        let perf_t0 = if crate::stage_profile::is_enabled() {
            self.frame.perf.flushes += 1;
            Some(Instant::now())
        } else {
            None
        };
        #[cfg(target_os = "macos")]
        if let Some(timing) = self.gpu.metal_timing.as_mut() {
            let idx = timing.submit_timed(&self.gpu.queue, commands);
            if let Some(t0) = perf_t0 {
                self.frame.perf.submit_us += t0.elapsed().as_micros() as u64;
            }
            return idx;
        }
        let idx = self.gpu.queue.submit(commands);
        if let Some(t0) = perf_t0 {
            self.frame.perf.submit_us += t0.elapsed().as_micros() as u64;
        }
        idx
    }

    /// The pixels of a rectangle of a texture (0: this frame's screen) after everything queued:
    /// RGBA rows bottom first, 4 bytes per pixel, or 4 `f32`s when `float`.
    pub fn read_pixels(&mut self, texture: u64, rect: [i32; 4], float: bool) -> Option<Vec<u8>> {
        let options = TextureReadOptions {
            float,
            current_attachment: true,
            ..Default::default()
        };
        self.read_texture(texture, 0, 0, rect, options)
    }

    /// A read of the part of `rect` inside a screen of `size` that no pass has started:
    /// transparent black, four bytes or floats per pixel.
    pub(super) fn unstarted_screen(size: (u32, u32), rect: [i32; 4], float: bool) -> Vec<u8> {
        let (tw, th) = (size.0 as i32, size.1 as i32);
        let w = ((rect[0] + rect[2]).clamp(0, tw) - rect[0].clamp(0, tw)) as usize;
        let h = ((rect[1] + rect[3]).clamp(0, th) - rect[1].clamp(0, th)) as usize;
        vec![0; w * h * if float { 16 } else { 4 }]
    }

    /// Resolves texture readback parameters shared between synchronous and asynchronous reads.
    pub(super) fn resolve_texture_read_plan(
        &mut self,
        texture: u64,
        mip: u32,
        layer: u32,
        rect: [i32; 4],
        options: TextureReadOptions,
    ) -> TextureReadPlan {
        let TextureReadOptions {
            float,
            current_attachment,
            unorm16_reciprocal,
        } = options;
        let (native_packed, alpha_only) = if texture == 0 {
            (wgpu::MetalPackedFormat::None, false)
        } else {
            self.resources
                .textures
                .get(&texture)
                .map_or((wgpu::MetalPackedFormat::None, false), |g| {
                    (g.native_packed, g.alpha_only)
                })
        };
        let source = if texture == 0 {
            self.targets.screen_readback_seen = true;
            if self.targets.last_screen_was_direct_swapchain {
                if !self.targets.direct_swapchain_readback_warned {
                    self.targets.direct_swapchain_readback_warned = true;
                    tracing::warn!(
                        "screen readback requested after a direct-to-swapchain frame; switching subsequent frames to offscreen screen target"
                    );
                }
                return TextureReadPlan::Immediate(None);
            }
            if self.targets.screen_touched {
                let Some(screen) = self.targets.screens[self.targets.screen_slot].as_ref() else {
                    return TextureReadPlan::Immediate(None);
                };
                screen.texture.clone()
            } else {
                // Before this frame's first screen pass the screen still shows the last frame:
                // its own slot holds an older one until that pass carries the screen forward. On
                // the first frame and after a resize it is transparent black, as that pass
                // starts it (tests/projects/screenread).
                match self.previous_screen() {
                    Some(previous) => previous,
                    // Before any frame has begun there is no screen to read.
                    None if self.frame.frame_number == 0 => {
                        return TextureReadPlan::Immediate(None);
                    }
                    None if mip != 0 || layer != 0 => return TextureReadPlan::Immediate(None),
                    None => {
                        return TextureReadPlan::Immediate(Some(Self::unstarted_screen(
                            self.targets.screen_size,
                            rect,
                            float,
                        )));
                    }
                }
            }
        } else {
            let Some(gpu) = self.resources.textures.get(&texture) else {
                return TextureReadPlan::Immediate(None);
            };
            if gpu.depth_only {
                self.warn_once(WarnKey::One(WarnKind::ReadDepthOnly, texture), || {
                    format!("reading the pixels of depth-only render texture {texture}, which has no color image (unmeasured): nothing read")
                });
                return TextureReadPlan::Immediate(None);
            }
            let current = &self.resources.textures.get(&texture).unwrap().texture;
            if !current_attachment {
                self.targets
                    .resolve_history
                    .get(current)
                    .map_or(current, |history| &history.texture)
                    .clone()
            } else {
                current.clone()
            }
        };
        if mip >= source.mip_level_count() {
            return TextureReadPlan::Immediate(None);
        }
        let level = source.size().mip_level_size(mip, source.dimension());
        if layer >= level.depth_or_array_layers {
            return TextureReadPlan::Immediate(None);
        }
        let format = source.format();
        // Integer texels have no colors to read (ReadPixels refuses those targets); blocks are
        // no texels.
        if resources::is_integer(format) || format.is_compressed() {
            return TextureReadPlan::Immediate(None);
        }
        let (tw, th) = (level.width as i32, level.height as i32);
        let x0 = rect[0].clamp(0, tw);
        let y0 = rect[1].clamp(0, th);
        let x1 = (rect[0] + rect[2]).clamp(0, tw);
        let y1 = (rect[1] + rect[3]).clamp(0, th);
        let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
        if w == 0 || h == 0 {
            return TextureReadPlan::Immediate(Some(Vec::new()));
        }
        // A screen stored top-down (or its stand-in) is read from its last rows up, so rows
        // still come bottom first.
        let top_down = self.stored_as_screen(texture) && self.gpu.conventions.top_down(true);
        let y0 = if top_down { th - y1 } else { y0 };
        let Some(texel) = format.block_copy_size(None) else {
            return TextureReadPlan::Immediate(None);
        };
        let row = (w * texel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        TextureReadPlan::Copy {
            source,
            mip,
            layer,
            x0: x0 as u32,
            y0: y0 as u32,
            w,
            h,
            row,
            copy_len: row as u64 * h as u64,
            decode: readback::TextureDecodeParams {
                w,
                h,
                row,
                texel,
                format,
                native_packed,
                alpha_only,
                top_down,
                float,
                unorm16_reciprocal,
            },
        }
    }

    /// As [`Self::read_pixels`], from a mip level of a layer (an array slice, a cube face or a
    /// volume's depth slice at that level); `None` when the texture has no such level or layer.
    pub fn read_texture(
        &mut self,
        texture: u64,
        mip: u32,
        layer: u32,
        rect: [i32; 4],
        options: TextureReadOptions,
    ) -> Option<Vec<u8>> {
        self.flush_deferred();
        match self.resolve_texture_read_plan(texture, mip, layer, rect, options) {
            TextureReadPlan::Immediate(result) => result,
            TextureReadPlan::Copy {
                source,
                mip,
                layer,
                x0,
                y0,
                w,
                h,
                row,
                copy_len,
                decode,
            } => self.read_gpu_data(
                copy_len,
                "unbound read pixels",
                |encoder, staging| {
                    encoder.copy_texture_to_buffer(
                        wgpu::TexelCopyTextureInfo {
                            texture: &source,
                            mip_level: mip,
                            origin: wgpu::Origin3d {
                                x: x0,
                                y: y0,
                                z: layer,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyBufferInfo {
                            buffer: staging,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(row),
                                rows_per_image: Some(h),
                            },
                        },
                        wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                    );
                },
                |data| readback::decode_texture_readback(data, &decode),
            ),
        }
    }

    /// Enqueues an asynchronous GPU texture copy in strict command-stream order without blocking.
    pub(super) fn enqueue_texture_readback(
        &mut self,
        id: u64,
        texture: u64,
        mip: u32,
        layer: u32,
        rect: [i32; 4],
        options: TextureReadOptions,
    ) {
        if !self.batch.deferred_passes.is_empty() {
            let mut passes = std::mem::take(&mut self.batch.deferred_passes);
            self.batch.deferred_open = false;
            self.process_packed(&mut passes);
            self.batch.deferred_passes = passes;
        }
        match self.resolve_texture_read_plan(texture, mip, layer, rect, options) {
            TextureReadPlan::Immediate(result) => {
                self.resources.readback_hub.finish_immediate(id, result);
            }
            TextureReadPlan::Copy {
                source,
                mip,
                layer,
                x0,
                y0,
                w,
                h,
                row,
                copy_len,
                decode,
            } => {
                let Some(staging) = self
                    .resources
                    .readback_hub
                    .acquire_staging(copy_len, self.frame.frame_number)
                else {
                    self.resources.readback_hub.finish_immediate(id, None);
                    return;
                };
                if texture != 0 {
                    self.batch.pending_texture_handles.insert(texture);
                }
                self.batch.pending_texture_storage.insert(source.clone());
                self.batch.deferred_open = false;
                self.batch.deferred_passes.push(Op::AsyncReadback(Some(
                    readback::PendingReadback {
                        id,
                        copy: readback::PendingCopy::Texture {
                            source,
                            mip,
                            layer,
                            x0,
                            y0,
                            w,
                            h,
                            row,
                        },
                        staging,
                        copy_len,
                        decode: readback::ReadbackDecode::Texture(decode),
                    },
                )));
                if self.exceeds_pending_budget(&self.batch.deferred_passes) {
                    self.flush_deferred();
                }
            }
        }
    }
}

#[cfg(test)]
mod multi_draw_coalesce_tests {
    use super::*;

    #[test]
    fn opaque_sorts_and_coalesces_contiguous_ranges_preserving_gaps() {
        // Front-to-back sorted static-batch ranges that are contiguous in the index buffer
        // plus one separated range after a gap.
        let input = [(240, 120), (0, 120), (600, 60), (120, 120), (660, 30)];
        let mut out = Vec::new();
        coalesce_multi_draw_ranges(&input, true, &mut out);
        assert_eq!(out, vec![(0, 360), (600, 90)]);
    }

    #[test]
    fn transparent_coalesces_only_adjacent_ranges_preserving_order() {
        // Back-to-front draw order: (240, 120) must remain before (0, 120); only the
        // already-adjacent contiguous pair (0, 120) + (120, 120) merges.
        let input = [(240, 120), (0, 120), (120, 120), (360, 60)];
        let mut out = Vec::new();
        coalesce_multi_draw_ranges(&input, false, &mut out);
        assert_eq!(out, vec![(240, 120), (0, 240), (360, 60)]);
    }

    #[test]
    fn overlapping_zero_and_overflowing_ranges_are_not_merged() {
        let input = [(0, 10), (0, 0), (5, 10), (u32::MAX - 4, 4), (u32::MAX, 1)];
        let mut out = Vec::new();
        coalesce_multi_draw_ranges(&input, true, &mut out);
        assert_eq!(
            out,
            vec![(0, 10), (5, 10), (u32::MAX - 4, 4), (u32::MAX, 1)]
        );

        coalesce_multi_draw_ranges(&input, false, &mut out);
        assert_eq!(
            out,
            vec![(0, 10), (5, 10), (u32::MAX - 4, 4), (u32::MAX, 1)]
        );
    }

    #[test]
    fn allow_reorder_rejects_blended_ztest_always_stencil_uav_and_fbf_draws() {
        let depth = Some(wgpu::TextureFormat::Depth24PlusStencil8);
        let opaque = crate::materials::RenderState::default();
        let opaque_flags = bindings::render_state_depth_stencil_write_flags(&opaque, depth);
        assert!(multi_draw_allow_reorder(false, opaque_flags, 0));
        assert!(multi_draw_allow_reorder(true, opaque_flags, 0));

        // Framebuffer fetch makes color passes order-sensitive even when opaque + ZWrite On.
        assert!(!multi_draw_allow_reorder(false, opaque_flags, 1));

        // Writable storage buffers make both color and depth-only passes order-sensitive.
        assert!(!multi_draw_allow_reorder(
            false,
            opaque_flags | DRAW_FLAG_WRITES_BUFFERS,
            0
        ));
        assert!(!multi_draw_allow_reorder(
            true,
            opaque_flags | DRAW_FLAG_WRITES_BUFFERS,
            0
        ));

        // Blended + ZWrite On must NOT reorder in color passes, while depth-only shadow passes
        // have no color attachment and ignore blend state.
        let mut blended_zwrite = opaque;
        blended_zwrite.blend = Some([5, 10, 5, 10]);
        let blended_flags =
            bindings::render_state_depth_stencil_write_flags(&blended_zwrite, depth);
        assert!(!multi_draw_allow_reorder(false, blended_flags, 0));
        assert!(multi_draw_allow_reorder(true, blended_flags, 0));

        // Per-MRT blending on a secondary color target must also disable reordering.
        let mut mrt_blended = opaque;
        let mut targets = [crate::materials::TargetState {
            blend: None,
            color_mask: 15,
        }; unbound_shaders::shaderlab::MAX_TARGETS];
        targets[1].blend = Some([5, 10, 5, 10]);
        mrt_blended.targets = Some(targets);
        let mrt_flags = bindings::render_state_depth_stencil_write_flags(&mrt_blended, depth);
        assert!(!multi_draw_allow_reorder(false, mrt_flags, 0));

        // ZTest Always (8) or gui_ztest with ZWrite On is order-sensitive in ALL passes.
        let mut ztest_always = opaque;
        ztest_always.ztest = 8;
        let always_flags = bindings::render_state_depth_stencil_write_flags(&ztest_always, depth);
        assert!(!multi_draw_allow_reorder(false, always_flags, 0));
        assert!(!multi_draw_allow_reorder(true, always_flags, 0));

        let mut gui_ztest = opaque;
        gui_ztest.gui_ztest = true;
        let gui_flags = bindings::render_state_depth_stencil_write_flags(&gui_ztest, depth);
        assert!(!multi_draw_allow_reorder(false, gui_flags, 0));
        assert!(!multi_draw_allow_reorder(true, gui_flags, 0));

        // Stencil-writing depth-only prepass (`is_shadow_pass == true`) must NOT reorder.
        let mut stencil_write = opaque;
        stencil_write.stencil = Some(crate::materials::StencilState {
            comp: 8,
            pass: 2, // Replace
            fail: 0,
            zfail: 0,
            read_mask: 255,
            write_mask: 255,
            back: [8, 0, 0, 0],
        });
        let stencil_flags = bindings::render_state_depth_stencil_write_flags(&stencil_write, depth);
        assert!(!multi_draw_allow_reorder(false, stencil_flags, 0));
        assert!(!multi_draw_allow_reorder(true, stencil_flags, 0));

        // ZWrite Off (typical transparent draw) must NOT reorder.
        let mut zwrite_off = opaque;
        zwrite_off.zwrite = false;
        let zoff_flags = bindings::render_state_depth_stencil_write_flags(&zwrite_off, depth);
        assert!(!multi_draw_allow_reorder(false, zoff_flags, 0));
        assert!(!multi_draw_allow_reorder(true, zoff_flags, 0));
    }

    #[test]
    fn scratch_buffer_reuses_capacity_without_reallocating() {
        let input = [(200, 50), (0, 100), (100, 100)];
        let mut scratch = Vec::with_capacity(16);
        let initial_ptr = scratch.as_ptr();
        let initial_cap = scratch.capacity();
        for _ in 0..8 {
            coalesce_multi_draw_ranges(&input, true, &mut scratch);
            assert_eq!(scratch, vec![(0, 250)]);
            assert_eq!(scratch.as_ptr(), initial_ptr);
            assert_eq!(scratch.capacity(), initial_cap);
        }
    }
}
