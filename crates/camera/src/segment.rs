//! Finite line segments and their intersections with spheres, boxes and triangles.
//!
//! A segment is not a ray: a shape that lies beyond the end point is not hit. All math is
//! f64 in whatever world frame the caller uses; the shapes and the segment must share it.
//!
//! Every query reports the first point where the segment meets the shape, as a parameter `t`
//! in `0..=1` (`0` at the start, `1` at the end). A segment that starts inside a solid shape
//! (sphere or box) reports `t = 0` at its start point. Shapes are solid, so entering is the
//! only event reported; a segment that starts inside never reports its exit.
//!
//! # Zero-length segments
//!
//! A segment whose end equals its start is a point. It hits a sphere or box exactly when
//! the point is inside or on the surface, with `t = 0`. It never hits a triangle, because a
//! point has no direction to cross a plane with.
//!
//! # Invalid shapes
//!
//! A shape with a non-finite coordinate, a negative or non-finite radius, or a box whose
//! minimum exceeds its maximum on any axis is empty, and a zero-area triangle has no
//! surface: queries return `None` instead of a hit. Segments themselves are validated once,
//! in [`Segment::new`].

use glam::DVec3;

use crate::ViewError;

/// The first point where a segment meets a shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmentHit {
    /// Position along the segment: `0` at the start point, `1` at the end point.
    pub t: f64,
    /// The hit position in the segment's frame.
    pub point: DVec3,
}

/// A segment's crossing of a triangle.
///
/// The normal is separate from [`SegmentHit`] because only a triangle has one that is
/// always defined: a segment that starts inside a sphere or box has no surface to report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TriangleHit {
    pub hit: SegmentHit,
    /// Unit normal of the triangle by winding: `(second - first) x (third - first)`,
    /// normalized. It is not flipped toward the segment, so the sign is the same however the
    /// segment arrives.
    pub normal: DVec3,
    /// True when the segment started on the side the normal points to (it travels against
    /// the normal). False for a hit on the back face, where a consumer that wants a normal
    /// facing the segment negates `normal`.
    pub front_face: bool,
}

/// A finite line segment between two finite points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    start: DVec3,
    end: DVec3,
}

impl Segment {
    /// A segment from `start` to `end`.
    ///
    /// # Errors
    /// [`ViewError::InvalidWorldPoint`] when either point is non-finite or the vector between
    /// them overflows.
    pub fn new(start: DVec3, end: DVec3) -> Result<Self, ViewError> {
        if !start.is_finite() || !end.is_finite() || !(end - start).is_finite() {
            return Err(ViewError::InvalidWorldPoint);
        }
        Ok(Self { start, end })
    }

    pub const fn start(&self) -> DVec3 {
        self.start
    }

    pub const fn end(&self) -> DVec3 {
        self.end
    }

    fn direction(&self) -> DVec3 {
        self.end - self.start
    }

    fn hit_at(&self, t: f64) -> SegmentHit {
        SegmentHit {
            t,
            point: self.start + self.direction() * t,
        }
    }

    /// The distance from `point` to the nearest point of the segment, ends included.
    ///
    /// A non-finite `point` gives a non-finite result.
    pub fn closest_distance_to_point(&self, point: DVec3) -> f64 {
        let direction = self.direction();
        let length_squared = direction.length_squared();
        let t = if length_squared == 0.0 {
            0.0
        } else {
            ((point - self.start).dot(direction) / length_squared).clamp(0.0, 1.0)
        };
        point.distance(self.start + direction * t)
    }

    /// The first point where the segment enters the sphere (surface contact counts).
    ///
    /// Returns `t = 0` when the start point is inside or on the sphere.
    pub fn intersect_sphere(&self, center: DVec3, radius: f64) -> Option<SegmentHit> {
        if !center.is_finite() || !radius.is_finite() || radius < 0.0 {
            return None;
        }
        let radius_squared = radius * radius;
        if self.start.distance_squared(center) <= radius_squared {
            return Some(self.hit_at(0.0));
        }
        let direction = self.direction();
        let length_squared = direction.length_squared();
        if length_squared == 0.0 {
            return None;
        }
        // Work from the closest approach of the supporting line: the entry point is half the
        // chord before it. This avoids the cancellation of the quadratic's discriminant.
        let closest_t = (center - self.start).dot(direction) / length_squared;
        let miss_squared = (self.start + direction * closest_t).distance_squared(center);
        if miss_squared > radius_squared {
            return None;
        }
        let half_chord_t = ((radius_squared - miss_squared) / length_squared).sqrt();
        let t = closest_t - half_chord_t;
        (0.0..=1.0).contains(&t).then(|| self.hit_at(t))
    }

    /// The first point where the segment enters the axis-aligned box `min..=max` (slab method;
    /// touching a face, edge or corner counts).
    ///
    /// Returns `t = 0` when the start point is inside or on the box.
    pub fn intersect_aabb(&self, min: DVec3, max: DVec3) -> Option<SegmentHit> {
        if !min.is_finite() || !max.is_finite() || !min.cmple(max).all() {
            return None;
        }
        let (start, direction) = (self.start.to_array(), self.direction().to_array());
        let (min, max) = (min.to_array(), max.to_array());
        let mut enter = 0.0_f64;
        let mut exit = 1.0_f64;
        for axis in 0..3 {
            if direction[axis] == 0.0 {
                // Parallel to this slab: inside it for the whole segment or never.
                if start[axis] < min[axis] || start[axis] > max[axis] {
                    return None;
                }
                continue;
            }
            let t_low = (min[axis] - start[axis]) / direction[axis];
            let t_high = (max[axis] - start[axis]) / direction[axis];
            enter = enter.max(t_low.min(t_high));
            exit = exit.min(t_low.max(t_high));
            if enter > exit {
                return None;
            }
        }
        Some(self.hit_at(enter))
    }

    /// Where the segment crosses the triangle `first`, `second`, `third` (Moller-Trumbore).
    /// The triangle is two-sided and its edges and corners count as inside.
    ///
    /// Returns `None` for a zero-length segment, a segment parallel to the triangle's plane
    /// (including one lying in it) and a zero-area triangle. See [`TriangleHit`] for the side
    /// convention.
    pub fn intersect_triangle(
        &self,
        first: DVec3,
        second: DVec3,
        third: DVec3,
    ) -> Option<TriangleHit> {
        if !first.is_finite() || !second.is_finite() || !third.is_finite() {
            return None;
        }
        let direction = self.direction();
        let first_edge = second - first;
        let second_edge = third - first;
        let area_normal = first_edge.cross(second_edge);
        let pivot = first_edge.dot(direction.cross(second_edge));
        // Relative threshold: a segment this close to parallel has no stable crossing, and a
        // zero-length segment or zero-area triangle makes the right side zero.
        if pivot.abs() <= f64::EPSILON * direction.length() * area_normal.length() {
            return None;
        }
        let inverse_pivot = 1.0 / pivot;
        let from_first = self.start - first;
        let weight_second = from_first.dot(direction.cross(second_edge)) * inverse_pivot;
        if !(0.0..=1.0).contains(&weight_second) {
            return None;
        }
        let start_cross = from_first.cross(first_edge);
        let weight_third = direction.dot(start_cross) * inverse_pivot;
        if weight_third < 0.0 || weight_second + weight_third > 1.0 {
            return None;
        }
        let t = second_edge.dot(start_cross) * inverse_pivot;
        if !(0.0..=1.0).contains(&t) {
            return None;
        }
        Some(TriangleHit {
            hit: self.hit_at(t),
            normal: area_normal.normalize(),
            front_face: pivot > 0.0,
        })
    }
}
