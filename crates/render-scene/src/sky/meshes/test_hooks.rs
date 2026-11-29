//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Meshes {
    /// The bodies `draw_geometry` records.
    pub(crate) fn draw_count(&self) -> usize {
        self.draws.len()
    }
}

/// How a test has `draw_geometry` record the bodies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Recorder {
    #[default]
    Live,
    Nothing,
}
