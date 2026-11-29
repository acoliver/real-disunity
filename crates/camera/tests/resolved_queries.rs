use glam::{DVec3, Vec2, Vec3};
use worldrunner_camera::{
    CameraLens, CameraPose, CameraState, ResolvedView, ScreenRay, ViewConvention, ViewError,
    ViewHandedness, Viewport, resolve,
};

const CONVENTIONS: [ViewHandedness; 2] = [
    ViewHandedness::RightHanded,
    ViewHandedness::DirectXLeftHanded,
];
const EYE: DVec3 = DVec3::new(0.0, 10.0, 10.0);

fn perspective() -> CameraLens {
    CameraLens::Perspective {
        vertical_fov_radians: std::f64::consts::FRAC_PI_2,
        near_meters: 1.0,
        far_meters: 200.0,
    }
}

fn orthographic() -> CameraLens {
    CameraLens::Orthographic {
        half_height_meters: 2.0,
        near_meters: 0.0,
        far_meters: 200.0,
    }
}

/// Y-up camera at `EYE` looking at the origin, pitched 45 degrees down.
fn view(lens: CameraLens, handedness: ViewHandedness) -> ResolvedView {
    resolve(&CameraState {
        pose: CameraPose {
            eye_meters: EYE,
            forward: -EYE,
            up: DVec3::Y,
        },
        lens,
        viewport: Viewport {
            width: 200,
            height: 100,
        },
        convention: ViewConvention { handedness },
    })
    .unwrap()
}

fn each_view(check: impl Fn(&ResolvedView, CameraLens)) {
    for lens in [perspective(), orthographic()] {
        for handedness in CONVENTIONS {
            check(&view(lens, handedness), lens);
        }
    }
}

#[test]
fn look_at_point_projects_to_viewport_centre_in_front() {
    each_view(|view, _| {
        let projection = view.project(Vec3::ZERO).unwrap();
        assert!(projection.front);
        assert!(projection.screen.abs_diff_eq(Vec2::new(100.0, 50.0), 0.001));
        assert!((0.0..=1.0).contains(&projection.depth));
        let screen = view.world_to_screen(Vec3::ZERO).unwrap();
        assert_eq!(projection.screen, screen.truncate());
        assert!((projection.depth - screen.z).abs() <= f32::EPSILON);
    });
}

#[test]
fn points_behind_the_eye_are_not_front_and_stay_finite() {
    each_view(|view, _| {
        let behind = Vec3::new(1.0, 14.0, 14.0);
        let projection = view.project(behind).unwrap();
        assert!(!projection.front);
        assert!(projection.screen.is_finite() && projection.depth.is_finite());
    });
}

#[test]
fn behind_the_eye_keeps_the_side_of_the_view_axis() {
    for handedness in CONVENTIONS {
        let view = view(perspective(), handedness);
        let sideways = Vec3::new(3.0, 0.0, 0.0);
        let front = view.project(sideways).unwrap();
        let behind = view.project(sideways + Vec3::new(0.0, 14.0, 14.0)).unwrap();
        assert!(front.front && !behind.front);
        assert_eq!(front.screen.x > 100.0, behind.screen.x > 100.0);
    }
}

#[test]
fn point_beside_the_frustum_is_front_and_off_screen() {
    each_view(|view, _| {
        for point in [Vec3::new(50.0, 0.0, 0.0), Vec3::new(-50.0, 0.0, 0.0)] {
            let projection = view.project(point).unwrap();
            assert!(projection.front);
            assert!(projection.screen.x < 0.0 || projection.screen.x > 200.0);
            assert!(!view.contains_point(point));
        }
    });
}

#[test]
fn project_rejects_invalid_points() {
    let view = view(perspective(), ViewHandedness::RightHanded);
    assert_eq!(
        view.project(Vec3::new(f32::NAN, 0.0, 0.0)),
        Err(ViewError::InvalidWorldPoint)
    );
    // The plane through the eye perpendicular to forward has no finite perspective image.
    assert_eq!(view.project(EYE.as_vec3()), Err(ViewError::PointAtInfinity));
}

fn flat(height: f32) -> impl Fn(f32, f32) -> Option<f32> {
    move |_, _| Some(height)
}

#[test]
fn flat_ground_hit_matches_plane_intersection() {
    each_view(|view, _| {
        for pixel in [Vec2::new(100.0, 50.0), Vec2::new(130.0, 70.0)] {
            let ray = view.screen_ray(pixel).unwrap();
            let expected = ray
                .intersect_plane(Vec3::new(0.0, 2.0, 0.0), Vec3::Y)
                .unwrap();
            let hit = ray.pick_heightfield(200.0, 1.0, flat(2.0)).unwrap();
            assert!(hit.abs_diff_eq(expected, 0.001), "{hit:?} != {expected:?}");
        }
    });
}

#[test]
fn sloped_ground_hit_matches_plane_intersection() {
    each_view(|view, _| {
        let ray = view.screen_ray(Vec2::new(120.0, 60.0)).unwrap();
        let expected = ray.intersect_plane(Vec3::ZERO, Vec3::new(-0.5, 1.0, 0.0));
        let hit = ray
            .pick_heightfield(200.0, 1.0, |x, _| Some(0.5 * x))
            .unwrap();
        assert!(hit.abs_diff_eq(expected.unwrap(), 0.001));
    });
}

#[test]
fn ray_looking_up_misses() {
    let ray = ScreenRay {
        origin_meters: Vec3::new(0.0, 5.0, 0.0),
        direction: Vec3::Y,
    };
    assert_eq!(ray.pick_heightfield(100.0, 1.0, flat(0.0)), None);
    let up_camera = resolve(&CameraState {
        pose: CameraPose {
            eye_meters: EYE,
            forward: DVec3::new(0.0, 1.0, -1.0),
            up: DVec3::Y,
        },
        lens: perspective(),
        viewport: Viewport {
            width: 200,
            height: 100,
        },
        convention: ViewConvention {
            handedness: ViewHandedness::RightHanded,
        },
    })
    .unwrap();
    let ray = up_camera.screen_ray(Vec2::new(100.0, 50.0)).unwrap();
    assert_eq!(ray.pick_heightfield(200.0, 1.0, flat(0.0)), None);
}

fn descending_ray() -> ScreenRay {
    ScreenRay {
        origin_meters: Vec3::new(0.0, 10.0, 0.0),
        direction: Vec3::new(1.0, -1.0, 0.0).normalize(),
    }
}

#[test]
fn field_resumes_after_a_hole_and_is_hit_there() {
    let hole = |x: f32, _: f32| (!(4.0..8.0).contains(&x)).then_some(0.0);
    let hit = descending_ray().pick_heightfield(100.0, 1.0, hole).unwrap();
    assert!(hit.abs_diff_eq(Vec3::new(10.0, 0.0, 0.0), 0.001), "{hit:?}");
}

#[test]
fn never_brackets_across_a_hole() {
    // The ray reaches the ground at x = 6, inside the hole; every later sample is already
    // below the field with a None before it, so no crossing can be located.
    let hole = |x: f32, _: f32| (!(5.0..8.0).contains(&x)).then_some(0.0);
    let ray = ScreenRay {
        origin_meters: Vec3::new(0.0, 6.0, 0.0),
        direction: Vec3::new(1.0, -1.0, 0.0).normalize(),
    };
    assert_eq!(ray.pick_heightfield(100.0, 1.0, hole), None);
    let ends = |x: f32, _: f32| (x < 9.5).then_some(0.0);
    assert_eq!(descending_ray().pick_heightfield(100.0, 1.0, ends), None);
}

#[test]
fn step_larger_than_the_feature_locates_the_crossing_in_the_bracket() {
    // Surface y = 0.1 x meets the ray at x = 10 / 1.1.
    let expected = Vec3::new(10.0 / 1.1, 10.0 / 11.0, 0.0);
    for step in [0.5, 7.0, 50.0] {
        let hit = descending_ray()
            .pick_heightfield(200.0, step, |x, _| Some(0.1 * x))
            .unwrap();
        // The bracket is halved 16 times, so the error is below step / 65536 along the ray.
        assert!(hit.abs_diff_eq(expected, step / 30_000.0 + 1e-4), "{hit:?}");
    }
}

#[test]
fn crossing_after_the_last_sample_is_not_found() {
    assert_eq!(descending_ray().pick_heightfield(5.0, 1.0, flat(0.0)), None);
    // The final sample is clamped to the maximum distance, not skipped.
    let hit = descending_ray().pick_heightfield(14.2, 10.0, flat(0.0));
    assert!(hit.is_some());
}

#[test]
fn ray_starting_below_the_ground_has_no_pick() {
    let ray = ScreenRay {
        origin_meters: Vec3::new(0.0, -1.0, 0.0),
        direction: Vec3::Y,
    };
    assert_eq!(ray.pick_heightfield(100.0, 1.0, flat(0.0)), None);
    let on_surface = ScreenRay {
        origin_meters: Vec3::ZERO,
        direction: Vec3::NEG_Y,
    };
    assert_eq!(on_surface.pick_heightfield(100.0, 1.0, flat(0.0)), None);
}

#[test]
fn invalid_inputs_have_no_pick() {
    let ray = descending_ray();
    for (max, step) in [
        (100.0, 0.0),
        (100.0, -1.0),
        (100.0, f32::NAN),
        (100.0, f32::INFINITY),
        (f32::NAN, 1.0),
        (f32::INFINITY, 1.0),
        (-1.0, 1.0),
    ] {
        assert_eq!(ray.pick_heightfield(max, step, flat(0.0)), None);
    }
    let nan_ray = ScreenRay {
        origin_meters: Vec3::new(f32::NAN, 1.0, 0.0),
        direction: Vec3::NEG_Y,
    };
    assert_eq!(nan_ray.pick_heightfield(100.0, 1.0, flat(0.0)), None);
}
