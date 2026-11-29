//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl SceneGpu {
    /// Whether admitted offscreen operations are waiting for a frame.
    pub(crate) fn has_offscreen(&self) -> bool {
        self.player.offscreen.is_some()
    }
}
