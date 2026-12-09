//! An f32 port of the curved branch of `scene_geometry_displacement_at` in `shader/foliage.wgsl`,
//! line for line, so CPU tests can sample the bend at many vertices and wind states. The band
//! oscillators are replaced by their values, `1 + sin(..) * perturb`, which tests sweep across
//! their range. `shader::foliage_bend_port_tests` checks the port against the shader on the GPU.

use std::f32::consts::PI;

use glam::{Mat3, Mat4, Vec3};

/// The material and instance inputs the curved branch reads, in shader units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Inputs {
    /// `material.foliage_origin.xyz`, mesh-local metres.
    pub origin: Vec3,
    /// `material.foliage_axis_curve.xyz`.
    pub axis: Vec3,
    /// `material.foliage_axis_curve.w`.
    pub curve: f32,
    /// Axial and radial extents and strength after the instance override.
    pub settings: [f32; 3],
    /// `material.foliage_origin.w != 0`.
    pub minimum_arc: bool,
}

/// One wind state: the values of the two bands and the forces before the gains.
#[derive(Clone, Copy, Debug)]
pub(crate) struct State {
    /// The primary and radial band values `1 + sin(..) * perturb`.
    pub bands: [f32; 2],
    /// `direction * amplitude`, or the sampled field texel times amplitude.
    pub base_force: Vec3,
    /// With a wind field, the sum of the static modifiers before strength; `None` without one.
    pub modifiers: Option<Vec3>,
}

/// The displacement the shader adds to the world position `position` of a vertex.
pub(crate) fn displacement(position: Vec3, model: Mat4, inputs: Inputs, state: State) -> Vec3 {
    let linear = Mat3::from_mat4(model);
    let origin = model.w_axis.truncate() + linear * inputs.origin;
    let axis = (linear * inputs.axis).normalize();
    let [axial, radial, strength] = inputs.settings;
    let gain = state.bands[0] * strength;
    let base_force = state.base_force;
    let modifiers = state.modifiers.map_or(Vec3::ZERO, |sum| sum * strength);
    let force = base_force * gain + modifiers;
    let detail = state.bands[1] * strength;
    let relative = position - origin;
    let input = BendInput {
        position: relative,
        axis,
        force,
        extents: [axial, radial],
        curve: inputs.curve,
    };
    let radial_force = if state.modifiers.is_none() {
        input.force * detail
    } else {
        base_force * gain * detail + modifiers
    };
    curved_position_policy(input, radial_force, inputs.minimum_arc) - relative
}

/// `SceneBendInput` without the radial factor, which callers fold into the radial force.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BendInput {
    pub position: Vec3,
    pub axis: Vec3,
    pub force: Vec3,
    pub extents: [f32; 2],
    pub curve: f32,
}

/// `scene_arc_policy`, returning the bent sample and its angle.
pub(crate) fn arc_policy(
    sample: Vec3,
    force: Vec3,
    curvature: f32,
    minimum_arc: bool,
) -> (Vec3, f32) {
    let distance = sample.length();
    if distance == 0.0 {
        return (Vec3::ZERO, 0.0);
    }
    if curvature == 0.0 || (force.length() == 0.0 && !minimum_arc) {
        return (sample, 0.0);
    }
    let angle = (distance * curvature).min(0.5 * PI);
    let (lateral, axial) = if angle < 0.01 {
        let squared = angle * angle;
        (
            distance * angle * (0.5 - squared / 24.0 + squared * squared / 720.0),
            distance * (1.0 - squared / 6.0 + squared * squared / 120.0),
        )
    } else {
        (
            (1.0 - angle.cos()) / curvature + (distance - angle / curvature).max(0.0),
            angle.sin() / curvature,
        )
    };
    (
        force / force.length().max(0.0001) * lateral + sample / distance * axial,
        angle,
    )
}

/// `scene_arc_curvature_policy`.
pub(crate) fn arc_curvature_policy(force: Vec3, extent: f32, minimum_arc: bool) -> f32 {
    let angle = 2.0 * (force.length() / extent).atan();
    if minimum_arc {
        return (PI / 360.0).max(angle) / extent;
    }
    angle / extent
}

/// `scene_curved_position_policy`.
pub(crate) fn curved_position_policy(
    input: BendInput,
    radial_force: Vec3,
    minimum_arc: bool,
) -> Vec3 {
    if !minimum_arc && input.force == Vec3::ZERO && radial_force == Vec3::ZERO {
        return input.position;
    }
    let height = input.position.dot(input.axis).min(input.extents[0]);
    let attachment = input.position - input.axis * height;
    let curvature = 2.0_f32.min(arc_curvature_policy(
        input.force,
        input.extents[0],
        minimum_arc,
    ));
    let weight = (height.abs() / input.extents[0])
        .clamp(0.0, 1.0)
        .powf(input.curve - 1.0);
    let (bent, bent_angle) = arc_policy(
        height * input.axis,
        input.force,
        curvature * weight.max(0.000_000_1),
        minimum_arc,
    );
    let mut rotated = attachment;
    let hinge = input.force.cross(input.axis);
    if input.force.length() > 0.001 && hinge.dot(hinge) > 0.0 {
        let unit = hinge.normalize();
        let angle = -bent_angle;
        rotated = attachment * angle.cos()
            + unit.cross(attachment) * angle.sin()
            + unit * unit.dot(attachment) * (1.0 - angle.cos());
    }
    let (detail, _) = arc_policy(
        rotated,
        radial_force,
        arc_curvature_policy(radial_force, input.extents[1], minimum_arc),
        minimum_arc,
    );
    let blend = ((height / input.extents[0] - 0.3) * 8.0).clamp(0.0, 1.0);
    bent + (rotated * (1.0 - blend) + detail * blend)
}
