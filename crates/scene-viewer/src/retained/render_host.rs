//! The host state the renderer reads or writes while it draws a frame.
//!
//! `RenderHost` is `Send`, so the renderer can later draw on a thread of its own. Everything the
//! driver update mutates stays in [`super::RetainedHost`]; a value both sides need has a main-side
//! original and a copy that [`super::RetainedHost::stage_render`] writes here once per update.

use super::{OffscreenSlot, RetainedEvent, RetainedFrameStatistics};
use crate::FirstPresentedDrawableOutcome;
use std::collections::VecDeque;
use worldrunner_render_gpu::flight::CompletionTicket;
use worldrunner_render_plan::world_procedural::WorldProceduralFrame;
use worldrunner_render_program::offscreen::PendingOffscreen;

/// First-drawable outcomes the renderer produced, in order, until main delivers them as
/// [`RetainedEvent::FirstPresentedDrawable`]. Holding the outcomes rather than the events keeps
/// the queue `Send`, which `RetainedEvent` is not.
#[derive(Default)]
pub(crate) struct DrawableEvents(VecDeque<(u64, FirstPresentedDrawableOutcome)>);

impl DrawableEvents {
    pub(crate) fn push(&mut self, generation: u64, outcome: FirstPresentedDrawableOutcome) {
        self.0.push_back((generation, outcome));
    }

    pub(crate) fn contains_generation(&self, generation: u64) -> bool {
        self.0.iter().any(|(queued, _)| *queued == generation)
    }

    pub(crate) fn pop_front(&mut self) -> Option<RetainedEvent> {
        self.0.pop_front().map(
            |(generation, outcome)| RetainedEvent::FirstPresentedDrawable {
                generation,
                outcome,
            },
        )
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub(crate) struct RenderHost {
    pub(crate) gpu_timing: super::timing::GpuTimings,
    pub(crate) light_diagnostics: super::light_diagnostics::LightDiagnosticsState,
    pub(crate) statistics: Option<RetainedFrameStatistics>,
    pub(crate) first_drawable_generation: Option<u64>,
    pub(crate) first_drawable_events: DrawableEvents,
    pub(crate) capture_pool: u64,
    /// The player's queued offscreen work and its observable submission receipt.
    pub(crate) offscreen: OffscreenSlot<PendingOffscreen, CompletionTicket>,
    /// The game's screen the viewer shows in place of the stock scene, if the player offers one.
    pub(crate) game_screen: Option<crate::GameScreen>,
    pub(crate) world_procedural: Option<std::sync::Arc<WorldProceduralFrame>>,
    /// The texture the player's runs of UI draws were drawn into, which the overlay shows.
    pub(crate) ui_layers: Option<wgpu::Texture>,
    /// The render textures of the player the UI draws read, which the overlay binds.
    pub(crate) ui_targets: Vec<worldrunner_render_scene::simulation::UiTarget>,
    /// Staged copy of `ViewerOptions::gpu_timing`, which main owns.
    pub(crate) gpu_timing_requested: bool,
}

impl RenderHost {
    pub(super) fn new(capture_pool: u64, gpu_timing_requested: bool) -> Self {
        Self {
            gpu_timing: super::timing::GpuTimings::new(gpu_timing_requested),
            light_diagnostics: super::light_diagnostics::LightDiagnosticsState::default(),
            statistics: None,
            first_drawable_generation: None,
            first_drawable_events: DrawableEvents::default(),
            capture_pool,
            offscreen: OffscreenSlot::default(),
            game_screen: None,
            world_procedural: None,
            ui_layers: None,
            ui_targets: Vec::new(),
            gpu_timing_requested,
        }
    }
}

impl super::RetainedHost {
    /// Writes the main-owned values the renderer reads into `render`, once per update, before the
    /// renderer takes the frame. This is the single point that becomes the frame packet.
    pub(crate) fn stage_render(&mut self) {
        self.render.gpu_timing_requested = self.options.gpu_timing;
    }
}

/// Fails to compile unless the render host may move to the renderer's thread.
const fn assert_send<T: Send>() {}
const _: () = assert_send::<RenderHost>();
