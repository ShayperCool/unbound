use super::*;
use std::sync::atomic::{AtomicI32, AtomicU32};
use std::sync::{Condvar, Mutex, Once, mpsc};
use std::thread;
use std::time::Duration;

/// A job of the tests: its participant count and body; what its callbacks saw.
struct TestJob {
    participants: u32,
    body: Box<dyn Fn(i32, i32) + Send + Sync>,
    prepared: AtomicU32,
    executed: AtomicU32,
    finished: AtomicU32,
    panic_in_prepare: bool,
    panic_in_finish: bool,
}

impl TestJob {
    fn user(&'static self) -> usize {
        self as *const TestJob as usize
    }
}

fn of(user: usize) -> &'static TestJob {
    // SAFETY: every user value of the tests is a leaked TestJob.
    unsafe { &*(user as *const TestJob) }
}

extern "C-unwind" fn prepare(user: usize) -> u32 {
    let job = of(user);
    job.prepared.fetch_add(1, Ordering::SeqCst);
    if job.panic_in_prepare {
        panic!("test panic in prepare");
    }
    job.participants
}

extern "C-unwind" fn execute(user: usize, index: i32, thread: i32) {
    let job = of(user);
    job.executed.fetch_add(1, Ordering::SeqCst);
    (job.body)(index, thread);
}

extern "C-unwind" fn finish(user: usize) {
    let job = of(user);
    job.finished.fetch_add(1, Ordering::SeqCst);
    if job.panic_in_finish {
        panic!("test panic in finish");
    }
}

fn new_job(participants: u32, body: impl Fn(i32, i32) + Send + Sync + 'static) -> &'static TestJob {
    Box::leak(Box::new(TestJob {
        participants,
        body: Box::new(body),
        prepared: AtomicU32::new(0),
        executed: AtomicU32::new(0),
        finished: AtomicU32::new(0),
        panic_in_prepare: false,
        panic_in_finish: false,
    }))
}

fn noop() -> &'static TestJob {
    new_job(1, |_, _| {})
}

/// Runs a test on its own thread (the "main" thread of the job system: not a worker), one test at
/// a time (the worker count is global), failing it when it does not end within 30 s.
fn run(test: impl FnOnce() + Send + 'static) {
    static SERIAL: Mutex<()> = Mutex::new(());
    static CALLBACKS: Once = Once::new();
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    CALLBACKS.call_once(|| {
        set_callbacks(Callbacks {
            prepare,
            execute,
            finish,
        })
    });
    set_worker_count(max_workers());
    let (sender, receiver) = mpsc::channel();
    let runner = thread::spawn(move || {
        test();
        let _ = sender.send(());
    });
    match receiver.recv_timeout(Duration::from_secs(30)) {
        Ok(()) => runner.join().unwrap(),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            std::panic::resume_unwind(runner.join().unwrap_err())
        }
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("the test did not finish within 30 s"),
    }
    set_worker_count(max_workers());
}

/// A gate the tests open from one thread to release bodies blocked on another.
struct Gate(Mutex<bool>, Condvar);

impl Gate {
    fn new() -> &'static Gate {
        Box::leak(Box::new(Gate(Mutex::new(false), Condvar::new())))
    }
    fn open(&self) {
        *self.0.lock().unwrap() = true;
        self.1.notify_all();
    }
    fn pass(&self) {
        let mut open = self.0.lock().unwrap();
        while !*open {
            open = self.1.wait(open).unwrap();
        }
    }
}

#[test]
fn a_batched_job_starts_only_when_flushed() {
    run(|| {
        let started = Gate::new();
        let gate = Gate::new();
        let job = new_job(1, move |_, _| {
            started.open();
            gate.pass();
        });
        let handle = schedule(job.user(), 0);
        // Nothing hands a batched job to the workers.
        thread::sleep(Duration::from_millis(50));
        assert_eq!(job.prepared.load(Ordering::SeqCst), 0);
        assert!(!is_done(handle));
        flush();
        // Flushing hands the batched job to the workers.
        started.pass();
        assert!(!is_done(handle));
        gate.open();
        wait(handle);
        assert!(is_done(handle));
        assert!(!wait(handle));
        assert_eq!(
            (
                job.prepared.load(Ordering::SeqCst),
                job.executed.load(Ordering::SeqCst),
                job.finished.load(Ordering::SeqCst)
            ),
            (1, 1, 1)
        );
        release(handle);
        assert!(is_done(handle));
    });
}

#[test]
fn wait_runs_unstarted_jobs_and_their_dependencies_on_the_calling_thread() {
    run(|| {
        let caller = thread::current().id();
        let order = Box::leak(Box::new(Mutex::new(Vec::new())));
        let make = |name: &'static str| {
            let order = &*order;
            new_job(1, move |_, thread_index| {
                assert_eq!(thread::current().id(), caller);
                assert_eq!(thread_index, 0);
                order.lock().unwrap().push(name);
            })
        };
        let a = schedule(make("a").user(), 0);
        let b = schedule(make("b").user(), a);
        let c = schedule(make("c").user(), b);
        let other = noop();
        let unrelated = schedule(other.user(), 0);
        assert!(wait(c));
        assert!(!wait(c));
        assert_eq!(*order.lock().unwrap(), ["a", "b", "c"]);
        // Wait runs what it waits for, not the rest of the batch.
        assert_eq!(other.executed.load(Ordering::SeqCst), 0);
        flush();
        wait(unrelated);
        for handle in [a, b, c, unrelated] {
            release(handle);
        }
    });
}

#[test]
fn dependents_run_after_their_dependencies() {
    run(|| {
        let order = Box::leak(Box::new(Mutex::new(Vec::new())));
        let mut previous = 0;
        let mut handles = Vec::new();
        for i in 0..200 {
            let order = &*order;
            previous = schedule(
                new_job(1, move |_, _| order.lock().unwrap().push(i)).user(),
                previous,
            );
            handles.push(previous);
        }
        flush();
        wait(previous);
        assert_eq!(*order.lock().unwrap(), (0..200).collect::<Vec<_>>());
        handles.into_iter().for_each(release);
    });
}

#[test]
fn a_combination_is_done_when_its_dependencies_are() {
    run(|| {
        let gate = Gate::new();
        let blocked = new_job(1, move |_, _| gate.pass());
        let first = schedule(blocked.user(), 0);
        let second = schedule(noop().user(), 0);
        let combined = combine(0, &[first, second, first]);
        flush();
        assert!(!is_done(combined));
        gate.open();
        wait(combined);
        assert!(is_done(first) && is_done(second));
        // Of nothing, or of a released job: done at once.
        let empty = combine(0, &[]);
        assert!(is_done(empty));
        for handle in [first, second, combined, empty] {
            release(handle);
        }
        let stale = combine(0, &[first]);
        assert!(is_done(stale));
        release(stale);
    });
}

#[test]
fn every_participant_of_a_parallel_job_runs_once() {
    run(|| {
        let counts: &'static [AtomicU32; 16] =
            Box::leak(Box::new(std::array::from_fn(|_| AtomicU32::new(0))));
        let job = new_job(16, move |index, thread_index| {
            assert!((0..=max_workers() as i32).contains(&thread_index));
            counts[index as usize].fetch_add(1, Ordering::SeqCst);
        });
        let handle = schedule(job.user(), 0);
        flush();
        wait(handle);
        assert!(counts.iter().all(|c| c.load(Ordering::SeqCst) == 1));
        assert_eq!(job.finished.load(Ordering::SeqCst), 1);
        release(handle);
    });
}

/// A panic in a job's callbacks is reported, and the job still completes: its waiters return and
/// its dependents run (before, a panicking participant left its waiters blocked for ever).
#[test]
fn a_panicking_job_still_completes() {
    run(|| {
        for (in_prepare, in_body, in_finish) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let job = Box::leak(Box::new(TestJob {
                participants: 4,
                body: Box::new(move |index, _| {
                    if in_body && index == 1 {
                        panic!("test panic in a participant");
                    }
                }),
                prepared: AtomicU32::new(0),
                executed: AtomicU32::new(0),
                finished: AtomicU32::new(0),
                panic_in_prepare: in_prepare,
                panic_in_finish: in_finish,
            }));
            let dependent = noop();
            let handle = schedule(job.user(), 0);
            let after = schedule(dependent.user(), handle);
            flush();
            wait(after);
            assert!(is_done(handle));
            assert_eq!(dependent.executed.load(Ordering::SeqCst), 1);
            // A job whose preparation failed only completes: its body would run unprepared.
            let executed = job.executed.load(Ordering::SeqCst);
            assert_eq!(executed, if in_prepare { 0 } else { 4 });
            release(handle);
            release(after);
        }
    });
}

/// With JobWorkerCount 0 nothing runs the jobs but the thread that waits for them.
#[test]
fn without_workers_the_waiting_thread_runs_every_participant() {
    run(|| {
        set_worker_count(0);
        assert_eq!(worker_count(), 0);
        let caller = thread::current().id();
        let job = new_job(8, move |_, thread_index| {
            assert_eq!(thread::current().id(), caller);
            assert_eq!(thread_index, 0);
        });
        let first = schedule(noop().user(), 0);
        let handle = schedule(job.user(), first);
        flush();
        wait(handle);
        assert_eq!(job.executed.load(Ordering::SeqCst), 8);
        release(first);
        release(handle);
    });
}

/// Jobs handed to the workers before JobWorkerCount drops to 0 still run (before, they could stay
/// in a parked worker's queue for ever).
#[test]
fn lowering_the_worker_count_strands_no_job() {
    run(|| {
        let gate = Gate::new();
        let started = Box::leak(Box::new(AtomicU32::new(0)));
        let handles: Vec<u64> = (0..64)
            .map(|_| {
                let started = &*started;
                schedule(
                    new_job(4, move |_, thread_index| {
                        if thread_index != 0 {
                            started.fetch_add(1, Ordering::SeqCst);
                            gate.pass();
                        }
                    })
                    .user(),
                    0,
                )
            })
            .collect();
        flush();
        set_worker_count(0);
        gate.open();
        for &handle in &handles {
            wait(handle);
        }
        handles.into_iter().for_each(release);
    });
}

#[test]
fn worker_thread_indices_follow_the_worker_count() {
    run(|| {
        assert!(max_workers() >= 1);
        assert_eq!(thread_index(), 0);
        let count = max_workers().min(2);
        set_worker_count(count);
        let seen = Box::leak(Box::new(Mutex::new(Vec::new())));
        let gate = Gate::new();
        let job = {
            let seen = &*seen;
            new_job(64, move |_, thread_index| {
                if thread_index != 0 {
                    let name = thread::current().name().unwrap_or_default().to_string();
                    assert_eq!(name, format!("Job.Worker {}", thread_index - 1));
                }
                seen.lock().unwrap().push(thread_index);
                gate.pass();
            })
        };
        let handle = schedule(job.user(), 0);
        flush();
        gate.open();
        wait(handle);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 64);
        assert!(
            seen.iter().all(|&i| (0..=count as i32).contains(&i)),
            "{seen:?}"
        );
        release(handle);
    });
}

/// Wait claims the participants nobody took yet while a parallel job runs on the workers (here
/// the only worker blocks until a participant ran on the waiting thread).
#[test]
fn wait_helps_with_a_running_parallel_job() {
    run(|| {
        set_worker_count(1);
        let gate = Gate::new();
        let job = new_job(4, move |_, thread_index| {
            if thread_index == 0 {
                gate.open();
            } else {
                gate.pass();
            }
        });
        let handle = schedule(job.user(), 0);
        flush();
        wait(handle);
        assert_eq!(job.executed.load(Ordering::SeqCst), 4);
        release(handle);
    });
}

#[test]
fn a_released_handle_names_no_job() {
    run(|| {
        let first = schedule(noop().user(), 0);
        flush();
        wait(first);
        release(first);
        // The slot's next job has another handle; the old one is done and no dependency.
        let next = noop();
        let second = schedule(next.user(), 0);
        assert_ne!(first, second);
        assert!(is_done(first));
        wait(first);
        assert_eq!(next.executed.load(Ordering::SeqCst), 0);
        let third = schedule(noop().user(), first);
        flush();
        wait(third);
        wait(second);
        release(second);
        release(third);
        // Not done: kept.
        let pending = schedule(noop().user(), 0);
        release(pending);
        assert!(!is_done(pending));
        wait(pending);
        release(pending);
    });
}

#[test]
fn reserved_jobs_wait_for_publication_even_when_completed_directly() {
    run(|| {
        let dependency = schedule(noop().user(), 0);
        let job = noop();
        let handle = reserve(job.user(), dependency);
        let key = Key::of(handle).unwrap();
        flush();
        wait(dependency);
        start(handle);
        let waiter = thread::spawn(move || wait(handle));
        // Observe the waiter parked in the graph. A premature launch must fail this
        // test even if execution has not yet reached the prepare callback.
        loop {
            let graph = graph();
            let node = graph.node(key).unwrap();
            assert_eq!(node.state, State::Reserved);
            if node.waiters != 0 {
                break;
            }
            drop(graph);
            thread::yield_now();
        }
        assert_eq!(job.prepared.load(Ordering::SeqCst), 0);
        assert!(publish(handle));
        assert!(waiter.join().unwrap());
        assert!(!publish(handle));
        assert_eq!(job.executed.load(Ordering::SeqCst), 1);
        assert_eq!(job.finished.load(Ordering::SeqCst), 1);
        release(handle);
        release(dependency);
    });
}

#[test]
fn held_jobs_stay_in_the_batch() {
    run(|| {
        let job = noop();
        let handle = schedule(job.user(), 0);
        assert!(set_held(handle, true));
        flush();
        thread::sleep(Duration::from_millis(20));
        assert_eq!(job.prepared.load(Ordering::SeqCst), 0);
        assert!(set_held(handle, false));
        flush();
        wait(handle);
        assert!(!set_held(handle, true));
        release(handle);
        // Start hands out one batched job, held or not, and leaves the others.
        let held = noop();
        let other = noop();
        let held_handle = schedule(held.user(), 0);
        let other_handle = schedule(other.user(), 0);
        set_held(held_handle, true);
        start(held_handle);
        wait(held_handle);
        assert_eq!(other.prepared.load(Ordering::SeqCst), 0);
        flush();
        wait(other_handle);
        release(held_handle);
        release(other_handle);
    });
}

/// A long chain waited for before any flush runs on the caller without deep recursion.
#[test]
fn waiting_for_a_long_chain_does_not_recurse() {
    run(|| {
        let ran = Box::leak(Box::new(AtomicI32::new(0)));
        let mut handles = Vec::with_capacity(100_000);
        let mut previous = 0;
        let body = {
            let ran = &*ran;
            new_job(1, move |_, _| {
                ran.fetch_add(1, Ordering::Relaxed);
            })
        };
        for _ in 0..100_000 {
            previous = schedule(body.user(), previous);
            handles.push(previous);
        }
        wait(previous);
        assert_eq!(ran.load(Ordering::Relaxed), 100_000);
        flush();
        handles.into_iter().for_each(release);
    });
}

/// A job a worker of the replaced pool makes ready runs on the current pool's workers, with their
/// thread indices (before, it went to the old pool's queue, indices above the new count).
#[test]
fn jobs_made_ready_after_a_worker_count_change_run_on_the_new_workers() {
    run(|| {
        if max_workers() < 2 {
            return;
        }
        let gate = Gate::new();
        let started = Gate::new();
        let blocker = new_job(1, move |_, _| {
            started.open();
            gate.pass();
        });
        let seen = Box::leak(Box::new(Mutex::new(Vec::new())));
        let dependent = {
            let seen = &*seen;
            new_job(64, move |_, thread_index| {
                seen.lock().unwrap().push(thread_index)
            })
        };
        let first = schedule(blocker.user(), 0);
        flush();
        started.pass();
        set_worker_count(1);
        let second = schedule(dependent.user(), first);
        flush();
        gate.open();
        // Not waiting here: the dependent is launched by the old pool's worker that ran the
        // blocker.
        while !is_done(second) {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(
            seen.lock().unwrap().iter().all(|&i| i == 1),
            "{:?}",
            seen.lock().unwrap()
        );
        release(first);
        release(second);
    });
}

/// Jobs flushed while JobWorkerCount is 0, and jobs a worker of the replaced pool makes ready
/// then, run on the workers once the count is raised, without a Complete (before, nothing handed
/// them to the new workers).
#[test]
fn raising_the_worker_count_from_zero_runs_the_jobs_flushed_meanwhile() {
    run(|| {
        let gate = Gate::new();
        let started = Gate::new();
        let blocker = new_job(1, move |_, _| {
            started.open();
            gate.pass();
        });
        let seen = Box::leak(Box::new(Mutex::new(Vec::new())));
        let record = |seen: &'static Mutex<Vec<i32>>| {
            move |_, thread_index| seen.lock().unwrap().push(thread_index)
        };
        let flushed = new_job(8, record(seen));
        let made_ready = new_job(8, record(seen));
        let first = schedule(blocker.user(), 0);
        flush();
        started.pass();
        set_worker_count(0);
        let second = schedule(flushed.user(), 0);
        let third = schedule(made_ready.user(), first);
        flush();
        gate.open();
        // The old pool's worker finishes the blocker and makes the third job ready: no workers.
        while !is_done(first) {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(!is_done(second) && !is_done(third));
        set_worker_count(max_workers());
        while !(is_done(second) && is_done(third)) {
            thread::sleep(Duration::from_millis(1));
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 16);
        assert!(seen.iter().all(|&i| i != 0), "{seen:?}");
        for handle in [first, second, third] {
            release(handle);
        }
    });
}

/// Wait runs what it can of the jobs it waits for while another of them runs on a worker (here
/// the worker's job blocks until the waiting thread ran the other).
#[test]
fn wait_runs_later_jobs_while_an_earlier_one_runs_elsewhere() {
    run(|| {
        let gate = Gate::new();
        let started = Gate::new();
        let blocked = new_job(1, move |_, _| {
            started.open();
            gate.pass();
        });
        let opener = new_job(1, move |_, thread_index| {
            assert_eq!(thread_index, 0);
            gate.open();
        });
        let first = schedule(blocked.user(), 0);
        let second = schedule(opener.user(), 0);
        let both = combine(0, &[first, second]);
        start(first);
        started.pass();
        wait(both);
        for handle in [first, second, both] {
            release(handle);
        }
    });
}

#[test]
fn parallel_for_visits_each_index_once_and_handles_edge_cases() {
    run(|| {
        // Empty and single-item cases.
        let zero_called = AtomicU32::new(0);
        parallel_for(0, |_| {
            zero_called.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(zero_called.load(Ordering::Relaxed), 0);

        let one_called = AtomicU32::new(0);
        parallel_for(1, |i| {
            assert_eq!(i, 0);
            one_called.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(one_called.load(Ordering::Relaxed), 1);

        // Multi-item case across active workers.
        const N: usize = 64;
        let counts: [AtomicU32; N] = std::array::from_fn(|_| AtomicU32::new(0));
        parallel_for(N, |i| {
            counts[i].fetch_add(1, Ordering::Relaxed);
        });
        assert!(counts.iter().all(|c| c.load(Ordering::Relaxed) == 1));

        // Zero workers falls back inline.
        set_worker_count(0);
        let counts_zero: [AtomicU32; 16] = std::array::from_fn(|_| AtomicU32::new(0));
        parallel_for(16, |i| {
            assert_eq!(thread_index(), 0);
            counts_zero[i].fetch_add(1, Ordering::Relaxed);
        });
        assert!(counts_zero.iter().all(|c| c.load(Ordering::Relaxed) == 1));

        // Panic on a worker or caller propagates cleanly after all helpers finish.
        set_worker_count(max_workers());
        let panicked = catch_unwind(|| {
            parallel_for(16, |i| {
                if i == 7 {
                    panic!("parallel_for test panic");
                }
            });
        });
        assert!(panicked.is_err());

        // Capped helpers: max_helpers=0 runs inline on caller; max_helpers=1 visits every item once.
        let inline_counts: [AtomicU32; 16] = std::array::from_fn(|_| AtomicU32::new(0));
        parallel_for_with_max_helpers(16, 0, |i| {
            assert_eq!(thread_index(), 0);
            inline_counts[i].fetch_add(1, Ordering::Relaxed);
        });
        assert!(inline_counts.iter().all(|c| c.load(Ordering::Relaxed) == 1));

        let capped_counts: [AtomicU32; 64] = std::array::from_fn(|_| AtomicU32::new(0));
        parallel_for_with_max_helpers(64, 1, |i| {
            capped_counts[i].fetch_add(1, Ordering::Relaxed);
        });
        assert!(capped_counts.iter().all(|c| c.load(Ordering::Relaxed) == 1));

        // Repeated tiny batches stress unclaimed-helper cancellation without deadlock or missed items.
        for _ in 0..200 {
            let tiny: [AtomicU32; 8] = std::array::from_fn(|_| AtomicU32::new(0));
            parallel_for(8, |i| {
                tiny[i].fetch_add(1, Ordering::Relaxed);
            });
            assert!(tiny.iter().all(|c| c.load(Ordering::Relaxed) == 1));
        }

        // Stress the boundary between JoinGuard's spin fast path and slow-path condvar wait so
        // stack-allocated barriers are never destroyed while a finishing helper still notifies.
        for iter in 0..1000 {
            let delay_spins = (iter & 7) * 32;
            let items: [AtomicU32; 16] = std::array::from_fn(|_| AtomicU32::new(0));
            parallel_for_with_max_helpers(16, 4, |i| {
                if thread_index() != 0 && i == 15 {
                    for _ in 0..delay_spins {
                        std::hint::spin_loop();
                    }
                }
                items[i].fetch_add(1, Ordering::Relaxed);
            });
            // Clobber stack right after returning to surface any lingering stack use-after-free.
            let mut clobber = [0xA5u8; 256];
            std::hint::black_box(&mut clobber);
            assert!(items.iter().all(|c| c.load(Ordering::Relaxed) == 1));
        }
    });
}

#[test]
fn deep_serial_chain_and_fanout_complete_in_order_without_stack_overflow() {
    run(|| {
        const CHAIN_LEN: usize = 1500;
        let counter: &'static AtomicU32 = Box::leak(Box::new(AtomicU32::new(0)));
        let mut handles = Vec::with_capacity(CHAIN_LEN);
        let mut dep = 0u64;
        for expected in 0..CHAIN_LEN as u32 {
            let job = new_job(1, move |_, _| {
                let prev = counter.fetch_add(1, Ordering::SeqCst);
                assert_eq!(prev, expected);
            });
            dep = schedule(job.user(), dep);
            handles.push(dep);
            if expected % 17 == 16 {
                flush();
            }
        }
        flush();
        wait(dep);
        assert_eq!(counter.load(Ordering::SeqCst), CHAIN_LEN as u32);
        for h in handles {
            release(h);
        }

        // Fan-out > 1 exercises SmallKeys and SmallRuns spilling beyond inline-1 storage.
        let root_done: &'static AtomicU32 = Box::leak(Box::new(AtomicU32::new(0)));
        let branch_sum: &'static AtomicU32 = Box::leak(Box::new(AtomicU32::new(0)));
        let root = schedule(
            new_job(1, move |_, _| {
                root_done.store(1, Ordering::SeqCst);
            })
            .user(),
            0,
        );
        let mut branches = Vec::new();
        for b in 0..8u32 {
            let h = schedule(
                new_job(2, move |_, _| {
                    assert_eq!(root_done.load(Ordering::SeqCst), 1);
                    branch_sum.fetch_add(b + 1, Ordering::SeqCst);
                })
                .user(),
                root,
            );
            branches.push(h);
        }
        let joined = combine(0, &branches);
        let tail = schedule(
            new_job(1, move |_, _| {
                // 2 participants per branch * sum(1..=8) = 2 * 36 = 72
                assert_eq!(branch_sum.load(Ordering::SeqCst), 72);
            })
            .user(),
            joined,
        );
        flush();
        wait(tail);
        release(tail);
        release(joined);
        for h in branches {
            release(h);
        }
        release(root);
    });
}

#[test]
fn combine_preserves_first_seen_order_and_handles_edge_cases() {
    run(|| {
        let gate = Gate::new();
        let blocked = new_job(1, move |_, _| gate.pass());
        let done_job = schedule(noop().user(), 0);
        flush();
        wait(done_job);

        let released_job = schedule(noop().user(), 0);
        flush();
        wait(released_job);
        release(released_job);

        // Reuse the freed slot so `reused_live` shares the same slot index as `released_job`
        // with a bumped generation.
        let reused_live = schedule(blocked.user(), 0);
        assert_eq!(
            Key::of(released_job).unwrap().slot,
            Key::of(reused_live).unwrap().slot
        );
        assert_ne!(released_job, reused_live);

        let a = schedule(blocked.user(), 0);
        let b = schedule(blocked.user(), 0);
        let c = schedule(blocked.user(), 0);

        // Mix empty handles (0), completed handles, stale released handle (same slot as reused_live),
        // live handles, and duplicates.
        let input = [
            0,
            released_job,
            done_job,
            c,
            a,
            c,
            reused_live,
            b,
            a,
            0,
            reused_live,
            b,
            released_job,
        ];
        let combined = combine(0, &input);
        assert!(!is_done(combined));

        // Verify exact deduplication and first-seen order in the graph node.
        {
            let g = graph();
            let key = Key::of(combined).unwrap();
            let node = g.node(key).unwrap();
            let deps: Vec<u64> = node.dependencies.iter().map(Key::handle).collect();
            assert_eq!(deps, vec![c, a, reused_live, b]);
            assert_eq!(node.pending, 4);
        }

        // Diamond DAG: root -> (left, right) -> joined -> sink.
        let root = schedule(blocked.user(), 0);
        let left = schedule(noop().user(), root);
        let right = schedule(noop().user(), root);
        let diamond_join = combine(0, &[left, right, left, right]);
        let sink_ran: &'static AtomicU32 = Box::leak(Box::new(AtomicU32::new(0)));
        let sink = schedule(
            new_job(1, move |_, _| {
                sink_ran.fetch_add(1, Ordering::SeqCst);
            })
            .user(),
            diamond_join,
        );

        flush();
        assert!(!is_done(combined));
        assert!(!is_done(diamond_join));
        assert_eq!(sink_ran.load(Ordering::SeqCst), 0);

        gate.open();
        wait(combined);
        wait(sink);
        assert!(is_done(combined));
        assert!(is_done(diamond_join));
        assert_eq!(sink_ran.load(Ordering::SeqCst), 1);

        for h in [
            done_job,
            reused_live,
            a,
            b,
            c,
            combined,
            root,
            left,
            right,
            diamond_join,
            sink,
        ] {
            release(h);
        }
    });
}

#[test]
fn combine_scales_linearly_for_large_dependency_counts() {
    run(|| {
        use std::time::Instant;

        let mut timings_us = Vec::new();
        for &n in &[64usize, 256, 1024, 8192] {
            let handles: Vec<u64> = (0..n).map(|_| schedule(noop().user(), 0)).collect();
            // Mix in duplicates at the tail to exercise both unique inserts and duplicate hits.
            let mut with_dups = Vec::with_capacity(n + 32);
            with_dups.extend_from_slice(&handles);
            for i in 0..32 {
                with_dups.push(handles[i % n]);
            }

            let start = Instant::now();
            let combined = combine(0, &with_dups);
            let elapsed_us = start.elapsed().as_secs_f64() * 1_000_000.0;
            timings_us.push((n, elapsed_us));

            {
                let g = graph();
                let node = g.node(Key::of(combined).unwrap()).unwrap();
                assert_eq!(node.pending, n as u32);
                let deps: Vec<u64> = node.dependencies.iter().map(Key::handle).collect();
                assert_eq!(deps, handles);
            }

            wait(combined);
            release(combined);
            for h in handles {
                release(h);
            }
        }

        // On quadratic O(N^2) dedup, 8192 deps takes ~(8192/256)^2 = 1024x longer than 256.
        // Linear O(N) scaling keeps the 32x input ratio well below 250x and absolute time < 10 ms.
        let t_256 = timings_us[1].1.max(1.0);
        let t_8192 = timings_us[3].1;
        assert!(
            t_8192 < 10_000.0,
            "combine(8192) took {t_8192:.1} us (expected O(N) < 10 ms); timings={timings_us:?}"
        );
        assert!(
            t_8192 / t_256 < 250.0,
            "combine scaling looks quadratic: t(256)={t_256:.1} us, t(8192)={t_8192:.1} us, ratio={:.1}x",
            t_8192 / t_256
        );
    });
}

#[test]
fn combine_handles_dep_stamp_wraparound_and_deep_chain() {
    run(|| {
        let gate = Gate::new();
        let blocked = new_job(1, move |_, _| gate.pass());
        let a = schedule(blocked.user(), 0);
        let b = schedule(blocked.user(), 0);

        // Control for wraparound reset: first stamp live slots `a` and `b` with stamp `1`,
        // then jump the counter to `u32::MAX` so the next combine wraps `u32::MAX -> 0 -> 1`.
        // Without clearing live slot stamps on wraparound, `a` and `b` would be spuriously skipped.
        {
            let mut g = graph();
            g.dep_stamp = 0;
        }
        let c1 = combine(0, &[a, b, a]);
        {
            let mut g = graph();
            assert_eq!(g.dep_stamp, 1);
            assert_eq!(g.slots[Key::of(a).unwrap().slot as usize].dep_stamp, 1);
            assert_eq!(g.slots[Key::of(b).unwrap().slot as usize].dep_stamp, 1);
            g.dep_stamp = u32::MAX;
        }
        let c2 = combine(0, &[b, a, b, a]);
        let c3 = combine(0, &[a, b, a, b]);
        {
            let g = graph();
            assert_eq!(g.dep_stamp, 2);
            let d1: Vec<u64> = g
                .node(Key::of(c1).unwrap())
                .unwrap()
                .dependencies
                .iter()
                .map(Key::handle)
                .collect();
            let d2: Vec<u64> = g
                .node(Key::of(c2).unwrap())
                .unwrap()
                .dependencies
                .iter()
                .map(Key::handle)
                .collect();
            let d3: Vec<u64> = g
                .node(Key::of(c3).unwrap())
                .unwrap()
                .dependencies
                .iter()
                .map(Key::handle)
                .collect();
            assert_eq!(d1, vec![a, b]);
            assert_eq!(d2, vec![b, a]);
            assert_eq!(d3, vec![a, b]);
        }

        // Deep chain mixed with combine fan-in.
        let mut chain = Vec::with_capacity(512);
        let mut prev = c3;
        for _ in 0..512 {
            prev = schedule(noop().user(), prev);
            chain.push(prev);
        }
        let tail_combine = combine(0, &[prev, c1, c2, prev]);
        flush();
        gate.open();
        wait(tail_combine);
        assert!(is_done(tail_combine));
        assert!(is_done(prev));

        release(tail_combine);
        for h in chain {
            release(h);
        }
        for h in [a, b, c1, c2, c3] {
            release(h);
        }
    });
}
