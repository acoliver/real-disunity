//! The scene view and matrix a prepared frame carries.
use super::*;

#[test]
fn game_camera_keeps_the_jittered_raster_view_and_its_clip_ranges() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = reduced_temporal_renderer(&context);
    let source_view = SceneView::new(
        CameraPose {
            eye_millimeters: [2_500, -10_000, 1_700],
            target_millimeters: [0, 0, 1_700],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        Viewport {
            width: 64,
            height: 48,
        },
    )
    .unwrap();
    let renderer = renderer.renderer_mut();
    // The first sample has zero horizontal offset. Exercise both axes on the second.
    let _ = submit(&context, renderer, 0);
    let input = FrameUniform::unlit(&source_view);
    let prepared = renderer.prepare_uniform(input).unwrap();
    let camera = FrameCamera::of(&prepared, 0, None);
    let raster = camera.scene_view.resolved_view();
    let [x, y] = temporal(&prepared).jitter_pixels;
    assert!(x != 0.0 && y != 0.0);
    let shift = Mat4::from_translation(glam::Vec3::new(2.0 * x / 43.0, -2.0 * y / 32.0, 0.0));
    let original = source_view.resolved_view();
    assert_eq!(camera.raster_viewport, [43, 32]);
    assert_eq!(
        camera.scene_view.viewport(),
        Viewport {
            width: 43,
            height: 32
        }
    );
    assert_eq!(camera.unjittered_view_projection, input.view_projection);
    assert_eq!(camera.view_projection, prepared.view_projection);
    assert_eq!(
        raster.view_projection_matrix(),
        shift * input.view_projection
    );
    assert_eq!(raster.view_projection_matrix(), camera.view_projection);
    assert_eq!(raster.reconstruction_view_matrix(), camera.view);
    assert_eq!(
        raster.reconstruction_projection_matrix(),
        shift * original.reconstruction_projection_matrix()
    );
    assert_eq!(
        raster.projection_matrix(),
        shift * original.projection_matrix()
    );
    assert_eq!(
        camera.scene_view.clip_distances_meters().map(f32::to_bits),
        source_view.clip_distances_meters().map(f32::to_bits)
    );
}

/// Callers may replace the frame's matrix after building it from a view.
#[test]
fn preparing_a_frame_keeps_a_matrix_the_caller_set() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = renderer(&context);
    let mut input = frame(0);
    input.view_projection =
        Mat4::from_translation(glam::Vec3::new(0.25, -0.5, 0.0)) * input.view_projection;
    let plain = renderer.prepare_uniform(input).unwrap();
    assert_eq!(plain.view_projection, input.view_projection);

    renderer.set_projection_jitter(Some(jitter())).unwrap();
    let jittered = renderer.prepare_uniform(input).unwrap();
    let [x, y] = jitter().clip_offset(0, SIZE);
    assert_eq!(jittered.selection_view_projection(), input.view_projection);
    assert_eq!(
        jittered.view_projection,
        Mat4::from_translation(glam::Vec3::new(x, y, 0.0)) * input.view_projection
    );
}
