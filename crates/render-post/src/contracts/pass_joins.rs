//! Counts the render passes that could have continued the pass recorded before them.

use super::TypedOperation;

/// Follows the passes of one schedule in recording order.
#[derive(Default)]
pub(crate) struct PassJoins;

impl PassJoins {
    pub(crate) fn forget(&mut self) {}

    pub(crate) fn record(&mut self, _: &TypedOperation) {}
}
