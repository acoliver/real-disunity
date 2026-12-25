use super::FrameCamera;
use crate::frame::FrameUniform;
use crate::{CameraPose, SceneView, Viewport};
use std::time::Duration;
use worldrunner_render_plan::SceneCamera;

fn uniform(milliseconds: u32) -> FrameUniform {
    let view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -10_000, 1_700],
            target_millimeters: [0, 0, 1_700],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        Viewport {
            width: 16,
            height: 16,
        },
    )
    .unwrap();
    let mut frame = FrameUniform::new(&view, None).unwrap();
    frame.animation_time_milliseconds = milliseconds;
    frame
}

fn camera(milliseconds: u32, selected: Option<Duration>) -> FrameCamera {
    FrameCamera::of(&uniform(milliseconds), 0, selected)
}

#[test]
fn game_pass_camera_keeps_the_selected_nanoseconds() {
    let selected = Duration::new(37, 918_273_645);
    assert_eq!(camera(37_918, Some(selected)).animation_time, selected);
}

#[test]
fn no_selection_uses_the_uniform_milliseconds_without_float_conversion() {
    assert_eq!(camera(0, None).animation_time, Duration::ZERO);
    assert_eq!(
        camera(6666, None).animation_time,
        Duration::from_millis(6666)
    );
}
