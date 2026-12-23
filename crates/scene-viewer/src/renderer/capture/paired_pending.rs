use crate::TemporalHistoryReset;
use worldrunner_render_scene::{Viewport, draw::SceneStatistics};

mod selection;

/// Independent expectations frozen before redraw. Do not derive them from capture events.
#[derive(Clone)]
pub(crate) struct ExpectedPending {
    pub(crate) id: u64,
    pub(crate) generation: u64,
    pub(crate) frame: u64,
    pub(crate) time: std::time::Duration,
    pub(crate) scene: SceneStatistics,
    pub(crate) history: TemporalHistoryReset,
    pub(crate) viewport: Viewport,
}
