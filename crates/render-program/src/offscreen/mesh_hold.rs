//! Which revision of a mesh buffer the GPU has, and which revisions unsubmitted packets still carry.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    on_gpu: u64,
    held: BTreeMap<u64, usize>,
}

#[derive(Clone, Default)]
pub(crate) struct Record(Arc<Mutex<State>>);

pub(crate) struct Hold {
    record: Record,
    revision: u64,
}

impl Record {
    #[cfg(feature = "unity")]
    pub(crate) fn hold(&self, revision: u64) -> Hold {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *state.held.entry(revision).or_default() += 1;
        Hold {
            record: self.clone(),
            revision,
        }
    }

    /// A packet that holds an older revision may still be submitted, which would put its bytes
    /// back. Until it is submitted or dropped, every build repeats the newest write.
    #[cfg(feature = "unity")]
    pub(crate) fn needs_write(&self, newest: u64) -> bool {
        let state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.on_gpu != newest || state.held.keys().any(|revision| *revision < newest)
    }

    fn submitted(&self, revision: u64) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .on_gpu = revision;
    }
}

impl Hold {
    pub(crate) fn submit(self) {
        self.record.submitted(self.revision);
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut state = self
            .record
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = state.held.get_mut(&self.revision) {
            *count -= 1;
            if *count == 0 {
                state.held.remove(&self.revision);
            }
        }
    }
}
