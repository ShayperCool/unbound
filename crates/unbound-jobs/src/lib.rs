//! Unbound's job system: Unity's job semantics on the condvar-parked job worker pool ([`workers`]).
//!
//! A scheduled job waits in the batch until it is flushed (`JobHandle.ScheduleBatchedJobs`,
//! `IsCompleted`, `Complete`) and its dependencies are done; then its participants (one, or a
//! parallel-for's job indices, which take and steal batches of its range on the managed side) run
//! on the workers. [`wait`] (`Complete`) runs on the calling thread what is not started yet, the
//! job and its dependencies, as Unity's `JobHandle.Complete` "attempts to execute the job on the
//! thread which calls the Complete method", helps with the participants left, and otherwise blocks
//! until the job is done. A combination (`CombineDependencies`) is done when its dependencies are.
//!
//! The jobs are the managed engine's: each carries a `user` value its callbacks get back
//! (`managed/UnityEngine/Jobs/JobSystem.cs`, through [`ffi`]).

pub mod ffi;
mod workers;

#[cfg(test)]
mod tests;

pub use workers::{max_workers, processor_count, thread_index, worker_count};

/// Runs `f(i)` for every `i` in `0..len` across the calling thread and at most
/// `min(len - 1, worker_count)` job workers, waking only the needed idle workers with zero
/// heap allocations and cancelling unclaimed helpers once the range is drained. Runs inline when
/// `len <= 1`, when no workers are active, or when already on a job worker thread.
pub fn parallel_for<F: Fn(usize) + Sync>(len: usize, f: F) {
    parallel_for_with_max_helpers(len, usize::MAX, f);
}

/// Like [`parallel_for`], additionally capping the number of worker threads woken to at most
/// `max_helpers` so small-to-medium batches avoid waking idle OS threads for trivial work.
pub fn parallel_for_with_max_helpers<F: Fn(usize) + Sync>(len: usize, max_helpers: usize, f: F) {
    if len == 0 {
        return;
    }
    if len == 1 || max_helpers == 0 || workers::on_current_worker() {
        for i in 0..len {
            f(i);
        }
        return;
    }
    let Some(pool) = workers::pool() else {
        for i in 0..len {
            f(i);
        }
        return;
    };
    let helpers = (len - 1).min(max_helpers).min(pool.num_threads());
    if helpers == 0 {
        for i in 0..len {
            f(i);
        }
        return;
    }

    // High bit of `Barrier::remaining` signals that the caller entered the slow path while holding
    // `wait_lock` and will not destroy `Shared` until the last helper sets `*wait_lock = true` and
    // notifies `done`. While the bit is clear, helpers never touch `wait_lock` or `done`, making
    // the spin fast path free of stack use-after-free.
    const WAITING_BIT: usize = 1 << (usize::BITS - 1);

    struct Barrier {
        remaining: AtomicUsize,
        wait_lock: Mutex<bool>,
        done: Condvar,
    }

    struct JoinGuard<'a> {
        pool: &'a workers::JobPool,
        barrier: &'a Barrier,
        shared_ptr: usize,
    }
    impl Drop for JoinGuard<'_> {
        fn drop(&mut self) {
            let cancelled = self.pool.cancel_parallel(self.shared_ptr);
            if cancelled > 0 {
                self.barrier
                    .remaining
                    .fetch_sub(cancelled, Ordering::AcqRel);
            }
            for _ in 0..64 {
                if self.barrier.remaining.load(Ordering::Acquire) == 0 {
                    return;
                }
                std::hint::spin_loop();
            }
            let mut notified = self
                .barrier
                .wait_lock
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if self
                .barrier
                .remaining
                .fetch_or(WAITING_BIT, Ordering::AcqRel)
                == 0
            {
                // Every active helper already observed `WAITING_BIT == 0` on its final `fetch_sub`,
                // so no helper will touch `wait_lock` or `done`.
                return;
            }
            while !*notified {
                notified = self
                    .barrier
                    .done
                    .wait(notified)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    struct Shared<'a, F> {
        len: usize,
        next: AtomicUsize,
        f: &'a F,
        panic: Mutex<Option<Box<dyn std::any::Any + Send>>>,
        barrier: Barrier,
    }

    fn helper_entry<F: Fn(usize) + Sync>(shared_ptr: usize) {
        // SAFETY: `JoinGuard` on the caller's stack cancels unclaimed entries and blocks until
        // every claimed helper has finished touching `shared` (either via `fetch_sub(1)` observing
        // `WAITING_BIT == 0`, or via releasing `wait_lock` after setting `*notified = true` and
        // signalling `done`), guaranteeing `shared` outlives every helper even on unwind.
        let s = unsafe { &*(shared_ptr as *const Shared<'_, F>) };
        let res = catch_unwind(AssertUnwindSafe(|| {
            loop {
                let i = s.next.fetch_add(1, Ordering::Relaxed);
                if i >= s.len {
                    break;
                }
                (s.f)(i);
            }
        }));
        if let Err(payload) = res {
            let mut slot = s.panic.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.is_none() {
                *slot = Some(payload);
            }
        }
        if s.barrier.remaining.fetch_sub(1, Ordering::AcqRel) == (WAITING_BIT | 1) {
            let mut notified = s
                .barrier
                .wait_lock
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *notified = true;
            s.barrier.done.notify_one();
        }
    }

    let shared = Shared {
        len,
        next: AtomicUsize::new(0),
        f: &f,
        panic: Mutex::new(None),
        barrier: Barrier {
            remaining: AtomicUsize::new(helpers),
            wait_lock: Mutex::new(false),
            done: Condvar::new(),
        },
    };
    let shared_ptr = (&raw const shared) as usize;
    let spawned = pool.spawn_parallel(helpers, helper_entry::<F>, shared_ptr);
    if spawned < helpers {
        shared
            .barrier
            .remaining
            .fetch_sub(helpers - spawned, Ordering::AcqRel);
    }
    let guard = JoinGuard {
        pool: &pool,
        barrier: &shared.barrier,
        shared_ptr,
    };

    loop {
        let i = shared.next.fetch_add(1, Ordering::Relaxed);
        if i >= len {
            break;
        }
        f(i);
    }

    drop(guard);
    if let Some(payload) = shared
        .panic
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        std::panic::resume_unwind(payload);
    }
}

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// The functions a job's `user` value is passed to. They may unwind (Rust callers' panics are
/// caught and reported: the job still completes); the managed ones catch their exceptions.
#[derive(Clone, Copy)]
pub struct Callbacks {
    /// Called once, right before the first participant runs (the dependencies are done): returns
    /// the job's participant count.
    pub prepare: extern "C-unwind" fn(usize) -> u32,
    /// Runs participant (job index) `.1` on the thread of `JobsUtility.ThreadIndex` `.2`.
    pub execute: extern "C-unwind" fn(usize, i32, i32),
    /// Called once after the last participant, before the job counts as done.
    pub finish: extern "C-unwind" fn(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// Registered for dependencies, but even an explicit wait must not run it yet.
    Reserved,
    /// Scheduled, waiting for a flush.
    Batched,
    /// Flushed, waiting for its dependencies.
    Waiting,
    /// Handed to the workers or to a waiting thread: preparing or running.
    Launched,
    Done,
}

/// A slot and its generation: a handle (`JobHandle.jobGroup`) is `generation << 32 | slot + 1`, so
/// 0 is no job and the handle of a released job never names the slot's next job.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Key {
    slot: u32,
    generation: u32,
}

impl Key {
    fn handle(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.slot + 1)
    }

    fn of(handle: u64) -> Option<Key> {
        let low = handle as u32;
        (low != 0).then(|| Key {
            slot: low - 1,
            generation: (handle >> 32) as u32,
        })
    }
}

/// What the threads running a job's participants share.
pub(crate) struct Run {
    key: Key,
    user: usize,
    callbacks: Callbacks,
    /// Set by the thread that prepares the job.
    preparing: AtomicBool,
    /// Preparing it panicked: its participants do not run its body.
    prepare_failed: AtomicBool,
    /// 0 until the job is prepared.
    participants: AtomicU32,
    /// The next participant to claim.
    next: AtomicU32,
    /// Participants not finished.
    remaining: AtomicU32,
}

/// Stores up to one [`Arc<Run>`] inline without heap allocation, spilling to a [`Vec`] only when
/// more than one dependent becomes ready at once.
#[derive(Default)]
struct SmallRuns {
    first: Option<Arc<Run>>,
    rest: Vec<Arc<Run>>,
}

impl SmallRuns {
    #[inline]
    fn push(&mut self, run: Arc<Run>) {
        if self.first.is_none() {
            self.first = Some(run);
        } else {
            self.rest.push(run);
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.first.is_none()
    }

    #[inline]
    fn has_multiple(&self) -> bool {
        !self.rest.is_empty()
    }

    #[inline]
    fn take_first(&mut self) -> Option<Arc<Run>> {
        let first = self.first.take()?;
        if !self.rest.is_empty() {
            self.first = self.rest.pop();
        }
        Some(first)
    }

    #[inline]
    fn into_iter(self) -> impl Iterator<Item = Arc<Run>> {
        self.first.into_iter().chain(self.rest)
    }
}

/// Stores up to one [`Key`] inline without heap allocation, spilling to a [`Vec`] only when a job
/// has multiple dependencies or dependents (e.g. `CombineDependencies` or fan-out).
#[derive(Default)]
struct SmallKeys {
    first: Option<Key>,
    rest: Vec<Key>,
}

impl SmallKeys {
    #[inline]
    fn push(&mut self, key: Key) {
        if self.first.is_none() {
            self.first = Some(key);
        } else {
            self.rest.push(key);
        }
    }

    #[inline]
    fn iter(&self) -> impl Iterator<Item = Key> + '_ {
        self.first.into_iter().chain(self.rest.iter().copied())
    }

    #[inline]
    fn take(&mut self) -> (Option<Key>, Vec<Key>) {
        (self.first.take(), std::mem::take(&mut self.rest))
    }
}

struct Node {
    run: Arc<Run>,
    combination: bool,
    state: State,
    /// Kept in the batch by a flush (jobs with main-thread work due before launch).
    held: bool,
    /// Dependencies not done.
    pending: u32,
    /// The dependencies that were not done when it was scheduled.
    dependencies: SmallKeys,
    dependents: SmallKeys,
    /// Threads blocked in [`wait`] on it.
    waiters: u32,
}

#[derive(Default)]
struct Slot {
    generation: u32,
    /// Per-call deduplication stamp used by [`Graph::insert`] so `CombineDependencies` is O(N).
    dep_stamp: u32,
    node: Option<Node>,
}

struct Graph {
    slots: Vec<Slot>,
    free: Vec<u32>,
    /// The scheduled jobs a flush hands out; jobs started otherwise meanwhile are skipped.
    batch: Vec<Key>,
    callbacks: Option<Callbacks>,
    /// Jobs launched while there were no workers: their participants wait for a thread that waits
    /// for them, or for the next workers ([`set_worker_count`]).
    unhelped: Vec<Arc<Run>>,
    /// The length at which `unhelped` drops the runs nobody needs to help any more (doubling, so
    /// that pruning stays linear in the launches).
    unhelped_prune_at: usize,
    /// Monotonic stamp for O(1) dependency deduplication in [`Graph::insert`].
    dep_stamp: u32,
}

static GRAPH: Mutex<Graph> = Mutex::new(Graph {
    slots: Vec::new(),
    free: Vec::new(),
    batch: Vec::new(),
    callbacks: None,
    unhelped: Vec::new(),
    unhelped_prune_at: UNHELPED_PRUNE_MIN,
    dep_stamp: 0,
});

/// The smallest length at which the list of runs launched without workers is pruned.
const UNHELPED_PRUNE_MIN: usize = 64;

/// Signalled when a job some thread waits for is done or ready to run, and, while there are no
/// workers, when it is prepared.
static CHANGED: Condvar = Condvar::new();

fn graph() -> MutexGuard<'static, Graph> {
    GRAPH.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Node {
    /// Whether a thread waiting for it may still have to run part of it or wait for it: not
    /// done, and not prepared with every participant taken.
    fn open_here(&self) -> bool {
        if self.state != State::Launched {
            return self.state != State::Done;
        }
        let run = &self.run;
        let participants = run.participants.load(Ordering::Acquire);
        !run.preparing.load(Ordering::Acquire)
            || participants == 0
            || run.next.load(Ordering::Relaxed) < participants
    }
}

impl Graph {
    fn node(&self, key: Key) -> Option<&Node> {
        let slot = self.slots.get(key.slot as usize)?;
        if slot.generation != key.generation {
            return None;
        }
        slot.node.as_ref()
    }

    fn node_mut(&mut self, key: Key) -> Option<&mut Node> {
        let slot = self.slots.get_mut(key.slot as usize)?;
        if slot.generation != key.generation {
            return None;
        }
        slot.node.as_mut()
    }

    #[inline]
    fn next_dep_stamp(&mut self) -> u32 {
        self.dep_stamp = self.dep_stamp.wrapping_add(1);
        if self.dep_stamp == 0 {
            for slot in &mut self.slots {
                slot.dep_stamp = 0;
            }
            self.dep_stamp = 1;
        }
        self.dep_stamp
    }

    fn insert(
        &mut self,
        user: usize,
        combination: bool,
        state: State,
        dependencies: &[u64],
    ) -> Key {
        let callbacks = self
            .callbacks
            .expect("Unbound: a job was scheduled before the job system's callbacks were set");
        let slot = match self.free.pop() {
            Some(slot) => slot,
            None => {
                self.slots.push(Slot {
                    generation: 1,
                    dep_stamp: 0,
                    node: None,
                });
                (self.slots.len() - 1) as u32
            }
        };
        let key = Key {
            slot,
            generation: self.slots[slot as usize].generation,
        };
        let mut node = Node {
            run: Arc::new(Run {
                key,
                user,
                callbacks,
                preparing: AtomicBool::new(false),
                prepare_failed: AtomicBool::new(false),
                participants: AtomicU32::new(0),
                next: AtomicU32::new(0),
                remaining: AtomicU32::new(0),
            }),
            combination,
            state,
            held: false,
            pending: 0,
            dependencies: SmallKeys::default(),
            dependents: SmallKeys::default(),
            waiters: 0,
        };
        if dependencies.len() == 1 {
            // Single-dependency fast path (normal `schedule()` calls): no stamp needed.
            if let Some(dependency) = Key::of(dependencies[0])
                && let Some(other) = self.node_mut(dependency)
                && other.state != State::Done
            {
                other.dependents.push(key);
                node.pending += 1;
                node.dependencies.push(dependency);
            }
        } else if dependencies.len() > 1 {
            // O(N) first-seen-order deduplication using a generation-checked per-slot stamp.
            let stamp = self.next_dep_stamp();
            for &dependency in dependencies {
                let Some(dependency) = Key::of(dependency) else {
                    continue;
                };
                // A released or done dependency is no dependency.
                let Some(dep_slot) = self.slots.get_mut(dependency.slot as usize) else {
                    continue;
                };
                if dep_slot.generation != dependency.generation || dep_slot.dep_stamp == stamp {
                    continue;
                }
                let Some(other) = dep_slot.node.as_mut() else {
                    continue;
                };
                if other.state == State::Done {
                    continue;
                }
                dep_slot.dep_stamp = stamp;
                other.dependents.push(key);
                node.pending += 1;
                node.dependencies.push(dependency);
            }
        }
        if combination && node.pending == 0 {
            node.state = State::Done;
        }
        self.slots[slot as usize].node = Some(node);
        key
    }

    fn free(&mut self, key: Key) {
        let slot = &mut self.slots[key.slot as usize];
        slot.node = None;
        slot.dep_stamp = 0;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.free.push(key.slot);
    }

    /// Marks a job done, and the combinations that completes; collects the dependents now ready to
    /// run. Returns whether a thread waits for one of them.
    fn complete(&mut self, key: Key, ready: &mut SmallRuns) -> bool {
        let mut wake = false;
        // Combinations completed on the way (allocated only for them).
        let mut combinations = Vec::new();
        let mut next = Some(key);
        while let Some(key) = next.take().or_else(|| combinations.pop()) {
            let Some(node) = self.node_mut(key) else {
                continue;
            };
            node.state = State::Done;
            wake |= node.waiters != 0;
            let (first_dep, rest_deps) = node.dependents.take();
            for dependent in first_dep.into_iter().chain(rest_deps) {
                let Some(node) = self.node_mut(dependent) else {
                    continue;
                };
                node.pending -= 1;
                if node.pending != 0 {
                    continue;
                }
                // A waiting thread may run a batched job now.
                wake |= node.waiters != 0;
                if node.combination {
                    combinations.push(dependent);
                } else if node.state == State::Waiting {
                    node.state = State::Launched;
                    ready.push(node.run.clone());
                }
            }
        }
        wake
    }

    /// The job and the unfinished dependencies it waits for, each after its dependencies.
    fn in_dependency_order(&self, key: Key) -> Vec<Key> {
        let Some(node) = self.node(key) else {
            return Vec::new();
        };
        if node.pending == 0 {
            return vec![key];
        }
        let mut order = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![(key, false)];
        while let Some((key, expanded)) = stack.pop() {
            if expanded {
                order.push(key);
                continue;
            }
            let Some(node) = self.node(key) else { continue };
            if node.state == State::Done || !seen.insert(key) {
                continue;
            }
            stack.push((key, true));
            stack.extend(node.dependencies.iter().map(|d| (d, false)));
        }
        order
    }
}

/// Sets the managed engine's callbacks; the jobs scheduled from then on use them.
pub fn set_callbacks(callbacks: Callbacks) {
    graph().callbacks = Some(callbacks);
}

/// Schedules a job into the batch, after `dependency` (a handle, or 0).
pub fn schedule(user: usize, dependency: u64) -> u64 {
    let mut graph = graph();
    let key = graph.insert(user, false, State::Batched, &[dependency]);
    graph.batch.push(key);
    key.handle()
}

/// Register dependency edges without making the job runnable. Unlike a batch hold,
/// this also excludes explicit starts and waiters while the caller prepares its inputs.
pub fn reserve(user: usize, dependency: u64) -> u64 {
    graph()
        .insert(user, false, State::Reserved, &[dependency])
        .handle()
}

/// Publish the caller's completed setup under the same lock as flush and wait.
pub fn publish(handle: u64) -> bool {
    let Some(key) = Key::of(handle) else {
        return false;
    };
    let mut graph = graph();
    let Some(node) = graph.node_mut(key) else {
        return false;
    };
    if node.state != State::Reserved {
        return false;
    }
    node.state = State::Batched;
    let wake = node.waiters != 0;
    graph.batch.push(key);
    if wake {
        CHANGED.notify_all();
    }
    true
}

/// A job done when `dependencies` are (`JobHandle.CombineDependencies`), with nothing to run.
pub fn combine(user: usize, dependencies: &[u64]) -> u64 {
    graph()
        .insert(user, true, State::Waiting, dependencies)
        .handle()
}

/// Keeps a batched job in the batch over flushes (or lets it go); returns whether it is batched.
pub fn set_held(handle: u64, held: bool) -> bool {
    let Some(key) = Key::of(handle) else {
        return false;
    };
    let mut graph = graph();
    match graph.node_mut(key) {
        Some(node) => {
            node.held = held;
            node.state == State::Batched
        }
        None => false,
    }
}

/// Hands the batch to the workers (`ScheduleBatchedJobs`): the jobs whose dependencies are done
/// start, the others when they are. Held jobs stay batched.
pub fn flush() {
    let mut ready = SmallRuns::default();
    {
        let mut graph = graph();
        let mut batch = std::mem::take(&mut graph.batch);
        batch.retain(|&key| {
            let Some(node) = graph.node_mut(key) else {
                return false;
            };
            if node.state != State::Batched {
                return false;
            }
            if node.held {
                return true;
            }
            if node.pending == 0 {
                node.state = State::Launched;
                ready.push(node.run.clone());
            } else {
                node.state = State::Waiting;
            }
            false
        });
        graph.batch = batch;
    }
    launch_all(ready);
}

/// Hands one batched job to the workers, held or not, leaving the rest of the batch.
pub fn start(handle: u64) {
    let Some(key) = Key::of(handle) else { return };
    let run = {
        let mut graph = graph();
        let Some(node) = graph.node_mut(key) else {
            return;
        };
        if node.state != State::Batched {
            return;
        }
        if node.pending != 0 {
            node.state = State::Waiting;
            return;
        }
        node.state = State::Launched;
        node.run.clone()
    };
    launch(run, false);
}

/// Whether the job is done (a released or unknown handle is).
pub fn is_done(handle: u64) -> bool {
    let Some(key) = Key::of(handle) else {
        return true;
    };
    graph()
        .node(key)
        .is_none_or(|node| node.state == State::Done)
}

/// Forgets a done job: its handle names no job from now on. A job not done is kept.
pub fn release(handle: u64) {
    let Some(key) = Key::of(handle) else { return };
    let mut graph = graph();
    match graph.node(key) {
        Some(node) if node.state == State::Done => graph.free(key),
        Some(node) => tracing::error!("Unbound: job {handle:#x} released while {:?}", node.state),
        None => {}
    }
}

/// Returns once the job is done (`JobHandle.Complete` without the flush and the safety sync). What
/// it waits for that has not started runs here, dependencies first, and so do a parallel job's
/// participants left; the thread sleeps only while everything it waits for runs elsewhere.
/// Returns whether the job was not done yet.
pub fn wait(handle: u64) -> bool {
    let Some(target) = Key::of(handle) else {
        return false;
    };
    let mut graph = graph();
    if graph
        .node(target)
        .is_none_or(|node| node.state == State::Done)
    {
        return false;
    }
    let mut order = graph.in_dependency_order(target);
    let open =
        |graph: &Graph, key: Key| key == target || graph.node(key).is_some_and(Node::open_here);
    // Jobs before `first` are done or taken by other threads.
    let mut first = 0;
    let mut pending = false;
    loop {
        if graph
            .node(target)
            .is_none_or(|node| node.state == State::Done)
        {
            return pending;
        }
        pending = true;
        while !open(&graph, order[first]) {
            first += 1;
        }
        if let Some((run, prepared)) = runnable_here(&mut graph, &order[first..]) {
            drop(graph);
            if prepared {
                run_participants(&run);
            } else {
                launch(run, true);
            }
            graph = self::graph();
            continue;
        }
        // Everything left runs elsewhere (or waits for what does): sleep until the first of it
        // is done or ready. What this thread no longer waits for or can take part in drops out.
        order.drain(..first);
        first = 0;
        order.retain(|&key| open(&graph, key));
        let key = order[0];
        if let Some(node) = graph.node_mut(key) {
            node.waiters += 1;
        }
        graph = CHANGED.wait(graph).unwrap_or_else(PoisonError::into_inner);
        if let Some(node) = graph.node_mut(key) {
            node.waiters -= 1;
        }
    }
}

/// The first of `keys` this thread can work on: a job whose dependencies are done that nobody
/// prepared yet (claimed for launching here: false), or a prepared one with participants left
/// (true).
fn runnable_here(graph: &mut Graph, keys: &[Key]) -> Option<(Arc<Run>, bool)> {
    for &key in keys {
        let Some(node) = graph.node_mut(key) else {
            continue;
        };
        match node.state {
            State::Batched | State::Waiting if node.pending == 0 && !node.combination => {
                node.state = State::Launched;
                return Some((node.run.clone(), false));
            }
            State::Launched => {
                let run = &node.run;
                if !run.preparing.load(Ordering::Acquire) {
                    return Some((run.clone(), false));
                }
                let participants = run.participants.load(Ordering::Acquire);
                if participants != 0 && run.next.load(Ordering::Relaxed) < participants {
                    return Some((run.clone(), true));
                }
            }
            _ => {}
        }
    }
    None
}

/// Claims preparation of `run`, runs its prepare callback, spawns any helper participants, and
/// returns whether the caller should run participants on this thread (`here` and claimed).
fn prepare_and_spawn(run: &Arc<Run>, here: bool) -> bool {
    if run.preparing.swap(true, Ordering::AcqRel) {
        return false;
    }
    let participants = catch_unwind(AssertUnwindSafe(|| (run.callbacks.prepare)(run.user)))
        .unwrap_or_else(|panic| {
            report_panic("preparing", run, &panic);
            run.prepare_failed.store(true, Ordering::Relaxed);
            1
        })
        .max(1);
    run.remaining.store(participants, Ordering::Relaxed);
    run.participants.store(participants, Ordering::Release);
    let helpers = (participants - u32::from(here)) as usize;
    if helpers != 0 {
        if let Some(shared) = workers::current_worker_pool() {
            // On a worker of the current pool: its own queue, without the workers' lock.
            let count = helpers.min(max_helpers_per_launch(shared.num_threads()));
            shared.spawn_run(count, Arc::clone(run));
        } else if let Some(pool) = workers::pool() {
            spawn_helpers(&pool, run, helpers);
        } else {
            // No workers (JobWorkerCount 0): a thread waiting for the job runs its participants,
            // or the next workers do.
            {
                let mut graph = graph();
                if graph.unhelped.len() >= graph.unhelped_prune_at {
                    graph.unhelped.retain(|run| run.unclaimed() != 0);
                    graph.unhelped_prune_at = UNHELPED_PRUNE_MIN.max(2 * graph.unhelped.len());
                }
                graph.unhelped.push(Arc::clone(run));
                if graph.node(run.key).is_some_and(|node| node.waiters != 0) {
                    CHANGED.notify_all();
                }
            }
            // The count may have been raised meanwhile.
            if worker_count() != 0 {
                help_unhelped();
            }
        }
    }
    here
}

/// Prepares a launched job, unless another thread already does, and runs its participants: on
/// this thread too when `here`.
fn launch(run: Arc<Run>, here: bool) {
    if prepare_and_spawn(&run, here) {
        run_participants(&run);
    }
}

/// Caps simultaneous worker wakeups for a single parallel job launch on high-SMT CPUs.
/// Every woken worker loops in [`run_participants`] until all participants are claimed, so
/// waking more threads than physical-core headroom only adds futex/mutex thundering herd and
/// SMT contention against the main and render threads.
#[inline]
fn max_helpers_per_launch(pool_threads: usize) -> usize {
    if pool_threads > 6 {
        (pool_threads / 2).min(6)
    } else {
        pool_threads
    }
}

fn spawn_helpers(pool: &workers::JobPool, run: &Arc<Run>, helpers: usize) {
    let count = helpers.min(max_helpers_per_launch(pool.num_threads()));
    pool.spawn_run(count, Arc::clone(run));
}

/// Sets `JobsUtility.JobWorkerCount` ([`workers::set_worker_count`]); the participants left of
/// jobs launched while there were no workers go to the new workers.
pub fn set_worker_count(count: usize) {
    workers::set_worker_count(count);
    help_unhelped();
}

/// Hands the participants left of the jobs launched without workers to the workers, if there are
/// any now. (A launch adds to the list, then reads the count; a count change writes the count,
/// then takes the list: one of them sees the other.)
fn help_unhelped() {
    loop {
        let runs = std::mem::take(&mut graph().unhelped);
        if runs.is_empty() {
            return;
        }
        if let Some(pool) = workers::pool() {
            for run in runs {
                spawn_helpers(&pool, &run, run.unclaimed() as usize);
            }
            return;
        }
        graph().unhelped.extend(runs);
        if worker_count() == 0 {
            return;
        }
    }
}

/// Launches jobs that became ready. Several ready on a thread that is not a current worker (a
/// flush, or a worker of a pool the worker count replaced) go
/// to the workers in one task, which launches them there: one wake-up of the pool instead of one
/// per job.
fn launch_all(mut ready: SmallRuns) {
    if ready.is_empty() {
        return;
    }
    if ready.has_multiple() && !workers::on_current_worker() {
        if let Some(pool) = workers::pool() {
            pool.spawn(move || ready.into_iter().for_each(|run| launch(run, false)));
            return;
        }
    }
    if !ready.has_multiple() {
        if let Some(run) = ready.take_first() {
            launch(run, false);
        }
        return;
    }
    for run in ready.into_iter() {
        launch(run, false);
    }
}

impl Run {
    /// Participants nobody claimed yet (0 before the job is prepared).
    fn unclaimed(&self) -> u32 {
        let participants = self.participants.load(Ordering::Acquire);
        participants.saturating_sub(self.next.load(Ordering::Relaxed))
    }
}

/// Claims and runs the job's participants until none is left. On a current worker thread, if
/// finishing the job unlocks a ready dependent, continues running one dependent inline in a tail
/// loop instead of round-tripping through the pool queue and condvar.
pub(crate) fn run_participants(initial: &Run) {
    let mut owned_current: Option<Arc<Run>> = None;
    loop {
        let run: &Run = owned_current.as_deref().unwrap_or(initial);
        let participants = run.participants.load(Ordering::Acquire);
        let mut finished_this = false;
        loop {
            let index = run.next.fetch_add(1, Ordering::Relaxed);
            if index >= participants {
                break;
            }
            let thread = thread_index();
            if run.prepare_failed.load(Ordering::Relaxed) {
                // Its body would run unprepared; it only completes.
            } else if let Err(panic) = catch_unwind(AssertUnwindSafe(|| {
                (run.callbacks.execute)(run.user, index as i32, thread)
            })) {
                report_panic("running", run, &panic);
            }
            if run.remaining.fetch_sub(1, Ordering::AcqRel) == 1 {
                finished_this = true;
                break;
            }
        }
        if !finished_this {
            return;
        }
        let Some(next_run) = finish(run, workers::on_current_worker()) else {
            return;
        };
        if !prepare_and_spawn(&next_run, true) {
            return;
        }
        owned_current = Some(next_run);
    }
}

fn finish(run: &Run, take_inline_next: bool) -> Option<Arc<Run>> {
    if let Err(panic) = catch_unwind(AssertUnwindSafe(|| (run.callbacks.finish)(run.user))) {
        report_panic("finishing", run, &panic);
    }
    let mut ready = SmallRuns::default();
    let wake = graph().complete(run.key, &mut ready);
    if wake {
        CHANGED.notify_all();
    }
    let inline_next = if take_inline_next {
        ready.take_first()
    } else {
        None
    };
    launch_all(ready);
    inline_next
}

fn report_panic(what: &str, run: &Run, panic: &Box<dyn std::any::Any + Send>) {
    tracing::error!(
        "Unbound: a job panicked while {what} (job {:#x}): {}",
        run.key.handle(),
        panic_message(panic)
    );
}

pub(crate) fn panic_message(panic: &Box<dyn std::any::Any + Send>) -> &str {
    if let Some(message) = panic.downcast_ref::<&str>() {
        message
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message
    } else {
        "(no message)"
    }
}
