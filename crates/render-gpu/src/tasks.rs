//! The render task pool: long-lived threads that take the renderer's parallel work off the main
//! thread.
//!
//! Its threads start once, when the pool is built, through [`crate::threads::start`], so they run
//! in the main thread's user-interactive class and a frame's parallel work never waits for a
//! thread to be created. The submission authority owns the process's pool
//! ([`crate::submission::SubmissionAuthority::tasks`]); a pool of any size runs the same path.
#[cfg(any(test, feature = "test-support"))]
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What every pool thread's name starts with; the threads are "render task 0", "render task 1"
/// and so on.
pub const THREAD_NAME: &str = "render task";

/// Threads the main thread and the submission lane keep for themselves.
const RESERVED_THREADS: usize = 2;

thread_local! {
    /// Whether this thread is a render task pool thread, for as long as it serves the pool.
    static ON_RENDER_TASK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the calling thread is one of a render task pool's threads.
pub fn on_render_task() -> bool {
    ON_RENDER_TASK.get()
}

/// A fixed set of threads that run borrowed jobs for the caller.
pub struct RenderTasks {
    pool: rayon::ThreadPool,
    #[cfg(any(test, feature = "test-support"))]
    started: Arc<AtomicUsize>,
}

impl std::fmt::Debug for RenderTasks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderTasks")
            .field("threads", &self.threads())
            .finish_non_exhaustive()
    }
}

/// The pool size for a machine with `logical` logical CPUs: all but the main thread's and the
/// submission lane's, at least one.
pub(crate) fn machine_threads(logical: usize) -> usize {
    logical.saturating_sub(RESERVED_THREADS).max(1)
}

impl RenderTasks {
    /// A pool of `threads` threads, each started once, now. Panics when `threads` is 0 or a
    /// thread cannot be started.
    pub fn new(threads: usize) -> Self {
        assert!(threads > 0, "a render task pool has at least one thread");
        #[cfg(any(test, feature = "test-support"))]
        let started = Arc::new(AtomicUsize::new(0));
        #[cfg(any(test, feature = "test-support"))]
        let counted = Arc::clone(&started);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|index| format!("{THREAD_NAME} {index}"))
            .spawn_handler(|thread| {
                #[cfg(any(test, feature = "test-support"))]
                counted.fetch_add(1, Ordering::Relaxed);
                let name = thread.name().expect("named render task").to_owned();
                crate::threads::start(name, move || {
                    ON_RENDER_TASK.set(true);
                    thread.run();
                    // On Apple the thread returns to libdispatch's pool.
                    ON_RENDER_TASK.set(false);
                });
                Ok(())
            })
            .build()
            .expect("build the render task pool");
        Self {
            pool,
            #[cfg(any(test, feature = "test-support"))]
            started,
        }
    }

    /// A pool sized for this machine: every logical CPU but the main thread's and the
    /// submission lane's, at least one.
    pub fn for_machine() -> Self {
        Self::new(machine_threads(
            std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
        ))
    }

    /// How many threads the pool has.
    pub fn threads(&self) -> usize {
        self.pool.current_num_threads()
    }

    /// Runs `job` for each index below `count`, at most `streams` at a time, on the pool's
    /// threads and never the caller's, and returns the results in index order. Each stream takes
    /// the next index not yet taken, so the results do not depend on which thread ran which
    /// job. The caller blocks until every job has run; a job's panic resumes on the caller.
    pub fn run_indexed<T: Send>(
        &self,
        count: usize,
        streams: usize,
        job: impl Fn(usize) -> T + Sync,
    ) -> Vec<T> {
        use rayon::iter::{IndexedParallelIterator, IntoParallelIterator, ParallelIterator};
        let next = AtomicUsize::new(0);
        let take = |_stream| {
            let mut done = Vec::new();
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= count {
                    return done;
                }
                done.push((index, job(index)));
            }
        };
        // `install` moves the whole run onto a pool thread and blocks the caller until it
        // returns; one stream per item keeps at most `streams` (at least one) taking at once.
        let mut done: Vec<(usize, T)> = self.pool.install(|| {
            (0..streams.max(1).min(count))
                .into_par_iter()
                .with_max_len(1)
                .flat_map_iter(take)
                .collect()
        });
        done.sort_unstable_by_key(|(index, _)| *index);
        done.into_iter().map(|(_, result)| result).collect()
    }

    /// How many threads this pool has started: its size, from the moment it is built.
    #[cfg(any(test, feature = "test-support"))]
    pub fn threads_started(&self) -> usize {
        self.started.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
#[path = "tasks_tests.rs"]
mod tests;
