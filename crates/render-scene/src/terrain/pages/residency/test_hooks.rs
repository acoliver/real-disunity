//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl ResidentPages {
    pub fn frames_in_flight(&self) -> usize {
        self.storage().state.read().frames_in_flight()
    }
}
