//! Segment queries against axis-aligned boxes for 3D games.
//!
//! Distances are metres. The service has no up axis, no gravity and returns no normals, so
//! boxes and segments may be given in any Cartesian frame the caller uses consistently for
//! both. Every box corner and segment endpoint lies within `±COORDINATE_LIMIT`.

use glam::DVec3;

/// Bound on every box corner and segment endpoint, per axis, in metres (2^40). It keeps every
/// value the ray-box test computes finite, which is what keeps that test free of panics.
pub const COORDINATE_LIMIT: f64 = 1_099_511_627_776.0;

/// Smallest allowed largest-magnitude component of `end - start`, in metres (2^-30).
/// Smaller non-zero components of a segment are stored as zero.
pub const MIN_SEGMENT_AXIS: f64 = 1.0 / 1_073_741_824.0;

/// Axis-aligned box, stored as centre and half extents.
///
/// The box the service queries is `[c - h, c + h]` per axis, computed in f64 from the stored
/// `c = (min + max) * 0.5` and `h = (max - min) * 0.5`. Where those sums round, each end may
/// differ from its corner by about one ulp of the larger corner magnitude on that axis, in
/// either direction: the box can reach past a corner or stop short of it. It equals
/// `[min, max]` when the sums are exact, as they are for corners widened from ship-scale f32
/// values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Box3 {
    center: DVec3,
    half_extents: DVec3,
}

impl Box3 {
    /// Rejects non-finite corners (`NonFiniteBox`), `min > max` on any axis (`InvertedBox`)
    /// and a corner outside `±COORDINATE_LIMIT` (`OutOfRange`), in that order.
    /// Stores `(min + max) * 0.5` and `(max - min) * 0.5`.
    pub fn try_from_min_max(min: DVec3, max: DVec3) -> Result<Self, Physics3dError> {
        if !min.is_finite() || !max.is_finite() {
            return Err(Physics3dError::NonFiniteBox);
        }
        if min.cmpgt(max).any() {
            return Err(Physics3dError::InvertedBox);
        }
        if !within_limit(min) || !within_limit(max) {
            return Err(Physics3dError::OutOfRange);
        }
        Ok(Self {
            center: (min + max) * 0.5,
            half_extents: (max - min) * 0.5,
        })
    }
}

/// A validated segment from `start` to `start + delta`.
///
/// Every component of `delta` smaller than `MIN_SEGMENT_AXIS` in magnitude, including a
/// subnormal and `-0.0`, is stored as `+0.0`. That moves the end by less than 2^-30 m on that
/// axis, and it keeps every value the box test computes finite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    start: DVec3,
    delta: DVec3,
}

impl Segment {
    /// Checks, in order: non-finite endpoints (`NonFiniteSegment`), endpoints outside
    /// `±COORDINATE_LIMIT` (`OutOfRange`), and a largest `|end - start|` component below
    /// `MIN_SEGMENT_AXIS` (`DegenerateSegment`). Then stores the small components as `+0.0`.
    pub fn try_new(start: DVec3, end: DVec3) -> Result<Self, Physics3dError> {
        if !start.is_finite() || !end.is_finite() {
            return Err(Physics3dError::NonFiniteSegment);
        }
        if !within_limit(start) || !within_limit(end) {
            return Err(Physics3dError::OutOfRange);
        }
        let delta = end - start;
        let small = delta.abs().cmplt(DVec3::splat(MIN_SEGMENT_AXIS));
        if small.all() {
            return Err(Physics3dError::DegenerateSegment);
        }
        Ok(Self {
            start,
            delta: DVec3::select(small, DVec3::ZERO, delta),
        })
    }
}

fn within_limit(point: DVec3) -> bool {
    point.abs().max_element() <= COORDINATE_LIMIT
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Physics3dError {
    #[error("box corners must be finite")]
    NonFiniteBox,
    #[error("box min must not exceed max on any axis")]
    InvertedBox,
    #[error("coordinates must lie within ±COORDINATE_LIMIT")]
    OutOfRange,
    #[error("segment endpoints must be finite")]
    NonFiniteSegment,
    #[error("segment is shorter than MIN_SEGMENT_AXIS on every axis")]
    DegenerateSegment,
}

#[cfg(test)]
mod tests;
