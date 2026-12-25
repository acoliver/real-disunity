//! A screen-only refresh: UI, lights, the shadow switch and the presented camera.
//!
//! While the retained driver shows the game's own screen it needs those four
//! from the current world, not a presentation export. This refresh stores them
//! where `ui_presentation`, `presentation_lights` and
//! `presentation_render_shadows` read, and returns the camera header so the
//! driver can follow the view without reading a plan.

use crate::{DisunityHost, HostError, native};
use worldrunner_camera::CameraState;

type Refresh = unsafe extern "C" fn(
    u64,
    u32,
    u32,
    u64,
    *mut native::DisunityPresentation,
) -> native::DisunityResult;

impl DisunityHost {
    /// Refreshes the UI, lights, shadow switch and presented camera for the
    /// viewport, and returns the presented camera, or `None` when no camera
    /// draws to the screen. Fails before the first full extraction has stored
    /// a world picture.
    pub fn refresh_presentation_screen(
        &mut self,
        viewport: [u32; 2],
        glyph_floor: u64,
    ) -> Result<Option<CameraState>, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let refresh: Refresh = crate::ffi::presentation_camera::disunity_presentation_screen;
        let mut header = native::DisunityPresentation::default();
        // SAFETY: header is writable for one presentation record; remaining arguments are scalar.
        self.check(unsafe { refresh(world, viewport[0], viewport[1], glyph_floor, &mut header) })?;
        (header.present == 1)
            .then(|| crate::presentation::camera_state(header))
            .transpose()
    }
}
