use super::*;

#[test]
fn scene_adapters_share_raster_inverse_and_canonical_landmarks() {
    let pose = CameraPose {
        eye_millimeters: [3000, -10_000, 2000],
        target_millimeters: [3000, 0, 2000],
    };
    let viewport = Viewport {
        width: 200,
        height: 100,
    };
    let views = [
        SceneView::new(pose, camera(), viewport).unwrap(),
        SceneView::orthographic(
            pose,
            super::super::OrthographicLens {
                vertical_half_extent_meters: 2.0,
                near_meters: 0.0,
                far_meters: 20.0,
            },
            [0.0, 0.0, 1.0],
            viewport,
        )
        .unwrap(),
    ];
    for view in views {
        let resolved = view.resolved_view();
        assert_eq!(
            view.view_projection_matrix(),
            resolved.view_projection_matrix()
        );
        assert_eq!(view.projection_matrix(), resolved.projection_matrix());
        assert_eq!(view.view_matrix(), resolved.view_matrix());
        assert_eq!(view.eye_meters(), resolved.eye_meters());
        let point = Vec3::new(4.0, 0.0, 3.0);
        let screen = resolved.world_to_screen(point).unwrap();
        assert!(screen.x > 100.0 && screen.y < 50.0);
        assert!(
            resolved
                .screen_to_world(screen)
                .unwrap()
                .abs_diff_eq(point, 0.001)
        );
    }
}
