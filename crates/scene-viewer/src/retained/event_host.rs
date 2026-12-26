use worldrunner_render_plan::{RenderScene, SceneCamera, SceneEffects};
use worldrunner_render_scene::CameraPose;

use super::{CursorError, CursorGrabMode, RetainedHost, WindowControlError};

/// Event-time CPU controls. Scene edits and frame scheduling remain in `update`.
/// Cursor operations apply immediately and return platform errors without fallback.
pub struct RetainedEventHost<'a> {
    pub(super) host: &'a mut RetainedHost,
}

#[cfg(feature = "test-support")]
impl<'a> RetainedEventHost<'a> {
    /// Builds an event host over a viewer, for tests that deliver events themselves.
    pub fn new(host: &'a mut RetainedHost) -> Self {
        Self { host }
    }
}

impl RetainedEventHost<'_> {
    /// Takes the capture record associated with `id` during its capture event.
    pub fn take_capture_record(&mut self, id: u64) -> Option<Box<dyn std::any::Any + Send>> {
        if self.host.capture_record.as_ref()?.0 != id {
            return None;
        }
        self.host.capture_record.take().map(|(_, record)| record)
    }

    /// Returns the published retained camera and the CPU scene's effects. During
    /// `SettingsRefused`, these are the view and effects left in place after rollback.
    /// Outside that event the CPU scene can include queued edits.
    pub fn retained_camera_and_effects(&self) -> (CameraPose, SceneCamera, Option<&SceneEffects>) {
        if let Some(refused) = &self.host.refusal_shown {
            return (refused.pose, refused.lens, refused.effects.as_ref());
        }
        let (pose, lens, _) = self.host.published.camera;
        let effects = self.host.scene.as_ref().and_then(RenderScene::effects);
        (pose, lens, effects)
    }

    /// The generation of the latest frame published, which a frame drawn
    /// before an accepted update still shows.
    pub fn published_generation(&self) -> u64 {
        self.host.published_generation()
    }

    pub fn request_exit(&mut self) {
        self.host.request_exit();
    }

    /// Requests native focus immediately, including during presentation pauses.
    /// Uses the same errors and OS focus events as `RetainedHost::focus_window`.
    pub fn focus_window(&mut self) -> Result<(), WindowControlError> {
        self.host.focus_window()
    }

    pub fn set_cursor_grab(&mut self, mode: CursorGrabMode) -> Result<(), CursorError> {
        self.host.set_cursor_grab(mode)
    }

    pub fn set_cursor_visible(&mut self, visible: bool) -> Result<(), CursorError> {
        self.host.set_cursor_visible(visible)
    }

    /// Same request and errors as `RetainedHost::set_window_mode`, for key bindings
    /// such as Alt+Enter that act at event time.
    pub fn set_window_mode(&mut self, mode: crate::WindowMode) -> Result<(), WindowControlError> {
        self.host.set_window_mode(mode)
    }

    pub fn display(&self) -> Result<Option<crate::DisplayInfo>, WindowControlError> {
        self.host.display()
    }
}
