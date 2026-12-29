//! The job workers: a condvar-parked thread pool of `JobsUtility.JobWorkerCount` threads named
//! `Job.Worker N`. Idle workers park immediately in the OS scheduler with zero busy-spinning, and
//! each spawned task wakes only the exact number of workers needed.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

pub(crate) type Task = Box<dyn FnOnce() + Send + 'static>;

enum PoolItem {
    Boxed(Task),
    Parallel {
        func: fn(usize),
        data: usize,
        remaining: usize,
    },
    JobRun {
        run: Arc<crate::Run>,
        remaining: usize,
    },
}

enum ClaimedWork {
    Boxed(Task),
    Parallel(fn(usize), usize),
    JobRun(Arc<crate::Run>),
}

thread_local! {
    /// `JobsUtility.ThreadIndex` of a worker thread: its index in its pool plus one (the main
    /// thread, and every thread that is not a worker, is 0).
    static WORKER_INDEX: Cell<i32> = const { Cell::new(0) };
    /// The generation of the pool a worker thread belongs to (0 on other threads).
    static WORKER_GENERATION: Cell<u64> = const { Cell::new(0) };
    /// Shared queue of the pool this worker thread belongs to (`None` on non-workers).
    static CURRENT_POOL: RefCell<Option<Arc<PoolShared>>> = const { RefCell::new(None) };
}

/// The generation of the current pool: it changes with the worker count (generations start at 1).
static GENERATION: AtomicU64 = AtomicU64::new(1);

struct PoolState {
    queue: VecDeque<PoolItem>,
    shutting_down: bool,
}

pub(crate) struct PoolShared {
    num_threads: usize,
    state: Mutex<PoolState>,
    condvar: Condvar,
}

impl PoolShared {
    pub(crate) fn num_threads(&self) -> usize {
        self.num_threads
    }

    pub(crate) fn spawn(&self, task: impl FnOnce() + Send + 'static) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.queue.push_back(PoolItem::Boxed(Box::new(task)));
        }
        self.condvar.notify_one();
    }

    pub(crate) fn spawn_run(&self, count: usize, run: Arc<crate::Run>) {
        let count = count.min(self.num_threads);
        if count == 0 {
            return;
        }
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.queue.push_back(PoolItem::JobRun {
                run,
                remaining: count,
            });
        }
        if count >= self.num_threads {
            self.condvar.notify_all();
        } else {
            for _ in 0..count {
                self.condvar.notify_one();
            }
        }
    }

    pub(crate) fn spawn_parallel(&self, count: usize, func: fn(usize), data: usize) -> usize {
        let count = count.min(self.num_threads);
        if count == 0 {
            return 0;
        }
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.queue.push_back(PoolItem::Parallel {
                func,
                data,
                remaining: count,
            });
        }
        if count >= self.num_threads {
            self.condvar.notify_all();
        } else {
            for _ in 0..count {
                self.condvar.notify_one();
            }
        }
        count
    }

    pub(crate) fn cancel_parallel(&self, data: usize) -> usize {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for idx in 0..state.queue.len() {
            if let PoolItem::Parallel {
                data: d, remaining, ..
            } = state.queue[idx]
                && d == data
            {
                state.queue.remove(idx);
                return remaining;
            }
        }
        0
    }
}

/// Handle owning a generation of worker threads. Dropping the last `Arc<JobPool>` marks the pool
/// as shutting down so its workers drain any queued tasks and exit cleanly.
pub(crate) struct JobPool {
    shared: Arc<PoolShared>,
}

impl JobPool {
    fn new(count: usize, generation: u64) -> Self {
        let shared = Arc::new(PoolShared {
            num_threads: count,
            state: Mutex::new(PoolState {
                queue: VecDeque::with_capacity(count * 4),
                shutting_down: false,
            }),
            condvar: Condvar::new(),
        });
        for i in 0..count {
            let worker_shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name(format!("Job.Worker {i}"))
                .spawn(move || {
                    WORKER_INDEX.set(i as i32 + 1);
                    WORKER_GENERATION.set(generation);
                    CURRENT_POOL.with(|cell| *cell.borrow_mut() = Some(Arc::clone(&worker_shared)));
                    worker_loop(&worker_shared);
                    CURRENT_POOL.with(|cell| *cell.borrow_mut() = None);
                    WORKER_INDEX.set(0);
                    WORKER_GENERATION.set(0);
                })
                .unwrap_or_else(|e| panic!("Unbound: cannot start the job worker threads: {e}"));
        }
        Self { shared }
    }

    pub(crate) fn num_threads(&self) -> usize {
        self.shared.num_threads()
    }

    pub(crate) fn spawn(&self, task: impl FnOnce() + Send + 'static) {
        self.shared.spawn(task);
    }

    pub(crate) fn spawn_run(&self, count: usize, run: Arc<crate::Run>) {
        self.shared.spawn_run(count, run);
    }

    pub(crate) fn spawn_parallel(&self, count: usize, func: fn(usize), data: usize) -> usize {
        self.shared.spawn_parallel(count, func, data)
    }

    pub(crate) fn cancel_parallel(&self, data: usize) -> usize {
        self.shared.cancel_parallel(data)
    }
}

impl Drop for JobPool {
    fn drop(&mut self) {
        {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.shutting_down = true;
        }
        self.shared.condvar.notify_all();
    }
}

fn worker_loop(shared: &PoolShared) {
    loop {
        let work = {
            let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                match state.queue.front_mut() {
                    Some(PoolItem::Boxed(_)) => {
                        let Some(PoolItem::Boxed(task)) = state.queue.pop_front() else {
                            unreachable!();
                        };
                        break Some(ClaimedWork::Boxed(task));
                    }
                    Some(PoolItem::Parallel {
                        func,
                        data,
                        remaining,
                    }) => {
                        let f = *func;
                        let d = *data;
                        *remaining -= 1;
                        if *remaining == 0 {
                            state.queue.pop_front();
                        }
                        break Some(ClaimedWork::Parallel(f, d));
                    }
                    Some(PoolItem::JobRun { run, remaining }) => {
                        *remaining -= 1;
                        let run = if *remaining == 0 {
                            let Some(PoolItem::JobRun { run, .. }) = state.queue.pop_front() else {
                                unreachable!();
                            };
                            run
                        } else {
                            Arc::clone(run)
                        };
                        break Some(ClaimedWork::JobRun(run));
                    }
                    None => {}
                }
                if state.shutting_down {
                    break None;
                }
                state = shared
                    .condvar
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let Some(work) = work else {
            return;
        };
        let res = match work {
            ClaimedWork::Boxed(task) => catch_unwind(AssertUnwindSafe(task)),
            ClaimedWork::Parallel(func, data) => catch_unwind(AssertUnwindSafe(|| func(data))),
            ClaimedWork::JobRun(run) => {
                catch_unwind(AssertUnwindSafe(|| crate::run_participants(&run)))
            }
        };
        if let Err(panic) = res {
            tracing::error!(
                "Unbound: a job worker task panicked: {}",
                crate::panic_message(&panic)
            );
        }
    }
}

/// The logical processors the process may run on (`SystemInfo.processorCount`): the affinity mask
/// and the cgroup CPU quota included (a fractional quota rounds down, at least 1).
pub fn processor_count() -> usize {
    static COUNT: OnceLock<usize> = OnceLock::new();
    *COUNT.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

/// `JobsUtility.JobWorkerMaximumCount`: a worker per processor but the main thread's, at least one.
pub fn max_workers() -> usize {
    processor_count().saturating_sub(1).max(1)
}

struct Workers {
    count: usize,
    /// Built on first use, dropped when the count changes.
    pool: Option<Arc<JobPool>>,
}

fn workers() -> MutexGuard<'static, Workers> {
    static WORKERS: OnceLock<Mutex<Workers>> = OnceLock::new();
    WORKERS
        .get_or_init(|| {
            Mutex::new(Workers {
                count: max_workers(),
                pool: None,
            })
        })
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// `JobsUtility.JobWorkerCount`.
pub fn worker_count() -> usize {
    workers().count
}

/// Sets `JobsUtility.JobWorkerCount` (at most [`max_workers`]; the managed side checks the range).
/// A new count gets a new pool, so that the workers' thread indices stay below it; the previous
/// pool's threads finish the work already handed to them, then exit, and hand the jobs that work
/// makes ready to the new pool.
pub fn set_worker_count(count: usize) {
    let count = count.min(max_workers());
    let mut workers = workers();
    if workers.count != count {
        workers.count = count;
        GENERATION.fetch_add(1, Ordering::AcqRel);
        workers.pool = None;
    }
}

/// `JobsUtility.ThreadIndex` of the calling thread.
pub fn thread_index() -> i32 {
    WORKER_INDEX.get()
}

/// Whether the calling thread is a worker of the current pool, which may queue work on its own
/// pool without the workers' lock.
pub(crate) fn on_current_worker() -> bool {
    WORKER_GENERATION.get() == GENERATION.load(Ordering::Acquire)
}

/// Shared queue of the calling thread's pool when it is a worker of the current generation.
pub(crate) fn current_worker_pool() -> Option<Arc<PoolShared>> {
    if !on_current_worker() {
        return None;
    }
    CURRENT_POOL.with(|cell| cell.borrow().clone())
}

/// The pool of the current worker count, none while it is 0.
pub(crate) fn pool() -> Option<Arc<JobPool>> {
    let mut workers = workers();
    if workers.count == 0 {
        return None;
    }
    if workers.pool.is_none() {
        let generation = GENERATION.load(Ordering::Acquire);
        workers.pool = Some(Arc::new(JobPool::new(workers.count, generation)));
    }
    workers.pool.clone()
}
