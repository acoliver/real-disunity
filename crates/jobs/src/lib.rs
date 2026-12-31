//! Shared indexed, CPU background and blocking-I/O work.

mod completions;
mod exits;
mod lane;
mod threads;
mod ticket;
pub use completions::{Completions, FixedCompletions};
use exits::Exits;
pub use exits::on_worker_thread;
use lane::{Lane, Place};
use rayon::ThreadPool;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicUsize, Ordering},
};
pub use threads::start;
use threads::start_default;
pub use ticket::{JobError, Outcome, Ticket};

const RESERVED_THREADS: usize = 2;
const IO_THREADS: usize = 2;

fn workers_for(logical: usize) -> usize {
    logical.saturating_sub(RESERVED_THREADS).max(1)
}

struct Inner {
    cpu: Arc<Lane>,
    io: Arc<Lane>,
    cpu_exits: Arc<Exits>,
    io_exits: Arc<Exits>,
    workers: usize,
}
impl Drop for Inner {
    fn drop(&mut self) {
        let (cpu_jobs, cpu_pool) = self.cpu.stop();
        let (io_jobs, io_pool) = self.io.stop();
        for job in cpu_jobs.into_iter().chain(io_jobs) {
            job.cancel();
        }
        drop((cpu_pool, io_pool));
        for (lane, exits) in [(&self.cpu, &self.cpu_exits), (&self.io, &self.io_exits)] {
            // Rayon ends a pool's threads only after its running jobs return, this one included.
            if exits.is_current() {
                lane.wait_for_other_jobs();
            } else {
                exits.wait();
            }
        }
    }
}

/// A worker pool with indexed work, a bounded CPU background lane and two I/O threads.
///
/// Dropping the last handle cancels queued jobs and waits for running ones. A job that drops it
/// deadlocks if another running job waits for that job.
#[derive(Clone)]
pub struct JobSystem {
    inner: Arc<Inner>,
}
impl std::fmt::Debug for JobSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobSystem")
            .field("workers", &self.inner.workers)
            .finish()
    }
}

fn pool(
    exits: &Arc<Exits>,
    count: usize,
    name: &'static str,
    start: fn(String, Box<dyn FnOnce() + Send>),
) -> ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(count)
        .thread_name(move |index| format!("{name} {index}"))
        .spawn_handler(|thread| {
            let label = thread.name().unwrap_or(name).to_owned();
            start(label, Box::new(exits.enter(move || thread.run())));
            Ok(())
        })
        .build()
        .expect("build a worldrunner job pool")
}

impl JobSystem {
    /// Creates a pool with `workers` persistent CPU threads.
    pub fn new(workers: usize) -> Self {
        assert!(workers > 0, "a job system has at least one worker");
        let (cpu_exits, io_exits) = (Exits::new(), Exits::new());
        let cpu = pool(&cpu_exits, workers, "render task", start);
        let io = pool(&io_exits, IO_THREADS, "worldrunner io", start_default);
        Self {
            inner: Arc::new(Inner {
                cpu: Lane::new(cpu, workers.saturating_sub(1).max(1)),
                io: Lane::new(io, IO_THREADS),
                cpu_exits,
                io_exits,
                workers,
            }),
        }
    }
    /// Creates a pool sized for logical CPUs minus two, with at least one worker.
    pub fn for_machine() -> Self {
        Self::new(workers_for(
            std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
        ))
    }
    /// Returns the one lazily-created process-wide system.
    pub fn shared() -> &'static Self {
        static SHARED: OnceLock<JobSystem> = OnceLock::new();
        SHARED.get_or_init(Self::for_machine)
    }
    /// Runs up to `streams` jobs at once and returns values by index. With one worker, runs on the caller. Panics resume here.
    pub fn run_indexed<T: Send>(
        &self,
        count: usize,
        streams: usize,
        job: impl Fn(usize) -> T + Sync,
    ) -> Vec<T> {
        if on_worker_thread() || self.inner.workers == 1 {
            return (0..count).map(job).collect();
        }
        let Some(pool) = self.inner.cpu.pool() else {
            unreachable!("a live handle keeps its pool")
        };
        let next = AtomicUsize::new(0);
        let values = Mutex::new((0..count).map(|_| None).collect::<Vec<Option<T>>>());
        let amount = streams.max(1).min(count);
        pool.in_place_scope(|scope| {
            for _ in 0..amount {
                let job = &job;
                let next = &next;
                let values = &values;
                scope.spawn(move |_| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= count {
                            break;
                        }
                        let result = job(index);
                        values
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)[index] =
                            Some(result);
                    }
                });
            }
        });
        values
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .into_iter()
            .map(|value| value.unwrap_or_else(|| unreachable!("each frame index is assigned once")))
            .collect()
    }
    /// Submits CPU work, returning its result handle.
    pub fn background<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Ticket<T> {
        self.inner.cpu.submit(Box::new(job), None)
    }
    /// Submits blocking work to the two dedicated I/O workers.
    pub fn io<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static) -> Ticket<T> {
        self.inner.io.submit(Box::new(job), None)
    }
    /// Number of persistent CPU workers in this system.
    pub fn threads(&self) -> usize {
        self.inner.workers
    }
    /// Number of background jobs that can run at once. A pool of several workers keeps one free
    /// for frame work.
    pub fn background_threads(&self) -> usize {
        self.inner.cpu.cap()
    }
    /// Creates a background submitter that permits at most `waiting` queued jobs.
    pub fn background_bounded(&self, waiting: usize) -> BackgroundHandle {
        BackgroundHandle {
            system: self.clone(),
            waiting: waiting.max(1),
            queued: Arc::new(AtomicUsize::new(0)),
        }
    }
}

/// Admission into the background lane with a fixed waiting-job limit.
pub struct BackgroundHandle {
    system: JobSystem,
    waiting: usize,
    queued: Arc<AtomicUsize>,
}
impl BackgroundHandle {
    /// Submits a job or returns its value when this handle's waiting capacity is full.
    pub fn submit<V: Send + 'static, T: Send + 'static>(
        &self,
        value: V,
        job: impl FnOnce(V) -> T + Send + 'static,
    ) -> Result<Ticket<T>, V> {
        let admitted = self
            .queued
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < self.waiting).then_some(count + 1)
            });
        if admitted.is_err() {
            return Err(value);
        }
        let place = Place(Arc::clone(&self.queued));
        let job = Box::new(move || job(value));
        Ok(self.system.inner.cpu.submit(job, Some(place)))
    }
}

#[cfg(test)]
mod tests;
