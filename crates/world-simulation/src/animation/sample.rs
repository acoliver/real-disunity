//! Sampling curves and clips at a time.

use glam::{DQuat, DVec3, Quat, Vec3};

use super::{AnimationClip, Curve, CurveTarget, Key};
use crate::LocalTransform;

impl Curve {
    /// The curve's value at `time`: the first key's value before it, the last key's after it,
    /// and between two keys the cubic Hermite segment their values and slopes define.
    pub(super) fn sample(&self, time: f64) -> Option<f64> {
        let keys = &self.keys;
        let first = keys.first()?;
        let last = keys.last()?;
        if time <= f64::from(first.time) {
            return Some(f64::from(first.value));
        }
        if time >= f64::from(last.time) {
            return Some(f64::from(last.value));
        }
        let right = keys.partition_point(|key| f64::from(key.time) <= time);
        Some(segment(&keys[right - 1], &keys[right], time))
    }
}

fn segment(left: &Key, right: &Key, time: f64) -> f64 {
    let v0 = f64::from(left.value);
    let v1 = f64::from(right.value);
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
    // Slopes of +/-f32::MAX turn the segment's terms non-finite, so a segment
    // with a huge slope falls back to a straight line between the key values.
    // The bound is far above any slope a curve with ordinary keys would use.
    if left.out_slope.abs() > 1.0e6 || right.in_slope.abs() > 1.0e6 {
        return v0 + (v1 - v0) * ((time - f64::from(left.time)) / span);
    }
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

fn sampled_channels<const N: usize>(
    curves: &[Option<Curve>; N],
    time: f64,
    current: [f32; N],
) -> Option<[f64; N]> {
    let mut sampled = current.map(f64::from);
    for (index, curve) in curves.iter().enumerate() {
        if let Some(curve) = curve {
            sampled[index] = curve.sample(time)?;
        }
    }
    Some(sampled)
}

fn vector(curves: &[Option<Curve>; 3], time: f64, current: Vec3) -> Option<Vec3> {
    sampled_channels(curves, time, current.to_array())
        .map(|sampled| DVec3::from_array(sampled).as_vec3())
}

/// The normalized quaternion the authored channels and current rotation give at `time`.
/// A channel with no curve keeps the current rotation's component up to scale: the
/// unanimated components are scaled so the assembled quaternion is already unit length,
/// which keeps the animated components at their sampled values and makes a repeated
/// evaluation at the same time a fixed point. When no channel is animated the current
/// rotation is returned unchanged, so a paused evaluation does not drift.
fn rotation(curves: &[Option<Curve>; 4], time: f64, current: Quat) -> Option<Quat> {
    if curves.iter().all(Option::is_none) {
        return Some(current);
    }
    let current = current.to_array();
    let sampled = sampled_channels(curves, time, current)?;
    let (animated_sq, unanimated_sq) =
        curves
            .iter()
            .zip(&sampled)
            .fold((0.0, 0.0), |(animated, unanimated), (curve, value)| {
                if curve.is_some() {
                    (animated + value * value, unanimated)
                } else {
                    (animated, unanimated + value * value)
                }
            });
    if unanimated_sq > f64::EPSILON && animated_sq < 1.0 {
        let scale = (1.0 - animated_sq).sqrt() / unanimated_sq.sqrt();
        let mut assembled = sampled;
        for (value, curve) in assembled.iter_mut().zip(curves) {
            if curve.is_none() {
                *value *= scale;
            }
        }
        return Some(
            DQuat::from_xyzw(assembled[0], assembled[1], assembled[2], assembled[3]).as_quat(),
        );
    }
    let [x, y, z, w] = sampled;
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
            let Some(translation) = vector(curves, time, value.translation) else {
                return false;
            };
            value.translation = translation;
        }
        CurveTarget::Scale(curves) => match vector(curves, time, value.scale) {
            Some(scale) => value.scale = scale,
            None => return false,
        },
        CurveTarget::Rotation(curves) => match rotation(curves, time, value.rotation) {
            Some(rotation) => value.rotation = rotation,
            None => return false,
        },
    }
    true
}
