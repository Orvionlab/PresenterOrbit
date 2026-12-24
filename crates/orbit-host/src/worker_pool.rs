//! One group of threads for all per-pixel work, so that outputs which render at the same time share
//! the processor instead of each starting a thread per core for every step.

use std::collections::VecDeque;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

struct Job {
    /// Points into the stack of `run`, which returns only after every helper is done with it.
    work: *const (dyn Fn() + Sync),
    progress: Mutex<Progress>,
    finished: Condvar,
}

#[derive(Default)]
struct Progress {
    helping: usize,
    panicked: bool,
}

// SAFETY: `work` is `Sync`, and `run` keeps it alive for as long as a helper can reach it.
unsafe impl Send for Job {}
// SAFETY: as above.
unsafe impl Sync for Job {}

#[derive(Default)]
struct Queue {
    jobs: Mutex<VecDeque<Arc<Job>>>,
    waiting: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn threads() -> usize {
    static THREADS: OnceLock<usize> = OnceLock::new();
    *THREADS.get_or_init(|| std::thread::available_parallelism().map_or(1, usize::from))
}

fn queue() -> &'static Queue {
    static QUEUE: OnceLock<&'static Queue> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let queue: &'static Queue = Box::leak(Box::default());
        for index in 1..threads() {
            // With fewer helpers the callers do more of the work themselves.
            let _ = std::thread::Builder::new()
                .name(format!("presenter-orbit-pixels-{index}"))
                .spawn(move || help(queue));
        }
        queue
    })
}

fn help(queue: &Queue) {
    loop {
        let job = {
            let mut jobs = lock(&queue.jobs);
            loop {
                if let Some(job) = jobs.pop_front() {
                    // Counted while the queue is locked, so `run` cannot miss this helper.
                    lock(&job.progress).helping += 1;
                    break job;
                }
                jobs = queue
                    .waiting
                    .wait(jobs)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        // SAFETY: `run` waits for this helper before `work` goes away.
        let result = catch_unwind(AssertUnwindSafe(|| unsafe { (*job.work)() }));
        let mut progress = lock(&job.progress);
        progress.helping -= 1;
        progress.panicked |= result.is_err();
        job.finished.notify_all();
    }
}

/// Runs `work` here and on at most `threads - 1` helpers. The work divides itself and returns when
/// nothing is left, so a call never waits for helpers that are busy elsewhere.
pub(crate) fn run(threads: usize, work: &(dyn Fn() + Sync)) {
    if threads <= 1 {
        return work();
    }
    let queue = queue();
    // SAFETY: only the lifetime changes; this function outlives every use of the pointer.
    let work_pointer = unsafe {
        std::mem::transmute::<*const (dyn Fn() + Sync + '_), *const (dyn Fn() + Sync + 'static)>(
            work,
        )
    };
    let job = Arc::new(Job {
        work: work_pointer,
        progress: Mutex::default(),
        finished: Condvar::new(),
    });
    lock(&queue.jobs).extend((1..threads).map(|_| Arc::clone(&job)));
    queue.waiting.notify_all();
    let result = catch_unwind(AssertUnwindSafe(work));
    lock(&queue.jobs).retain(|waiting| !Arc::ptr_eq(waiting, &job));
    let mut progress = lock(&job.progress);
    while progress.helping > 0 {
        progress = job
            .finished
            .wait(progress)
            .unwrap_or_else(PoisonError::into_inner);
    }
    if let Err(panic) = result {
        resume_unwind(panic);
    }
    assert!(!progress.panicked, "a pixel worker panicked");
}
