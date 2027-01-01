//! Test-only accessors of this module's types.

use super::*;

impl Instances {
    pub(crate) fn pose_visits(&self) -> usize {
        self.pose_visits
    }

    /// Makes the next view check every batch's cached bounds, as every view once did.
    pub(crate) fn recheck_bounds(&self) {
        self.bounds_current.store(None);
    }

    /// How many times `ready_for` has scanned the batches rather than reusing a passing scan.
    pub(crate) fn ready_scans(&self) -> usize {
        self.ready.scans()
    }

    /// The sum of every batch's history version, which rises with each change `ready_for` reads
    /// of the history.
    pub(crate) fn history_versions(&self) -> u64 {
        self.sum(&self.totals.history, InstanceBatch::history_version)
    }
}
