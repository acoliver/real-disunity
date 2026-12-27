use glam::{DQuat, DVec3, Vec2, Vec3};
use worldrunner_camera::{
    CameraLens, CameraPose, CameraState, ResolvedView, ViewConvention, ViewError, ViewHandedness,
    Viewport, resolve,
};

use ViewHandedness::{DirectXLeftHanded, RightHanded};

const HANDEDNESSES: [ViewHandedness; 2] = [RightHanded, DirectXLeftHanded];
const CENTER: Vec2 = Vec2::new(100.0, 50.0);
const TOLERANCE: f32 = 1.0e-5;
const CLOSE_FAR: f64 = 1.0 + 1.0 / 65_536.0;

fn camera(lens: CameraLens, handedness: ViewHandedness, eye_meters: DVec3) -> CameraState {
    CameraState {
        pose: CameraPose {
            eye_meters,
            forward: DVec3::NEG_Z,
            up: DVec3::Y,
        },
        lens,
        viewport: Viewport {
            width: 200,
            height: 100,
        },
        convention: ViewConvention { handedness },
    }
}

fn ortho(half_height_meters: f64, far_meters: f64) -> CameraLens {
    CameraLens::Orthographic {
        half_height_meters,
        near_meters: 1.0,
        far_meters,
    }
}

fn perspective(far_meters: f64) -> CameraLens {
    CameraLens::Perspective {
        vertical_fov_radians: std::f64::consts::FRAC_PI_2,
        near_meters: 1.0,
        far_meters,
    }
}

fn x_sign(handedness: ViewHandedness) -> f32 {
    match handedness {
        RightHanded => 1.0,
        DirectXLeftHanded => -1.0,
    }
}

fn assert_relative(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        actual.is_finite() && (actual - expected).abs() <= expected.abs() * tolerance,
        "actual={actual:?}, expected={expected:?}, relative tolerance={tolerance:?}"
    );
}

fn assert_components(actual: Vec3, expected: Vec3) {
    for (actual, expected) in actual.to_array().into_iter().zip(expected.to_array()) {
        assert_relative(actual, expected, TOLERANCE);
    }
}

fn offscreen_projection(handedness: ViewHandedness, world: Vec3) -> (ResolvedView, Vec3) {
    let view = resolve(&camera(ortho(1.0, 10.0), handedness, DVec3::ZERO)).unwrap();
    let screen = view
        .world_to_screen(world)
        .expect("finite offscreen projection");
    (view, screen)
}

fn assert_offscreen_inverse(handedness: ViewHandedness) {
    let world = Vec3::new(4.0e36, 0.0, -2.0);
    let (view, screen) = offscreen_projection(handedness, world);
    assert_relative(screen.x, x_sign(handedness) * 2.0e38, 0.05);
    let recovered = view
        .screen_to_world(screen)
        .expect("finite offscreen inverse");
    assert_components(recovered, world);
}

#[test]
fn extreme_ortho_offscreen_inverse_round_trips_rh() {
    assert_offscreen_inverse(RightHanded);
}

#[test]
fn extreme_ortho_offscreen_inverse_round_trips_lh() {
    assert_offscreen_inverse(DirectXLeftHanded);
}

#[test]
fn unprojection_uses_exact_viewport_dimensions() {
    let mut state = camera(ortho(1.0, 10.0), RightHanded, DVec3::ZERO);
    state.viewport = Viewport {
        width: 16_777_217,
        height: 16_777_217,
    };
    let view = resolve(&state).unwrap();
    let pixel = Vec2::splat(8_388_608.0);
    let offset = 1.0 / 16_777_216.0;
    let expected = Vec3::new(-offset, offset, -1.0);
    assert_components(view.screen_to_world(pixel.extend(0.0)).unwrap(), expected);
    assert_components(view.screen_ray(pixel).unwrap().origin_meters, expected);
}

fn endpoints(view: &ResolvedView, pixel: Vec2) -> (Vec3, Vec3) {
    let near = view
        .screen_to_world(pixel.extend(0.0))
        .expect("finite near endpoint");
    let far = view
        .screen_to_world(pixel.extend(1.0))
        .expect("finite far endpoint");
    (near, far)
}

fn assert_coalesced_ray(view: &ResolvedView, pixel: Vec2, direction: Vec3) -> Vec3 {
    let (near, far) = endpoints(view, pixel);
    assert_eq!(near, far, "fixture requires coalesced finite endpoints");
    let ray = view
        .screen_ray(pixel)
        .expect("ray remains defined when finite endpoints coalesce");
    assert!(ray.origin_meters.is_finite());
    assert_relative(ray.direction.length(), 1.0, TOLERANCE);
    assert_components(ray.direction, direction);
    ray.origin_meters
}

fn assert_coalesced_ortho_ray(handedness: ViewHandedness) {
    let view = resolve(&camera(
        ortho(1.0, CLOSE_FAR),
        handedness,
        DVec3::new(0.0, 0.0, 1024.0),
    ))
    .unwrap();
    let origin = assert_coalesced_ray(&view, CENTER, Vec3::NEG_Z);
    assert_relative(origin.z, 1023.0, TOLERANCE);
}

#[test]
fn coalesced_ortho_ray_is_finite_and_forward_rh() {
    assert_coalesced_ortho_ray(RightHanded);
}

#[test]
fn coalesced_ortho_ray_is_finite_and_forward_lh() {
    assert_coalesced_ortho_ray(DirectXLeftHanded);
}

#[test]
fn coalesced_perspective_ray_matches_analytic_direction() {
    let view = resolve(&camera(
        perspective(CLOSE_FAR),
        RightHanded,
        DVec3::new(1024.0, 256.0, 1024.0),
    ))
    .unwrap();
    let direction = Vec3::new(2.0, 1.0, -2.0) / 3.0;
    let origin = assert_coalesced_ray(&view, Vec2::new(150.0, 25.0), direction);
    assert_components(origin, Vec3::new(1025.0, 256.5, 1023.0));
}

#[test]
fn unrepresentable_inverse_and_far_endpoint_remain_point_at_infinity() {
    for handedness in HANDEDNESSES {
        let (_, screen) = offscreen_projection(handedness, Vec3::new(4.0e36, 0.0, -2.0));
        let wider = resolve(&camera(ortho(128.0, 10.0), handedness, DVec3::ZERO)).unwrap();
        assert_eq!(
            wider.screen_to_world(screen),
            Err(ViewError::PointAtInfinity)
        );

        let view = resolve(&camera(perspective(256.0), handedness, DVec3::ZERO)).unwrap();
        let pixel = Vec2::new(1.0e38, CENTER.y);
        assert!(view.screen_to_world(pixel.extend(0.0)).unwrap().is_finite());
        assert_eq!(
            view.screen_to_world(pixel.extend(1.0)),
            Err(ViewError::PointAtInfinity)
        );
        assert_eq!(view.screen_ray(pixel), Err(ViewError::PointAtInfinity));
        let centered = view.screen_ray(CENTER).unwrap();
        assert!(centered.origin_meters.is_finite());
        assert_relative(centered.direction.length(), 1.0, TOLERANCE);
        assert_components(centered.direction, Vec3::NEG_Z);
    }
}

#[test]
fn nearby_finite_far_endpoint_succeeds_in_both_conventions() {
    for handedness in HANDEDNESSES {
        let view = resolve(&camera(perspective(128.0), handedness, DVec3::ZERO)).unwrap();
        let pixel = Vec2::new(1.0e38, CENTER.y);
        let (near, far) = endpoints(&view, pixel);
        assert!(near.is_finite() && far.is_finite());
        assert_relative(far.x.abs(), 2.56e38, TOLERANCE);

        let ray = view.screen_ray(pixel).unwrap();
        assert!(ray.origin_meters.is_finite() && ray.direction.is_finite());
        assert_relative(ray.direction.length(), 1.0, TOLERANCE);
        assert!(
            ray.direction.x * x_sign(handedness) > 0.0,
            "{handedness:?}: {ray:?}"
        );
        assert!(ray.direction.z < 0.0, "{handedness:?}: {ray:?}");
    }
}

#[test]
fn shifted_offscreen_ray_follows_far_minus_near_across_opposite_w_signs() {
    let rotation = DQuat::from_rotation_y(0.71) * DQuat::from_rotation_x(-0.29);
    let mut state = camera(
        CameraLens::Perspective {
            vertical_fov_radians: 67.0_f64.to_radians(),
            near_meters: 1.0,
            far_meters: 1.0e7,
        },
        RightHanded,
        DVec3::ZERO,
    );
    state.pose.forward = rotation * DVec3::NEG_Z;
    state.pose.up = rotation * DVec3::Y;
    state.viewport = Viewport {
        width: 400,
        height: 200,
    };
    let view = resolve(&state)
        .unwrap()
        .with_raster_sample(state.viewport, [13.25, -7.5])
        .unwrap();
    // Rounding alone gives the inverse a pole in X, so its side follows the matrix's last bits.
    // Take the pixel where the near and far divisors are equal and opposite.
    let inverse = view.view_projection_matrix().as_dmat4().inverse();
    let pole_x = (-0.5 * inverse.z_axis.w - inverse.w_axis.w) / inverse.x_axis.w;
    let pixel = glam::DVec2::new((pole_x + 1.0) * 200.0, 100.0).as_vec2();
    let ndc_x = f64::from(pixel.x) / 200.0 - 1.0;
    let near_h = inverse * DVec3::new(ndc_x, 0.0, 0.0).extend(1.0);
    let far_h = inverse * DVec3::new(ndc_x, 0.0, 1.0).extend(1.0);
    assert!(inverse.x_axis.w != 0.0 || inverse.y_axis.w != 0.0);
    assert!(near_h.w > 0.0 && far_h.w < 0.0, "{}, {}", near_h.w, far_h.w);

    let (near, far) = endpoints(&view, pixel);
    assert!(near.is_finite() && far.is_finite());
    let ray = view.screen_ray(pixel).unwrap();
    assert!(ray.direction.dot((far - near).normalize()) > 0.99999);
    assert!(-far_h.truncate().normalize().dot(ray.direction.as_dvec3()) > 0.9);
}
