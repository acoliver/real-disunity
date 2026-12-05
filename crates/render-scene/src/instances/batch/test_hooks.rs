//! Test-only accessors of this module's types.

use super::*;

impl InstanceBatch {
    pub(crate) fn visible_ranges(&self) -> Vec<Range<u32>> {
        ranges(
            self.placements
                .iter()
                .enumerate()
                .filter(|(_, placement)| placement.is_some_and(|(_, visible)| visible))
                .map(|(position, _)| position),
        )
    }

    pub(crate) fn pending_ranges(&self) -> Vec<Range<u32>> {
        self.pending_ranges_for(Publications::current().as_ref())
    }

    pub(crate) fn dirty_count(&self) -> usize {
        self.dirty.len()
    }
}

impl InstanceBatch {
    pub fn has_pending(&self) -> bool {
        let current = Publications::current();
        if current.as_ref().is_some_and(|current| {
            self.encoded.as_ref().is_some_and(|(encoded, edits)| {
                encoded.same_transaction(current)
                    && *edits == self.edits
                    && current.status() == TransactionStatus::Preparing
            })
        }) {
            return false;
        }
        !self.buffer_valid.get()
            || (self.previous.is_some() && self.history.has_pending())
            || self
                .dirty
                .iter()
                .any(|position| self.slot_pending(*position, current.as_ref()))
    }

    pub fn commit(&mut self, ranges: &[Range<u32>]) {
        let mut uploaded = self.uploaded.borrow_mut();
        uploaded.resize(self.bytes.len(), 0);
        for range in ranges {
            let bytes = byte_range(range);
            uploaded[bytes.clone()].copy_from_slice(&self.bytes[bytes]);
        }
        if let Some(stream) = &self.skin {
            *stream.uploaded.borrow_mut() = stream.bytes.clone();
        }
        self.dirty.clear();
        self.buffer_valid.set(true);
    }
}
