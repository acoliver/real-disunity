//! What crosses between main and the render thread for one frame.
//!
//! Main builds a [`FramePacket`] per update from the values it owns; the render thread applies
//! it to its own `RenderHost`, draws, and answers with a [`FrameResult`]. Both are `Send`, which
//! the assertions at the bottom keep true.

use crate::clock::RenderClock;
use crate::renderer::FrameOutput;
use crate::retained::offscreen_slot::Settlement;
use crate::retained::render_host::{MainEffect, StagedInputs};
use crate::{RetainedFrameStatistics, ViewerError};
use worldrunner_render_gpu::flight::CompletionTicket;
use worldrunner_render_program::offscreen::PendingOffscreen;

/// What main hands the render thread for one update.
pub(crate) struct FramePacket {
    /// The main-owned values the renderer reads, as `stage_render` writes them.
    pub(crate) staged: StagedInputs,
    /// The player's offscreen work main took from its slot, with the settlement of its receipt.
    /// Dropping the packet unsent settles the receipt as cancelled.
    pub(crate) offscreen: Option<(PendingOffscreen, Settlement<CompletionTicket>)>,
    pub(crate) clock: RenderClock,
}

/// What the render thread tells main about one frame.
pub(crate) struct FrameResult {
    /// The frame's output, `None` when the frame was not drawn, or why it failed.
    pub(crate) output: Result<Option<FrameOutput>, ViewerError>,
    /// The number of the frame that was submitted, when one was.
    pub(crate) submitted_frame: Option<u64>,
    pub(crate) statistics: Option<RetainedFrameStatistics>,
    /// Effects on main-owned state, in the order they happened.
    pub(crate) effects: Vec<MainEffect>,
    pub(crate) surface_recreated: bool,
}

const fn assert_send<T: Send>() {}
const _: () = {
    assert_send::<FramePacket>();
    assert_send::<FrameResult>();
};
