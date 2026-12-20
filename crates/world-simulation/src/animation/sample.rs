//! Sampling curves and clips at a time.

use glam::{DQuat, DVec3, Quat, Vec3};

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
    let (v0, v1) = (f64::from(left.value), f64::from(right.value));
    if left.out_slope.is_infinite() || right.in_slope.is_infinite() {
        return v0;
    }
    let span = f64::from(right.time) - f64::from(left.time);
    let s = (time - f64::from(left.time)) / span;
    let (s2, s3) = (s * s, s * s * s);
    (2.0 * s3 - 3.0 * s2 + 1.0) * v0
        + (s3 - 2.0 * s2 + s) * span * f64::from(left.out_slope)
        + (-2.0 * s3 + 3.0 * s2) * v1
        + (s3 - s2) * span * f64::from(right.in_slope)
}

fn vector(curves: &[Curve; 3], time: f64) -> Vec3 {
    DVec3::new(
        curves[0].sample(time),
        curves[1].sample(time),
        curves[2].sample(time),
    )
    .as_vec3()
}

/// The normalized quaternion the four curves give at `time`, or `None` when it has no length.
fn rotation(curves: &[Curve; 4], time: f64) -> Option<Quat> {
    let [x, y, z, w] = curves.each_ref().map(|curve| curve.sample(time));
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
        CurveTarget::Translation(curves) => value.translation = vector(curves, time),
        CurveTarget::Scale(curves) => value.scale = vector(curves, time),
        CurveTarget::Rotation(curves) => match rotation(curves, time) {
            Some(rotation) => value.rotation = rotation,
            None => return false,
        },
    }
    true
}
