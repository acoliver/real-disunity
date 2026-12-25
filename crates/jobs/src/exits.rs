//! Counts the threads of one pool, so shutdown can wait for them to leave.

use crate::lane::lock;
use std::sync::{
    Arc, Condvar, Mutex, PoisonError,
    atomic::{AtomicUsize, Ordering},
};

thread_local! {
    static POOL: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Whether the current thread belongs to any worldrunner job pool.
pub fn on_worker_thread() -> bool {
    POOL.get().is_some()
}

pub(crate) struct Exits {
    id: usize,
    live: Mutex<usize>,
    changed: Condvar,
}

struct Exit(Arc<Exits>);
impl Drop for Exit {
    fn drop(&mut self) {
        POOL.set(None);
        *lock(&self.0.live) -= 1;
        self.0.changed.notify_all();
    }
}

impl Exits {
    pub(crate) fn new() -> Arc<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Arc::new(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            live: Mutex::new(0),
            changed: Condvar::new(),
        })
    }

    /// Counts a thread that is about to start and returns the body it must run.
    pub(crate) fn enter<F: FnOnce() + Send + 'static>(
        self: &Arc<Self>,
        body: F,
    ) -> impl FnOnce() + Send + use<F> {
        *lock(&self.live) += 1;
        let exit = Exit(Arc::clone(self));
        move || {
            POOL.set(Some(exit.0.id));
            body();
            drop(exit);
        }
    }

    /// Whether the current thread belongs to this pool.
    pub(crate) fn is_current(&self) -> bool {
        POOL.get() == Some(self.id)
    }

    /// Waits until every thread has left. Never returns on a thread of this pool.
    pub(crate) fn wait(&self) {
        let mut live = lock(&self.live);
        while *live > 0 {
            live = self
                .changed
                .wait(live)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}
