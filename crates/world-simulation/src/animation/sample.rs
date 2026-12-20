//! Sampling curves and clips at a time.

use glam::{DQuat, Quat, Vec3};

use super::{AnimationClip, Curve, CurveTarget, Key};
use crate::LocalTransform;

impl Curve {
    /// The curve's value at `time`: the first key's value before it, the last key's after it,
    /// and between two keys the cubic Hermite segment their values and slopes define.
    pub(super) fn sample(&self, time: f64) -> f64 {
        let keys = &self.keys;
        let first = keys.first().expect("validated curves have keys");
        let last = keys.last().expect("validated curves have keys");
        if time <= f64::from(first.time) {
            return f64::from(first.value);
        }
        if time >= f64::from(last.time) {
            return f64::from(last.value);
        }
        let right = keys.partition_point(|key| f64::from(key.time) <= time);
        segment(&keys[right - 1], &keys[right], time)
    }
}

fn segment(left: &Key, right: &Key, time: f64) -> f64 {
    let v0 = f64::from(left.value);
    if left.out_slope.is_infinite() || right.in_slope.is_infinite() {
        return v0;
    }
    let span = f64::from(right.time) - f64::from(left.time);
    let weighted_out = matches!(
        left.weighted_mode,
        super::WeightedMode::Out | super::WeightedMode::Both
    );
    let weighted_in = matches!(
        right.weighted_mode,
        super::WeightedMode::In | super::WeightedMode::Both
    );
    if weighted_out || weighted_in {
        return weighted_segment(left, right, time, span, weighted_out, weighted_in);
    }
    hermite(left, right, time, span)
}

fn hermite(left: &Key, right: &Key, time: f64, span: f64) -> f64 {
    let (v0, v1) = (f64::from(left.value), f64::from(right.value));
    let s = (time - f64::from(left.time)) / span;
    let (s2, s3) = (s * s, s * s * s);
    (2.0 * s3 - 3.0 * s2 + 1.0) * v0
        + (s3 - 2.0 * s2 + s) * span * f64::from(left.out_slope)
        + (-2.0 * s3 + 3.0 * s2) * v1
        + (s3 - s2) * span * f64::from(right.in_slope)
}

fn weighted_segment(
    left: &Key,
    right: &Key,
    time: f64,
    span: f64,
    weighted_out: bool,
    weighted_in: bool,
) -> f64 {
    let out_weight = if weighted_out {
        f64::from(left.out_weight)
    } else {
        1.0 / 3.0
    };
    let in_weight = if weighted_in {
        f64::from(right.in_weight)
    } else {
        1.0 / 3.0
    };
    let x = [
        f64::from(left.time),
        f64::from(left.time) + span * out_weight,
        f64::from(right.time) - span * in_weight,
        f64::from(right.time),
    ];
    let y = [
        f64::from(left.value),
        f64::from(left.value) + span * out_weight * f64::from(left.out_slope),
        f64::from(right.value) - span * in_weight * f64::from(right.in_slope),
        f64::from(right.value),
    ];
    let parameter = solve_bezier_time(x, time);
    bezier(y, parameter)
}

fn solve_bezier_time(points: [f64; 4], time: f64) -> f64 {
    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..48 {
        let middle = (low + high) * 0.5;
        if bezier(points, middle) < time {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) * 0.5
}

fn bezier(points: [f64; 4], t: f64) -> f64 {
    let inverse = 1.0 - t;
    inverse.powi(3) * points[0]
        + 3.0 * inverse.powi(2) * t * points[1]
        + 3.0 * inverse * t.powi(2) * points[2]
        + t.powi(3) * points[3]
}

fn vector(curves: &[Option<Curve>; 3], time: f64, current: Vec3) -> Vec3 {
    let mut values = current.to_array();
    for (value, curve) in values.iter_mut().zip(curves) {
        if let Some(curve) = curve {
            *value = curve.sample(time) as f32;
        }
    }
    Vec3::from_array(values)
}

/// The normalized quaternion the authored channels and current rotation give at `time`.
fn rotation(curves: &[Option<Curve>; 4], time: f64, current: Quat) -> Option<Quat> {
    let mut values = current.to_array().map(f64::from);
    for (value, curve) in values.iter_mut().zip(curves) {
        if let Some(curve) = curve {
            *value = curve.sample(time);
        }
    }
    let [x, y, z, w] = values;
    let quat = DQuat::from_xyzw(x, y, z, w);
    let length = quat.length();
    (length > f64::EPSILON && length.is_finite()).then(|| (quat / length).as_quat())
}

impl AnimationClip {
    /// The time inside the clip that state time `time` reads: wrapped into the length for a
    /// looping clip, held between 0 and the length otherwise.
    pub(super) fn local_time(&self, time: f64) -> f64 {
        let length = f64::from(self.length);
        if length <= 0.0 {
            0.0
        } else {
            match self.wrap {
                super::WrapMode::Clamp => time.clamp(0.0, length),
                super::WrapMode::Loop => time.rem_euclid(length),
                super::WrapMode::PingPong => {
                    let cycle = time.rem_euclid(length * 2.0);
                    if cycle <= length {
                        cycle
                    } else {
                        length * 2.0 - cycle
                    }
                }
            }
        }
    }
}

/// Writes the channel `target` samples at `time` into `value`. `false` when a rotation has no
/// length and was left as it was.
pub(super) fn apply(target: &CurveTarget, time: f64, value: &mut LocalTransform) -> bool {
    match target {
        CurveTarget::Translation(curves) => {
            value.translation = vector(curves, time, value.translation)
        }
        CurveTarget::Scale(curves) => value.scale = vector(curves, time, value.scale),
        CurveTarget::Rotation(curves) => match rotation(curves, time, value.rotation) {
            Some(rotation) => value.rotation = rotation,
            None => return false,
        },
    }
    true
}
