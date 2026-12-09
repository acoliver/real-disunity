//! The CPU port of the curved foliage bend (`foliage_bend::shader_port`) against the shader, so
//! the culling bound tests that sample the port sample what the GPU draws.

use glam::{Mat3, Mat4, Quat, Vec3};

use super::foliage_model_tests::{context, evaluate};
use crate::foliage_bend::shader_port::{self, BendInput, Inputs, State};

fn literal(v: Vec3) -> String {
    format!("vec3<f32>({:?},{:?},{:?})", v.x, v.y, v.z)
}

/// The shader and the port agree to well within a centimetre on arcs that bend by metres, so a
/// port that drifted from `foliage.wgsl` cannot pass.
fn assert_close(actual: &[f32], expected: Vec3, scale: f32, what: &str) {
    let actual = Vec3::new(actual[0], actual[1], actual[2]);
    assert!(
        (actual - expected).length() <= 1e-4 * (1.0 + scale),
        "{what}: shader {actual} vs port {expected}"
    );
}

struct Core {
    axis: Vec3,
    force: Vec3,
    radial_force: Vec3,
    extents: [f32; 2],
    curve: f32,
    minimum_arc: bool,
}

#[test]
fn port_matches_the_shader_curved_position() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let cores = [
        // Stranded Hazelnut at its strongest idle gains.
        Core {
            axis: Vec3::Z,
            force: Vec3::X * 1.115,
            radial_force: Vec3::X * 4.21,
            extents: [5.77, 3.774],
            curve: 1.0,
            minimum_arc: true,
        },
        // Tilted axis, oblique force, a radial force in another direction (wind field), curve 3.
        Core {
            axis: Vec3::new(0.17, 0.0, 0.98).normalize(),
            force: Vec3::new(0.7, 0.7, 0.2),
            radial_force: Vec3::new(-2.0, 1.0, 0.0),
            extents: [2.0, 1.0],
            curve: 3.0,
            minimum_arc: false,
        },
        // Saturated arcs.
        Core {
            axis: Vec3::Z,
            force: Vec3::Y * 48.0,
            radial_force: Vec3::Y * 768.0,
            extents: [3.0, 1.0],
            curve: 1.0,
            minimum_arc: true,
        },
        // Minimum arc at zero force, and force along the axis (no turn).
        Core {
            axis: Vec3::Z,
            force: Vec3::ZERO,
            radial_force: Vec3::ZERO,
            extents: [4.0, 2.0],
            curve: 1.0,
            minimum_arc: true,
        },
        Core {
            axis: Vec3::Z,
            force: Vec3::Z * 2.0,
            radial_force: Vec3::Z * 3.0,
            extents: [4.0, 2.0],
            curve: 2.0,
            minimum_arc: false,
        },
    ];
    let points = [
        Vec3::new(3.0, 3.0, 6.0),
        Vec3::new(-3.0, 0.0, 5.0),
        Vec3::new(0.0, -3.0, 2.0),
        Vec3::new(2.0, 1.0, -0.5),
        Vec3::new(0.0, 0.0, 6.0),
        Vec3::new(0.5, 0.2, 2.8),
    ];
    for (index, core) in cores.iter().enumerate() {
        for point in points {
            let body = format!(
                "let input = SceneBendInput({}, {}, {}, vec2<f32>({:?},{:?}), {:?}, 0.0); result[0] = vec4(scene_curved_position_policy(input, {}, {}), 0.0);",
                literal(point),
                literal(core.axis),
                literal(core.force),
                core.extents[0],
                core.extents[1],
                core.curve,
                literal(core.radial_force),
                core.minimum_arc,
            );
            let expected = shader_port::curved_position_policy(
                BendInput {
                    position: point,
                    axis: core.axis,
                    force: core.force,
                    extents: core.extents,
                    curve: core.curve,
                },
                core.radial_force,
                core.minimum_arc,
            );
            assert_close(
                &evaluate(&context, &body),
                expected,
                point.length(),
                &format!("core {index} at {point}"),
            );
        }
    }
}

#[test]
fn port_matches_the_shader_displacement_with_placement_and_shape() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let model = Mat4::from_scale_rotation_translation(
        Vec3::splat(1.3),
        Quat::from_rotation_z(0.5) * Quat::from_rotation_x(0.15),
        Vec3::new(40.0, -12.0, 3.0),
    );
    let inputs = Inputs {
        origin: Vec3::new(0.2, -0.1, 0.3),
        axis: Vec3::Z,
        curve: 1.5,
        settings: [4.0, 2.0, 6.0],
        minimum_arc: true,
    };
    let state = State {
        bands: [1.0; 2],
        base_force: Vec3::new(0.6, 0.8, 0.0) * 0.295,
        modifiers: None,
    };
    let linear = Mat3::from_mat4(model);
    let column = |v: glam::Vec4| format!("vec4({:?},{:?},{:?},{:?})", v.x, v.y, v.z, v.w);
    // Perturbation zero holds both bands at one for every clock and seed. The material's own
    // extents and strength are replaced by the instance's, as a placed foliage shape does.
    let setup = format!(
        r"
        material.wind_clock = vec4<u32>(1000u, 0u, 0u, 0u);
        material.wind_direction_amplitude = vec4(0.6, 0.8, 0.0, 0.295);
        material.foliage_axis_curve = vec4(0.0, 0.0, 1.0, {:?});
        material.foliage_extent_strength_phase = vec4(9.0, 9.0, 1.0, 0.0);
        material.foliage_primary = vec4(0u, 0u, 0u, bitcast<u32>(1.0));
        material.foliage_radial = vec4(0u, 0u, 0u, bitcast<u32>(1.0));
        material.foliage_origin = vec4({}, 1.0);
        var instance: InstanceInput;
        instance.model_column_0 = {};
        instance.model_column_1 = {};
        instance.model_column_2 = {};
        instance.model_column_3 = {};
        instance.foliage_and_light_mask = vec4<u32>(bitcast<u32>(4.0), bitcast<u32>(2.0), bitcast<u32>(6.0), 0u);
        ",
        inputs.curve,
        literal(inputs.origin)
            .replace("vec3<f32>(", "")
            .replace(')', ""),
        column(model.x_axis),
        column(model.y_axis),
        column(model.z_axis),
        column(model.w_axis),
    );
    for local in [
        Vec3::new(2.0, 2.0, 4.0),
        Vec3::new(-2.0, 0.5, 3.0),
        Vec3::new(0.0, -2.0, 1.0),
        Vec3::new(1.0, 0.0, -0.4),
        Vec3::new(0.3, 0.3, 5.5),
    ] {
        let world = model.transform_point3(local);
        let body = format!(
            "{setup} result[0] = vec4(scene_geometry_displacement_at({}, 0.0, instance, 1500u), 0.0);",
            literal(world)
        );
        let expected = shader_port::displacement(world, model, inputs, state);
        assert!(expected.length() > 0.05, "{local}: the sample must bend");
        assert_close(
            &evaluate(&context, &body),
            expected,
            (linear * local).length(),
            &format!("placed vertex {local}"),
        );
    }
}
