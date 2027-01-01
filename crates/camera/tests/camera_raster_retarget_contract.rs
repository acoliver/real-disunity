use glam::{DVec3, Vec2, Vec3};
use worldrunner_camera::{
    CameraLens, CameraPose, CameraState, ResolvedView, ViewConvention, ViewHandedness, Viewport,
    resolve,
};

use ViewHandedness::{DirectXLeftHanded, RightHanded};

const BASE_PIXEL: Vec2 = Vec2::new(150.0, 25.0);
const OUTPUT_PIXEL: Vec2 = Vec2::new(308.0, 46.0);
const OUTPUT_VIEWPORT: Viewport = Viewport {
    width: 400,
    height: 200,
};
const ORTHOGRAPHIC: CameraLens = CameraLens::Orthographic {
    half_height_meters: 1.0,
    near_meters: 0.1,
    far_meters: 100.0,
};
const PERSPECTIVE: CameraLens = CameraLens::Perspective {
    vertical_fov_radians: std::f64::consts::FRAC_PI_2,
    near_meters: 1.0,
    far_meters: 100.0,
};

fn view(lens: CameraLens, handedness: ViewHandedness) -> ResolvedView {
    resolve(&CameraState {
        pose: CameraPose {
            eye_meters: DVec3::new(2.0, 3.0, 5.0),
            forward: DVec3::NEG_Z,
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

fn assert_near(actual: Vec3, expected: Vec3, message: &str) {
    assert!(
        actual.distance(expected) <= 1.0e-5,
        "{message}: actual={actual:?}, expected={expected:?}"
    );
}

fn assert_retarget_contract(lens: CameraLens, handedness: ViewHandedness) {
    let base = view(lens, handedness);
    let base_ray = base.screen_ray(BASE_PIXEL).unwrap();
    let output_ray = |offset| {
        base.with_raster_sample(OUTPUT_VIEWPORT, offset)
            .unwrap()
            .screen_ray(OUTPUT_PIXEL)
            .unwrap()
    };
    let shifted = output_ray([4.0, -2.0]);
    let scale_only = output_ray([0.0, 0.0]);

    assert_near(shifted.origin_meters, base_ray.origin_meters, "ray origin");
    assert_near(shifted.direction, base_ray.direction, "ray direction");
    assert!((base_ray.direction.length() - 1.0).abs() <= 1.0e-6);
    assert!((shifted.direction.length() - 1.0).abs() <= 1.0e-6);

    let origin_delta = scale_only.origin_meters.distance(base_ray.origin_meters);
    assert!(
        origin_delta > 0.01,
        "scale-only ray origin delta={origin_delta}"
    );
    if matches!(lens, CameraLens::Perspective { .. }) {
        let direction_delta = scale_only.direction.distance(base_ray.direction);
        assert!(
            direction_delta > 0.01,
            "scale-only ray direction delta={direction_delta}"
        );
    }
}

#[test]
fn orthographic_right_handed_retarget_matches_base_sample() {
    assert_retarget_contract(ORTHOGRAPHIC, RightHanded);
}

#[test]
fn orthographic_left_handed_retarget_matches_base_sample() {
    assert_retarget_contract(ORTHOGRAPHIC, DirectXLeftHanded);
}

#[test]
fn perspective_right_handed_retarget_matches_base_sample() {
    assert_retarget_contract(PERSPECTIVE, RightHanded);
}

#[test]
fn perspective_left_handed_retarget_matches_base_sample() {
    assert_retarget_contract(PERSPECTIVE, DirectXLeftHanded);
}

/// The resolved product is rounded once from f64, so a retarget without an offset must not
/// multiply the rounded factors again.
#[test]
fn retarget_without_an_offset_keeps_every_matrix_bit() {
    for handedness in [RightHanded, DirectXLeftHanded] {
        for step in 0..32 {
            let turn = f64::from(step) * 0.19 + 0.07;
            let base = resolve(&CameraState {
                pose: CameraPose {
                    eye_meters: DVec3::new(812.37 + turn, -431.91, 57.13),
                    forward: DVec3::new(turn.cos(), turn.sin(), -0.43),
                    up: DVec3::Z,
                },
                lens: PERSPECTIVE,
                viewport: OUTPUT_VIEWPORT,
                convention: ViewConvention { handedness },
            })
            .unwrap();
            let same = base.with_raster_sample(OUTPUT_VIEWPORT, [0.0; 2]).unwrap();
            assert_eq!(
                same.view_projection_matrix(),
                base.view_projection_matrix(),
                "{handedness:?} step {step}"
            );
        }
    }
}
