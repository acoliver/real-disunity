//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl PageState {
    pub(super) fn inspect_slot(&self) {
        self.slot_inspections.set(self.slot_inspections.get() + 1);
    }

    pub(crate) fn take_slot_inspections(&self) -> usize {
        self.slot_inspections.replace(0)
    }

    pub fn frames_in_flight(&self) -> usize {
        let completed = self.authority.completed_serial();
        self.frames
            .iter()
            .filter(|&&serial| serial > completed)
            .count()
    }
}
