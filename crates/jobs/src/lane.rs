//! A bounded queue of jobs in front of one rayon pool.

use crate::ticket::{Cell, JobError, Ticket};
use rayon::ThreadPool;
use std::collections::VecDeque;
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicUsize, Ordering},
};

pub(crate) fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One waiting place of a bounded handle, freed when dropped.
pub(crate) struct Place(pub(crate) Arc<AtomicUsize>);
impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

type Job<T> = Box<dyn FnOnce() -> T + Send>;

struct Waiting<T> {
    job: Job<T>,
    place: Option<Place>,
}

/// A queued job. Whoever takes the waiting value decides the outcome.
pub(crate) trait Queued: Send + Sync {
    fn run(&self);
    fn cancel(&self) -> bool;
}

struct Slot<T> {
    waiting: Mutex<Option<Waiting<T>>>,
    cell: Arc<Cell<T>>,
}
impl<T: Send> Queued for Slot<T> {
    fn run(&self) {
        let taken = lock(&self.waiting).take();
        let Some(Waiting { job, place }) = taken else {
            return;
        };
        drop(place);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
            .map_err(|payload| JobError::Panicked(panic_message(&*payload)));
        self.cell.finish(result);
    }
    fn cancel(&self) -> bool {
        let taken = lock(&self.waiting).take();
        let cancelled = taken.is_some();
        drop(taken);
        if cancelled {
            self.cell.finish(Err(JobError::Cancelled));
        }
        cancelled
    }
}

struct State {
    queue: VecDeque<Arc<dyn Queued>>,
    active: usize,
    pool: Option<Arc<ThreadPool>>,
}

/// Jobs waiting for a pool. The pool is gone once the lane has stopped.
pub(crate) struct Lane {
    state: Mutex<State>,
    ended: Condvar,
    cap: usize,
}

impl Lane {
    pub(crate) fn new(pool: ThreadPool, cap: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                active: 0,
                pool: Some(Arc::new(pool)),
            }),
            ended: Condvar::new(),
            cap,
        })
    }

    pub(crate) fn cap(&self) -> usize {
        self.cap
    }

    pub(crate) fn submit<T: Send + 'static>(
        self: &Arc<Self>,
        job: Job<T>,
        place: Option<Place>,
    ) -> Ticket<T> {
        let cell = Arc::new(Cell::new());
        let slot: Arc<dyn Queued> = Arc::new(Slot {
            waiting: Mutex::new(Some(Waiting { job, place })),
            cell: Arc::clone(&cell),
        });
        lock(&self.state).queue.push_back(Arc::clone(&slot));
        self.schedule();
        Ticket::new(cell, Some(slot))
    }

    /// Returns the pool while this lane is running.
    pub(crate) fn pool(&self) -> Option<Arc<ThreadPool>> {
        lock(&self.state).pool.clone()
    }

    /// Stops the lane and hands its queued jobs and pool to the caller.
    pub(crate) fn stop(&self) -> (VecDeque<Arc<dyn Queued>>, Option<Arc<ThreadPool>>) {
        let mut state = lock(&self.state);
        (std::mem::take(&mut state.queue), state.pool.take())
    }

    fn schedule(self: &Arc<Self>) {
        while let Some((task, pool)) = self.next() {
            let lane = Arc::clone(self);
            pool.spawn(move || lane.start(task));
        }
    }

    /// On a job of this lane: waits until no other job of the lane is running.
    pub(crate) fn wait_for_other_jobs(&self) {
        let mut state = lock(&self.state);
        while state.active > 1 {
            state = self
                .ended
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn next(&self) -> Option<(Arc<dyn Queued>, Arc<ThreadPool>)> {
        let mut state = lock(&self.state);
        if state.active >= self.cap {
            return None;
        }
        let pool = state.pool.clone()?;
        let task = state.queue.pop_front()?;
        state.active += 1;
        Some((task, pool))
    }

    fn start(self: Arc<Self>, task: Arc<dyn Queued>) {
        let stopped = lock(&self.state).pool.is_none();
        if stopped {
            task.cancel();
        } else {
            task.run();
        }
        drop(task);
        lock(&self.state).active -= 1;
        self.ended.notify_all();
        self.schedule();
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    let text = payload.downcast_ref::<String>().cloned();
    text.or_else(|| {
        payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
    })
    .unwrap_or_else(|| "non-string panic payload".into())
}
