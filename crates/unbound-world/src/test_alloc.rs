//! Test-only global counting allocator for verifying zero steady-state heap allocations
//! and measuring per-frame heap churn in Release microbenchmarks.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

pub struct CountingAllocator;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocStats {
    pub allocs: usize,
    pub bytes: usize,
}

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static ALLOC_BYTES: Cell<usize> = const { Cell::new(0) };
}

#[inline]
fn record_alloc(size: usize) {
    let _ = TRACKING.try_with(|active| {
        if active.get() {
            let _ = ALLOC_COUNT.try_with(|c| c.set(c.get().saturating_add(1)));
            let _ = ALLOC_BYTES.try_with(|b| b.set(b.get().saturating_add(size)));
        }
    });
}

unsafe impl GlobalAlloc for CountingAllocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_alloc(layout.size());
        unsafe { System.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record_alloc(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record_alloc(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// Runs `f` while counting every heap allocation (`alloc`, `alloc_zeroed`, `realloc`) performed
/// on the current thread.
pub fn measure<R>(f: impl FnOnce() -> R) -> (R, AllocStats) {
    let prev = TRACKING.with(|t| t.replace(true));
    let prev_count = ALLOC_COUNT.with(|c| c.replace(0));
    let prev_bytes = ALLOC_BYTES.with(|b| b.replace(0));

    struct ResetGuard {
        prev: bool,
        prev_count: usize,
        prev_bytes: usize,
        committed: bool,
    }
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            if !self.committed {
                TRACKING.with(|t| t.set(self.prev));
                ALLOC_COUNT.with(|c| c.set(self.prev_count));
                ALLOC_BYTES.with(|b| b.set(self.prev_bytes));
            }
        }
    }

    let mut guard = ResetGuard {
        prev,
        prev_count,
        prev_bytes,
        committed: false,
    };

    let result = f();
    let stats = AllocStats {
        allocs: ALLOC_COUNT.with(|c| c.get()),
        bytes: ALLOC_BYTES.with(|b| b.get()),
    };
    guard.committed = true;
    TRACKING.with(|t| t.set(prev));
    ALLOC_COUNT.with(|c| c.set(prev_count.saturating_add(stats.allocs)));
    ALLOC_BYTES.with(|b| b.set(prev_bytes.saturating_add(stats.bytes)));
    (result, stats)
}
