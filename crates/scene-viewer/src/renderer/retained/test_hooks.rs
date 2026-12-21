//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Renderer {
    pub(crate) fn stock_plan_statistics(
        &self,
    ) -> worldrunner_render_scene::compositor::StockPlanStatistics {
        self.presentation.scheduler.stock_plan_statistics()
    }

    /// Holds or releases delivery of ordinary capture readbacks that have already finished.
    #[cfg(feature = "test-support")]
    pub(crate) fn hold_capture_readback(&mut self, held: bool) {
        self.streaming.captures.readback_held = held;
    }
}
