use crate::lane::Queued;
use std::sync::{Arc, Condvar, Mutex};

/// The panic or cancellation outcome of an asynchronous job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobError {
    Panicked(String),
    Cancelled,
}

/// The result of a job, including its panic or cancellation outcome.
pub type Outcome<T> = Result<T, JobError>;

pub(crate) struct Cell<T> {
    pub(crate) result: Mutex<Option<Outcome<T>>>,
    ready: Condvar,
}
impl<T> Cell<T> {
    pub(crate) fn new() -> Self {
        Self {
            result: Mutex::new(None),
            ready: Condvar::new(),
        }
    }
    pub(crate) fn finish(&self, result: Outcome<T>) {
        let mut slot = self
            .result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = Some(result);
        self.ready.notify_all();
    }
}

/// A result handle. Dropping it does not cancel its job.
pub struct Ticket<T> {
    pub(crate) cell: Arc<Cell<T>>,
    queued: Option<Arc<dyn Queued>>,
}
impl<T> Ticket<T> {
    pub(crate) fn new(cell: Arc<Cell<T>>, queued: Option<Arc<dyn Queued>>) -> Self {
        Self { cell, queued }
    }
    /// Returns the result if the job has already finished.
    pub fn try_take(self) -> Result<Outcome<T>, Self> {
        let mut slot = self
            .cell
            .result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(result) = slot.take() else {
            drop(slot);
            return Err(self);
        };
        Ok(result)
    }
    /// Waits for this job to finish.
    ///
    /// Waiting on a worker can deadlock when the awaited job needs that worker.
    pub fn wait(self) -> Outcome<T> {
        let mut slot = self
            .cell
            .result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while slot.is_none() {
            slot = self
                .cell
                .ready
                .wait(slot)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        slot.take().unwrap_or(Err(JobError::Cancelled))
    }
    /// Cancels this job if it has not started.
    pub fn cancel(&self) -> bool {
        self.queued.as_ref().is_some_and(|job| job.cancel())
    }
}
