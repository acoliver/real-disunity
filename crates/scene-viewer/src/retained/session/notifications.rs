//! What main tells the driver about a finished frame and about outcomes it holds.

use super::Session;
use crate::{RetainedEvent, RetainedHost, ViewerError, renderer::FrameOutput};
use worldrunner_render_plan::{RenderScene, SceneCamera, SceneEffects};
use worldrunner_render_scene::CameraPose;

/// Settings the renderer refused, with the view and effects its rollback left in place. Kept
/// together because main can accept newer edits before the driver hears of the refusal.
pub(crate) struct RefusedSettings {
    pub(crate) generation: u64,
    pub(crate) pose: CameraPose,
    pub(crate) lens: SceneCamera,
    pub(crate) effects: Option<SceneEffects>,
}

impl RefusedSettings {
    /// Reads the view from `host`, whose rollback has just been applied.
    pub(crate) fn of(host: &RetainedHost, generation: u64) -> Self {
        let (pose, lens, _) = host.published.camera;
        Self {
            generation,
            pose,
            lens,
            effects: host.scene.as_ref().and_then(RenderScene::effects).cloned(),
        }
    }
}

impl Session<'_> {
    pub(super) fn frame_refused(&mut self, refused: Option<(u64, u64)>) -> Result<(), ViewerError> {
        if let Some((required, available)) = refused
            && !self.refused_frames
        {
            self.notify(&RetainedEvent::FrameRefused {
                required,
                available,
            })
            .map_err(ViewerError::Driver)?;
            self.refused_frames = true;
        }
        Ok(())
    }

    pub(super) fn frame_output(
        &mut self,
        result: Result<Option<FrameOutput>, ViewerError>,
    ) -> Result<Option<FrameOutput>, ViewerError> {
        match (self.host.refused_settings.take(), result) {
            (Some(refused), Err(error)) => {
                let Some((required, available)) = error.capacity_refusal() else {
                    return Err(error);
                };
                // No frame was submitted. Let the next tick offer a replacement rather than
                // retrying the discarded update or counting the previous image as new.
                self.pending = false;
                crate::cpu_profile::CpuProfile::abandon_update();
                let generation = refused.generation;
                self.host.refusal_shown = Some(refused);
                let delivered = self.notify(&RetainedEvent::SettingsRefused {
                    generation,
                    required,
                    available,
                });
                self.host.refusal_shown = None;
                delivered.map_err(ViewerError::Driver)?;
                Ok(None)
            }
            (_, result) => result,
        }
    }

    /// Reports the refusals of frames that shutdown overtook. Nothing else finishes those frames.
    pub(super) fn overtaken_refusals(&mut self) {
        while let Some(frame) = self.host.finished_frames.pop_front() {
            if frame.refused.is_none() {
                continue;
            }
            self.host.refused_settings = frame.refused;
            if let Err(error) = self.frame_output(frame.drawn) {
                self.failure.get_or_insert(error.to_string());
            }
        }
    }

    fn take_notification(&mut self) -> Option<RetainedEvent> {
        let event = self
            .host
            .drawable_events
            .pop_front()
            .or_else(|| {
                self.host.capture_events.pop_front().map(|mut capture| {
                    self.host.capture_record = capture
                        .event
                        .record
                        .take()
                        .map(|record| (capture.event.id, record));
                    capture.into_event()
                })
            })
            .or_else(|| self.host.take_replacement_event());
        if let Some(RetainedEvent::FirstPresentedDrawable { generation, .. }) = &event
            && self.host.first_drawable_request == Some(*generation)
        {
            self.host.first_drawable_request = None;
        }
        event
    }

    /// Delivers the outcomes main holds. While a refused frame is unfinished they wait for it,
    /// since the driver hears of a refusal before the outcomes it caused.
    pub(in crate::retained) fn notifications(&mut self) -> Result<(), ViewerError> {
        let mut unfinished = self.host.finished_frames.iter();
        if unfinished.any(|frame| frame.refused.is_some()) {
            return Ok(());
        }
        while let Some(event) = self.take_notification() {
            let result = self.notify(&event);
            if matches!(event, RetainedEvent::Capture { .. }) {
                self.host.capture_counts.undelivered -= 1;
                self.host.capture_record = None;
            }
            if let Err(error) = result {
                if !self.closed {
                    return Err(ViewerError::Driver(error));
                }
                self.failure.get_or_insert(error);
            }
        }
        Ok(())
    }
}
