//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl ConfiguredFrameRenderer {
    /// Test harnesses that rasterise their own scene need the stock encoder and `prepare_uniform`,
    /// which the restricted public surface does not expose.
    pub(crate) fn renderer_mut(&mut self) -> &mut FrameRenderer {
        self.state.current_mut()
    }
}
