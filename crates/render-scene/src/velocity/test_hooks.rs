//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

/// A velocity object source whose camera-facing previous basis uses the current camera, which
/// is how billboards and impostor cards behaved before the previous camera was tracked.
pub(crate) fn current_camera_object_source(source: &str) -> String {
    object_source(source).anchored(
        "velocity::current_camera_object_source",
        1,
        "scene_card_position(previous_frame.camera_time.xyz,",
        "scene_card_position(frame.camera_position.xyz,",
    )
}
