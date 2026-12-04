//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl MeshBuilds {
    /// Blocks until every requested build finished or the worker stopped.
    pub fn wait_idle(&self) {
        let Some(worker) = &self.worker else {
            return;
        };
        let mut queue = worker.shared.lock();
        while !(queue.closed || queue.pending.is_empty() && queue.active.is_none()) {
            queue = worker
                .shared
                .wake
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Builds that are queued or in progress.
    pub fn outstanding(&self) -> usize {
        self.worker.as_ref().map_or(0, |worker| {
            let queue = worker.shared.lock();
            queue.pending.len() + usize::from(queue.active.is_some())
        })
    }

    pub(crate) fn finished_count(&self) -> usize {
        self.finished.len()
    }

    /// The most chunks queued at once.
    pub fn limit(&self) -> usize {
        self.limit
    }
}

/// Makes frames on this thread wait for the builds their selection asks for, so a chunk selected
/// in a frame uploads in that frame. Returns the previous setting. Tests inside this crate wait
/// by default; production frames never do.
pub(crate) fn await_builds(enabled: bool) -> bool {
    AWAIT_BUILDS.replace(enabled)
}

pub(crate) fn awaiting_builds() -> bool {
    AWAIT_BUILDS.get()
}
