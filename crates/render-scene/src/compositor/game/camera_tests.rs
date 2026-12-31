use super::FrameCamera;
use crate::frame::FrameUniform;
use crate::{CameraPose, SceneView, Viewport};
use std::time::Duration;
use worldrunner_camera::{ViewConvention, ViewHandedness};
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
    let mut frame = uniform(milliseconds);
    frame.selected_animation_time = selected;
    FrameCamera::of(&frame, 0)
}

#[test]
fn unlit_camera_snapshot_preserves_the_resolved_scene_view() {
    let first_view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -10_000, 1_700],
            target_millimeters: [0, 0, 1_700],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 125,
            far_plane_millimeters: 80_000,
        },
        Viewport {
            width: 48,
            height: 32,
        },
    )
    .unwrap();
    let second_view = SceneView::new(
        CameraPose {
            eye_millimeters: [2_500, -8_000, 2_100],
            target_millimeters: [0, 0, 1_700],
        },
        SceneCamera {
            vertical_fov_millidegrees: 45_000,
            near_plane_millimeters: 300,
            far_plane_millimeters: 140_000,
        },
        Viewport {
            width: 48,
            height: 32,
        },
    )
    .unwrap();
    let first_uniform = FrameUniform::unlit(&first_view);
    let second_uniform = FrameUniform::unlit(&second_view);
    let first = FrameCamera::of(&first_uniform, 0);
    let second = FrameCamera::of(&second_uniform, 1);
    assert_eq!(first.scene_view, first_view);
    assert_eq!(first.view_projection, first_view.view_projection_matrix());
    assert_eq!(
        first.view,
        first_view.resolved_view().reconstruction_view_matrix()
    );
    assert_eq!(
        first.scene_view.clip_distances_meters().map(f32::to_bits),
        [0.125, 80.0].map(f32::to_bits)
    );
    assert_eq!(second.scene_view, second_view);
    assert_eq!(second.view_projection, second_view.view_projection_matrix());
    assert_eq!(
        second.scene_view.clip_distances_meters().map(f32::to_bits),
        [0.3, 140.0].map(f32::to_bits)
    );
    assert_ne!(first.scene_view, second.scene_view);
    assert_ne!(first.view_projection, second.view_projection);
}

#[test]
fn left_handed_lens_is_retained_in_the_game_pass_snapshot() {
    let view = SceneView::with_convention(
        CameraPose {
            eye_millimeters: [0, -10_000, 1_700],
            target_millimeters: [0, 0, 1_700],
        },
        SceneCamera {
            vertical_fov_millidegrees: 52_000,
            near_plane_millimeters: 200,
            far_plane_millimeters: 90_000,
        },
        Viewport {
            width: 48,
            height: 32,
        },
        ViewConvention {
            handedness: ViewHandedness::DirectXLeftHanded,
        },
    )
    .unwrap();
    let frame = FrameUniform::unlit(&view);
    let camera = FrameCamera::of(&frame, 0);
    assert_eq!(camera.scene_view, view);
    assert_eq!(
        camera.scene_view.view_projection_matrix(),
        camera.view_projection
    );
    assert_eq!(
        camera.view,
        view.resolved_view().reconstruction_view_matrix()
    );
    assert_eq!(
        camera.scene_view.clip_distances_meters().map(f32::to_bits),
        [0.2, 90.0].map(f32::to_bits)
    );
    assert_eq!(camera.front_face, crate::wgpu::FrontFace::Cw);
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
