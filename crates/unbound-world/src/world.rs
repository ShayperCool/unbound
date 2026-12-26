//! Global `TransformWorld` registry owning all live native `TransformHierarchyHeader` slabs
//! and orchestrating parallel dirty-root propagation on `unbound-jobs`.

use crate::hierarchy::{
    self, HIERARCHY_FLAG_DIRTY, HIERARCHY_FLAG_HAS_RECT, HIERARCHY_FLAG_HAS_RENDER_LINK,
    TransformHierarchyHeader,
};
use crate::render_world;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Wrapper allowing raw header pointers to be stored in `TransformWorld` and propagated in
/// parallel across disjoint hierarchies.
#[derive(Clone, Copy)]
struct HeaderPtr(*mut TransformHierarchyHeader);

// SAFETY: Structural mutations hold the `WORLD` mutex on the main thread; parallel propagation
// only visits distinct headers concurrently.
unsafe impl Send for HeaderPtr {}
unsafe impl Sync for HeaderPtr {}

struct TransformWorld {
    headers: Vec<HeaderPtr>,
    /// Reusable scratch buffer of dirty hierarchy pointers for `propagate_all`.
    dirty_scratch: Vec<HeaderPtr>,
}

static WORLD: Mutex<TransformWorld> = Mutex::new(TransformWorld {
    headers: Vec::new(),
    dirty_scratch: Vec::new(),
});

fn world() -> MutexGuard<'static, TransformWorld> {
    WORLD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Allocates and registers a new pinned root `TransformHierarchyHeader`.
pub fn create_root(
    is_rect: bool,
    instance_id: i32,
    capacity: u32,
) -> *mut TransformHierarchyHeader {
    let ptr = hierarchy::create_root(is_rect, instance_id, capacity);
    let mut w = world();
    let idx = w.headers.len() as u32;
    // SAFETY: `ptr` was just allocated exclusively here.
    unsafe { (*ptr).world_index = idx };
    w.headers.push(HeaderPtr(ptr));
    ptr
}

/// Unregisters and frees a `TransformHierarchyHeader` created by [`create_root`].
///
/// # Safety
/// `header` must be a live pointer returned by [`create_root`] and no longer referenced elsewhere.
pub unsafe fn destroy_hierarchy(header: *mut TransformHierarchyHeader) {
    if header.is_null() {
        return;
    }
    {
        let mut w = world();
        let idx = unsafe { (*header).world_index } as usize;
        if idx < w.headers.len() && w.headers[idx].0 == header {
            let last_idx = w.headers.len() - 1;
            w.headers.swap_remove(idx);
            if idx < last_idx {
                let moved = w.headers[idx].0;
                unsafe { (*moved).world_index = idx as u32 };
            }
        }
    }
    if (unsafe { (*header).flags } & HIERARCHY_FLAG_HAS_RENDER_LINK) != 0 {
        render_world::scrub_transform_header(header);
    }
    unsafe { hierarchy::destroy_header(header) };
}

/// Frees every registered hierarchy in the world (for clean shutdown or isolated test reset).
///
/// # Safety
/// No managed `Transform` or active job may dereference previously created headers afterward.
pub unsafe fn reset_all() {
    let headers = {
        let mut w = world();
        w.dirty_scratch.clear();
        w.dirty_scratch.shrink_to_fit();
        std::mem::take(&mut w.headers)
    };
    render_world::scrub_all_transform_headers();
    for HeaderPtr(ptr) in headers {
        unsafe { hierarchy::destroy_header(ptr) };
    }
    hierarchy::shrink_thread_scratch();
}

/// Number of live root hierarchies registered in `TransformWorld`.
pub fn hierarchy_count() -> usize {
    world().headers.len()
}

/// Propagates all dirty non-rect hierarchies registered in `TransformWorld`.
///
/// When multiple dirty hierarchies are present (at least 4 dirty hierarchies and 64 total dirty
/// nodes), propagates them in parallel on the `unbound-jobs` worker pool.
pub fn propagate_all(measured: bool, include_rect: bool) -> u32 {
    let mut w = world();
    let TransformWorld {
        headers,
        dirty_scratch,
    } = &mut *w;
    dirty_scratch.clear();
    let mut total_nodes = 0u64;
    let mut any_render_link = false;
    for &HeaderPtr(ptr) in headers.iter() {
        // SAFETY: all pointers in `headers` are live while `w` is held.
        let h = unsafe { &*ptr };
        if (h.flags & HIERARCHY_FLAG_DIRTY) == 0 {
            continue;
        }
        if !include_rect && (h.flags & HIERARCHY_FLAG_HAS_RECT) != 0 {
            continue;
        }
        total_nodes += u64::from(h.live_count);
        if (h.flags & HIERARCHY_FLAG_HAS_RENDER_LINK) != 0 {
            any_render_link = true;
        }
        dirty_scratch.push(HeaderPtr(ptr));
    }

    let count = dirty_scratch.len();
    if count == 0 {
        return 0;
    }

    if count >= 4 && total_nodes >= 64 {
        let slice = dirty_scratch.as_slice();
        unbound_jobs::parallel_for(slice.len(), |i| {
            let HeaderPtr(ptr) = slice[i];
            // SAFETY: every pointer in `dirty_scratch` is distinct and live while `w` is locked.
            unsafe { hierarchy::propagate_hierarchy(&mut *ptr, measured) };
        });
    } else {
        for &HeaderPtr(ptr) in dirty_scratch.iter() {
            // SAFETY: exclusive access while `w` is held.
            unsafe { hierarchy::propagate_hierarchy(&mut *ptr, measured) };
        }
    }

    if any_render_link {
        render_world::bump_transform_epoch();
    }
    count as u32
}
