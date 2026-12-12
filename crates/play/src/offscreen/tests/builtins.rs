//! The per-draw and camera values the host supplies.

use std::f32::consts::FRAC_PI_2;

use glam::{Mat4, Quat, Vec3};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_world_simulation::graphics::{CameraView, WorldLight};
use worldrunner_world_simulation::presentation::{Camera, LightKind, LightSettings, Projection};

use super::super::builtins::{
    CAMERA_POSITION, MAIN_LIGHT_COLOR, MAIN_LIGHT_POSITION, OBJECT_TO_WORLD, ORTHO_PARAMS,
    PROJECTION_PARAMS, SCREEN_PARAMS, SH_AB, SH_AG, SH_AR, SH_BB, SH_BG, SH_BR, SH_C,
    SPEC_CUBE0_HDR, VIEW, VIEW_INVERSE, WORLD_TO_OBJECT, WORLD_TRANSFORM_PARAMS, Z_BUFFER_PARAMS,
    add_main_light, camera_layer, draw_layer,
};
use super::super::camera::projection;
use super::super::frame::{Settings, adapt};
use super::support::{
    IDENTITY, assert_close, available, camera, matrix, product, render_texture, snapshot, sun,
    transform, world,
};
use worldrunner_render_program::ids::CameraId;
use worldrunner_world_simulation::graphics::{OffscreenWork, PropertyValue as WorldValue};

/// The bit patterns of a matrix, so that a copy is compared exactly.
fn bits(matrix: &[f32; 16]) -> [u32; 16] {
    matrix.map(f32::to_bits)
}

#[test]
fn the_object_to_world_matrix_is_the_renderers_and_its_inverse_undoes_it() {
    let local_to_world = Mat4::from_scale_rotation_translation(
        Vec3::new(2.0, 3.0, 0.5),
        Quat::from_rotation_y(0.7) * Quat::from_rotation_x(0.2),
        Vec3::new(-4.0, 5.0, 6.0),
    )
    .to_cols_array();
    let layer = draw_layer(&local_to_world);
    assert_eq!(
        bits(&matrix(&layer, OBJECT_TO_WORLD)),
        bits(&local_to_world)
    );
    let inverse = matrix(&layer, WORLD_TO_OBJECT);
    assert_close(&product(&inverse, &local_to_world), &IDENTITY);
    assert_close(&product(&local_to_world, &inverse), &IDENTITY);
    // A local point (1, 1, 1): scaled to (2, 3, 0.5), turned, then moved. Worked out by hand
    // for the world point and mapped back through the inverse.
    let world = transform(&local_to_world, [1.0, 1.0, 1.0, 1.0]);
    assert_close(&transform(&inverse, world), &[1.0, 1.0, 1.0, 1.0]);
}

#[test]
fn a_matrix_with_no_inverse_has_no_world_to_object_value() {
    let flat = Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0)).to_cols_array();
    let layer = draw_layer(&flat);
    assert_eq!(bits(&matrix(&layer, OBJECT_TO_WORLD)), bits(&flat));
    assert!(layer.values.get(WORLD_TO_OBJECT).is_none());
}

#[test]
fn a_draw_supplies_only_the_names_the_evidence_gives() {
    let layer = draw_layer(&IDENTITY);
    assert!(layer.values.get("unity_ObjectToWorld").is_some());
    assert!(layer.values.get("unity_MatrixPreviousM").is_none());
    assert!(layer.textures.is_empty());
}

#[test]
fn a_camera_supplies_its_view_and_position() {
    let view = CameraView {
        settings: Camera::default(),
        world_matrix: Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)).to_cols_array(),
        target_buffers: None,
    };
    let layer = camera_layer(&view, [1, 1]);
    // Facing +Z from (1, 2, 3), the point (1.5, 2.5, 5) is 0.5 right, 0.5 up and 2 ahead, and
    // the view looks down -Z.
    let found = transform(&matrix(&layer, VIEW), [1.5, 2.5, 5.0, 1.0]);
    assert_close(&found, &[0.5, 0.5, -2.0, 1.0]);
    assert_eq!(
        layer.values.get(CAMERA_POSITION),
        Some(&PropertyValue::Vector([1.0, 2.0, 3.0, 0.0]))
    );
}

#[test]
fn the_camera_position_follows_a_view_a_script_set() {
    // A view that moves the world by (-7, 0, 0) puts the camera at (7, 0, 0).
    let mut moved = IDENTITY;
    moved[12] = -7.0;
    let view = CameraView {
        settings: Camera {
            world_to_camera: Some(moved),
            ..Camera::default()
        },
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    let layer = camera_layer(&view, [1, 1]);
    assert_eq!(
        layer.values.get(CAMERA_POSITION),
        Some(&PropertyValue::Vector([7.0, 0.0, 0.0, 0.0]))
    );
}

/// A light of `kind` turned by `rotation`, with the colour and intensity the expected values use.
fn light(kind: LightKind, rotation: Quat) -> WorldLight {
    WorldLight {
        settings: LightSettings {
            kind,
            color: [0.5, 0.25, 1.0, 0.75],
            intensity: 2.0,
            ..LightSettings::default()
        },
        world_matrix: Mat4::from_rotation_translation(rotation, Vec3::new(9.0, 9.0, 9.0))
            .to_cols_array(),
    }
}

fn vector(layer: &PropertyLayer, name: &str) -> [f32; 4] {
    match layer.values.get(name) {
        Some(PropertyValue::Vector(value)) => *value,
        other => panic!("{name} is {other:?}, not a vector"),
    }
}

#[test]
fn the_first_directional_light_gives_the_direction_toward_it_and_its_radiance() {
    // Turned 90 degrees about x, the light's forward axis (0, 0, 1) becomes (0, -1, 0): it shines
    // down, so the direction from a surface toward it is (0, 1, 0). The point light before it and
    // the directional light after it are not the main light.
    let lights = [
        light(LightKind::Point, Quat::IDENTITY),
        light(LightKind::Directional, Quat::from_rotation_x(FRAC_PI_2)),
        light(LightKind::Directional, Quat::IDENTITY),
    ];
    let mut layer = PropertyLayer::default();
    add_main_light(&mut layer, &lights);
    assert_close(&vector(&layer, MAIN_LIGHT_POSITION), &[0.0, 1.0, 0.0, 0.0]);
    // The colour times the intensity; the shaders read no other intensity.
    assert_close(&vector(&layer, MAIN_LIGHT_COLOR), &[1.0, 0.5, 2.0, 0.0]);
}

#[test]
fn the_direction_is_a_unit_vector_whatever_the_lights_scale() {
    let mut scaled = light(LightKind::Directional, Quat::IDENTITY);
    scaled.world_matrix = Mat4::from_scale(Vec3::splat(4.0)).to_cols_array();
    let mut layer = PropertyLayer::default();
    add_main_light(&mut layer, &[scaled]);
    assert_close(&vector(&layer, MAIN_LIGHT_POSITION), &[0.0, 0.0, -1.0, 0.0]);
}

#[test]
fn without_a_directional_light_with_a_direction_the_pair_stays_missing() {
    let mut flat = light(LightKind::Directional, Quat::IDENTITY);
    flat.world_matrix = Mat4::from_scale(Vec3::new(1.0, 1.0, 0.0)).to_cols_array();
    for lights in [
        vec![],
        vec![light(LightKind::Spot, Quat::IDENTITY)],
        vec![flat],
    ] {
        let mut layer = PropertyLayer::default();
        add_main_light(&mut layer, &lights);
        assert!(layer.values.get(MAIN_LIGHT_POSITION).is_none());
        assert!(layer.values.get(MAIN_LIGHT_COLOR).is_none());
    }
}

#[test]
fn a_frame_of_a_world_with_a_sun_starts_its_globals_with_the_main_light() {
    let mut world = world();
    let target = render_texture(&mut world, [4, 4]);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    sun(&mut world, Quat::from_rotation_x(FRAC_PI_2));
    world
        .record_offscreen(OffscreenWork::CameraRender { camera, target })
        .unwrap();
    let snapshot = snapshot(&mut world);
    let adapted = adapt(
        &snapshot,
        &available(&snapshot, 1, &[]),
        &Settings::default(),
    );
    // The host's light is the fallback below every global a script sets, so it is in the
    // globals the frame starts from and not in the camera's own values.
    let globals = &adapted.frame.globals.values;
    assert_close(&vector(globals, MAIN_LIGHT_POSITION), &[0.0, 1.0, 0.0, 0.0]);
    assert_close(&vector(globals, MAIN_LIGHT_COLOR), &[1.0, 1.0, 1.0, 0.0]);
    let camera = &adapted.frame.cameras[&CameraId(0)].values;
    assert!(camera.values.get(MAIN_LIGHT_POSITION).is_none());
    assert!(camera.values.get(MAIN_LIGHT_COLOR).is_none());
}

/// The names the host gives a default, with the value each holds: a flat ambient light of 0.3 in
/// the fourth component of the first-order terms, nothing in the second-order terms, and the
/// neutral decode (1, 1, 0, 0) for the reflection probe.
const AMBIENT_DEFAULTS: [(&str, [f32; 4]); 8] = [
    (SH_AR, [0.0, 0.0, 0.0, 0.3]),
    (SH_AG, [0.0, 0.0, 0.0, 0.3]),
    (SH_AB, [0.0, 0.0, 0.0, 0.3]),
    (SH_BR, [0.0; 4]),
    (SH_BG, [0.0; 4]),
    (SH_BB, [0.0; 4]),
    (SH_C, [0.0; 4]),
    (SPEC_CUBE0_HDR, [1.0, 1.0, 0.0, 0.0]),
];

/// The frame of a world with one camera render and no light.
fn unlit_camera_frame(world: &mut worldrunner_world_simulation::World) -> super::super::Adapted {
    let target = render_texture(world, [4, 4]);
    let camera = camera(world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    world
        .record_offscreen(OffscreenWork::CameraRender { camera, target })
        .unwrap();
    let snapshot = snapshot(world);
    adapt(
        &snapshot,
        &available(&snapshot, 1, &[]),
        &Settings::default(),
    )
}

#[test]
fn a_frame_with_no_light_starts_its_globals_with_the_default_ambient() {
    let mut world = world();
    let adapted = unlit_camera_frame(&mut world);
    let globals = &adapted.frame.globals.values;
    for (name, expected) in AMBIENT_DEFAULTS {
        assert_close(&vector(globals, name), &expected);
    }
    // Like the main light, the default is a fallback in the globals and not in the camera's own
    // values, so a game that sets the names wins.
    let camera = &adapted.frame.cameras[&CameraId(0)].values;
    for (name, _) in AMBIENT_DEFAULTS {
        assert!(camera.values.get(name).is_none(), "{name}");
    }
}

#[test]
fn a_global_the_world_holds_keeps_its_value_and_the_other_ambient_names_get_defaults() {
    let mut world = world();
    world
        .set_global_property(WorldValue::Vector(SH_AR.into(), [1.0, 2.0, 3.0, 4.0]))
        .unwrap();
    // An earlier take ends with the value in the state the frame starts from.
    snapshot(&mut world);
    let adapted = unlit_camera_frame(&mut world);
    let globals = &adapted.frame.globals.values;
    assert_close(&vector(globals, SH_AR), &[1.0, 2.0, 3.0, 4.0]);
    for (name, expected) in &AMBIENT_DEFAULTS[1..] {
        assert_close(&vector(globals, name), expected);
    }
}

#[test]
fn an_orthographic_view_sets_the_ortho_flag_and_a_perspective_view_clears_it() {
    // The game's shaders compare unity_OrthoParams.w with 0 only: 0 takes the view vector from
    // the camera position, anything else from the view matrix.
    let at = |settings: Camera| CameraView {
        settings,
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    let perspective = Camera {
        projection: Projection::Perspective,
        field_of_view: 60.0,
        near: 0.5,
        far: 50.0,
        ..Camera::default()
    };
    let orthographic = Camera {
        projection: Projection::Orthographic,
        ..Camera::default()
    };
    // A script's own projection decides, whatever the camera's setting says.
    let overridden = Camera {
        projection_matrix: Some(projection(&perspective, 1.0).to_cols_array()),
        ..orthographic
    };
    for (settings, flag) in [(orthographic, 1.0), (perspective, 0.0), (overridden, 0.0)] {
        let layer = camera_layer(&at(settings), [2, 1]);
        assert_close(&vector(&layer, ORTHO_PARAMS)[3..], &[flag]);
    }
}

#[test]
fn the_screen_params_hold_the_target_size_in_pixels_and_its_reciprocals_plus_one() {
    let view = CameraView {
        settings: Camera::default(),
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    let layer = camera_layer(&view, [640, 360]);
    assert_close(
        &vector(&layer, SCREEN_PARAMS),
        &[640.0, 360.0, 1.0 + 1.0 / 640.0, 1.0 + 1.0 / 360.0],
    );
}

#[test]
fn a_camera_render_carries_its_target_size_and_projection_kind() {
    let mut world = world();
    let target = render_texture(&mut world, [8, 4]);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    world
        .record_offscreen(OffscreenWork::CameraRender { camera, target })
        .unwrap();
    let snapshot = snapshot(&mut world);
    let adapted = adapt(
        &snapshot,
        &available(&snapshot, 1, &[]),
        &Settings::default(),
    );
    let values = &adapted.frame.cameras[&CameraId(0)].values;
    assert_close(&vector(values, SCREEN_PARAMS), &[8.0, 4.0, 1.125, 1.25]);
    assert_close(&vector(values, ORTHO_PARAMS), &[10.0, 5.0, 0.0, 1.0]);
}

#[test]
fn the_projection_params_hold_the_screen_y_sign_and_the_near_plane() {
    // x is +1: Play draws positive clip y into the high rows, which the game's screen position
    // samples as the fragment's own texel only with +1. y is the near-plane distance.
    let at = |settings: Camera| CameraView {
        settings,
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    let perspective = Camera {
        projection: Projection::Perspective,
        field_of_view: 60.0,
        near: 0.5,
        far: 50.0,
        ..Camera::default()
    };
    let orthographic = Camera {
        projection: Projection::Orthographic,
        near: 0.3,
        far: 100.0,
        ..Camera::default()
    };
    // A script's own projection decides, whatever the camera's near setting says.
    let scripted = Camera {
        projection_matrix: Some(
            projection(
                &Camera {
                    near: 2.0,
                    ..perspective
                },
                1.0,
            )
            .to_cols_array(),
        ),
        ..perspective
    };
    for (settings, near) in [(perspective, 0.5), (orthographic, 0.3), (scripted, 2.0)] {
        let layer = camera_layer(&at(settings), [2, 1]);
        let found = vector(&layer, PROJECTION_PARAMS);
        assert_close(&found[..1], &[-1.0]);
        assert!(found[2] > found[1], "{found:?}");
        assert!(
            (found[1] - near).abs() <= 1.0e-5 * near.max(1.0),
            "{found:?}"
        );
    }
}

#[test]
fn a_projection_without_a_near_plane_leaves_the_projection_params_missing() {
    let flat = Camera {
        projection_matrix: Some([0.0; 16]),
        ..Camera::default()
    };
    let view = CameraView {
        settings: flat,
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    assert!(
        camera_layer(&view, [1, 1])
            .values
            .get(PROJECTION_PARAMS)
            .is_none()
    );
}

#[test]
fn a_mirrored_renderer_flips_the_bitangent_sign() {
    // The game's vertex stage multiplies its bitangent by the sign of the fourth component, which
    // keeps the tangent frame's handedness only when that sign is the sign of the determinant.
    let mirrored = Mat4::from_scale(Vec3::new(-1.0, 2.0, 1.0)).to_cols_array();
    let scaled = Mat4::from_scale(Vec3::new(3.0, 2.0, 1.0)).to_cols_array();
    for (local_to_world, sign) in [(IDENTITY, 1.0), (scaled, 1.0), (mirrored, -1.0)] {
        let layer = draw_layer(&local_to_world);
        assert_close(
            &vector(&layer, WORLD_TRANSFORM_PARAMS),
            &[0.0, 0.0, 0.0, sign],
        );
    }
}

#[test]
fn a_camera_supplies_the_inverse_of_its_view() {
    // A view that stands the camera at (1, 2, 3) without turning it is undone by its inverse, so
    // the origin maps back to the camera position. The captured RomeTurn42 frame carries exactly
    // the inverse of its own unity_MatrixV.
    let mut moved = IDENTITY;
    moved[12] = -1.0;
    moved[13] = -2.0;
    moved[14] = -3.0;
    let view = CameraView {
        settings: Camera {
            world_to_camera: Some(moved),
            ..Camera::default()
        },
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    let layer = camera_layer(&view, [2, 1]);
    assert_eq!(bits(&matrix(&layer, VIEW)), bits(&moved));
    assert_close(
        &transform(&matrix(&layer, VIEW_INVERSE), [0.0, 0.0, 0.0, 1.0]),
        &[1.0, 2.0, 3.0, 1.0],
    );
    // A view that also turns the world inverts its turn too, bit for bit.
    let mut turned = moved;
    turned[0] = 0.0;
    turned[2] = -1.0;
    turned[8] = 1.0;
    turned[10] = 0.0;
    let view = CameraView {
        settings: Camera {
            world_to_camera: Some(turned),
            ..Camera::default()
        },
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    let layer = camera_layer(&view, [2, 1]);
    assert_eq!(
        bits(&matrix(&layer, VIEW_INVERSE)),
        bits(&Mat4::from_cols_array(&turned).inverse().to_cols_array())
    );
    // A view with no inverse supplies none, as a renderer's singular object matrix does.
    let flat = CameraView {
        settings: Camera {
            world_to_camera: Some([0.0; 16]),
            ..Camera::default()
        },
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    assert!(
        camera_layer(&flat, [1, 1])
            .values
            .get(VIEW_INVERSE)
            .is_none()
    );
}

#[test]
fn a_camera_supplies_the_depth_buffer_params_of_its_projection() {
    // The engine stores depth reversed, near at 1 and far at 0, and the game's own stages
    // recover an eye distance as 1 / (depth * z + w), which reads the near plane at the
    // stored depth 1 and the far plane at 0. `_ZBufferParams` holds that pair:
    // (f/n - 1, 1, (f/n - 1)/f, 1/f) for the planes of `_ProjectionParams`. The captured
    // run's own SetGlobal of the name, from the game's post-processing against
    // SystemInfo.usesReversedZBuffer, which the host declares, is (699, 1, 3.32857,
    // 0.004762) for a camera of 0.3 and 210: the same numbers.
    let view = CameraView {
        settings: Camera {
            near: 0.3,
            far: 210.0,
            ..Camera::default()
        },
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    let layer = camera_layer(&view, [2, 1]);
    let planes = vector(&layer, PROJECTION_PARAMS);
    // x is the engine's own row sign; the planes come from the matrix, which rounds them to
    // 0.30000326 and 210.00002 rather than the camera's 0.3 and 210.
    assert!((planes[0] + 1.0).abs() <= f32::EPSILON, "{planes:?}");
    assert!((planes[1] - 0.3).abs() <= 1.0e-5, "{planes:?}");
    assert!((planes[2] - 210.0).abs() <= 1.0e-2, "{planes:?}");
    assert!(
        (planes[3] - planes[2].recip()).abs() <= 1.0e-9,
        "{planes:?}"
    );
    let (near, far) = (planes[1], planes[2]);
    let params = vector(&layer, Z_BUFFER_PARAMS);
    assert_close(
        &params,
        &[far / near - 1.0, 1.0, (far / near - 1.0) / far, far.recip()],
    );
    // The same planes the camera's own settings give, before the matrix rounded them, are
    // the game's captured numbers.
    for (found, captured) in params.iter().zip([699.0, 1.0, 699.0 / 210.0, 1.0 / 210.0]) {
        assert!(
            (found - captured).abs() <= 1.0e-4 * captured.abs().max(1.0),
            "{params:?} against {captured}"
        );
    }
    for (depth, eye) in [(1.0, near), (0.0, far)] {
        let recovered = 1.0 / (params[2] * depth + params[3]);
        assert!((recovered - eye).abs() <= 1.0e-4 * eye, "{params:?}");
    }
}

#[test]
fn a_projection_without_depth_planes_leaves_the_depth_buffer_params_missing() {
    let flat = Camera {
        projection_matrix: Some([0.0; 16]),
        ..Camera::default()
    };
    let view = CameraView {
        settings: flat,
        world_matrix: IDENTITY,
        target_buffers: None,
    };
    let layer = camera_layer(&view, [1, 1]);
    assert!(layer.values.get(PROJECTION_PARAMS).is_none());
    assert!(layer.values.get(Z_BUFFER_PARAMS).is_none());
}
