//! Front-aware screen projection and height-field ray picking.

use glam::{Vec2, Vec3};

use super::{ResolvedView, ScreenRay, ViewError, homogeneous_clip};

/// Number of interval halvings used to localise a height-field crossing.
const BISECTION_ITERATIONS: u32 = 16;

/// A world point projected to the screen, with the side of the eye it lies on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection {
    /// True when the point is strictly ahead of the plane through the eye perpendicular to the
    /// view direction. For a perspective lens this is exactly `clip.w > 0`; an orthographic
    /// lens has `w == 1` for every point, so the side is taken from the view-space depth.
    pub front: bool,
    /// Continuous top-left pixel coordinates, as `ResolvedView::world_to_screen`. Points
    /// outside the viewport or frustum are allowed.
    pub screen: Vec2,
    /// Raster depth, 0..1 between the near and far planes for points inside the frustum.
    pub depth: f32,
}

impl ResolvedView {
    /// Projects a world point and reports whether it lies in front of the eye.
    ///
    /// For `front == true` the result equals `world_to_screen`. A point behind the eye
    /// (`front == false`) is divided by `|w|` instead of `w`: `screen` and `depth` stay
    /// finite, and a point to the right of or above the view axis keeps its side of the
    /// viewport centre, so a caller can use `screen` as a direction towards the point. It
    /// is not a perspective image of that point. A point on the eye plane
    /// has no finite projection and returns `ViewError::PointAtInfinity`.
    pub fn project(&self, point: Vec3) -> Result<Projection, ViewError> {
        if !point.is_finite() {
            return Err(ViewError::InvalidWorldPoint);
        }
        let clip = homogeneous_clip(self.view_projection, point)?;
        let screen = self.ndc_to_screen(clip.truncate() / clip.w.abs())?;
        let view_depth = -(self.reconstruction_view * point.extend(1.0)).z;
        Ok(Projection {
            front: view_depth > 0.0,
            screen: screen.truncate(),
            depth: screen.z,
        })
    }
}

impl ScreenRay {
    /// Finds where the forward ray first meets a height field.
    ///
    /// Axes follow the Y-up controller convention: `height(x, z)` returns the surface
    /// height `y` at the horizontal position `(x, z)`, or `None` outside the field.
    ///
    /// The ray is sampled every `step_meters` from its origin up to `max_distance_meters`
    /// (the last sample lies exactly at the maximum). At the first sample at or below the
    /// surface whose predecessor was above it, the crossing is bisected 16 times, so the
    /// hit is located within `step_meters / 65536` along the ray. The returned point has the
    /// ray's `x`/`z` at the below-surface end of the final bracket and the surface height there.
    ///
    /// A sample where `height` returns `None` ends the bracket: the ray left the field, so a
    /// later below-surface sample cannot be bracketed until the ray is above the surface
    /// again. The march continues, so the field may resume. A bisection midpoint that falls
    /// in such a hole abandons that bracket the same way.
    ///
    /// Returns `None` when there is no crossing in range, when the origin is at or below the
    /// surface (the ray starts under the terrain, so a hit would be a back-face point that a
    /// cursor must not select), or when an input is non-finite, `step_meters <= 0` or
    /// `max_distance_meters < 0`. Does not allocate.
    pub fn pick_heightfield(
        &self,
        max_distance_meters: f32,
        step_meters: f32,
        height: impl Fn(f32, f32) -> Option<f32>,
    ) -> Option<Vec3> {
        if !self.origin_meters.is_finite()
            || !self.direction.is_finite()
            || !max_distance_meters.is_finite()
            || max_distance_meters < 0.0
            || !step_meters.is_finite()
            || step_meters <= 0.0
        {
            return None;
        }
        let at = |t: f32| self.origin_meters + self.direction * t;
        let surface = |t: f32| {
            let point = at(t);
            height(point.x, point.z).map(|h| (point.y, h))
        };
        let mut above_t = match surface(0.0) {
            Some((y, h)) if y <= h => return None,
            Some(_) => Some(0.0_f32),
            None => None,
        };
        let mut t = 0.0_f32;
        while t < max_distance_meters {
            let next = (t + step_meters).min(max_distance_meters);
            if next <= t {
                return None;
            }
            t = next;
            above_t = match surface(t) {
                None => None,
                Some((y, h)) if y > h => Some(t),
                Some(_) => {
                    if let Some(hit) = above_t.and_then(|lo| bisect(&at, &surface, lo, t)) {
                        return Some(hit);
                    }
                    None
                }
            };
        }
        None
    }
}

/// Narrows `[above, below]` to the surface crossing; `None` if the interior leaves the field.
fn bisect(
    at: &impl Fn(f32) -> Vec3,
    surface: &impl Fn(f32) -> Option<(f32, f32)>,
    mut above: f32,
    mut below: f32,
) -> Option<Vec3> {
    for _ in 0..BISECTION_ITERATIONS {
        let mid = 0.5 * (above + below);
        let (y, h) = surface(mid)?;
        if y > h {
            above = mid;
        } else {
            below = mid;
        }
    }
    let point = at(below);
    let (_, h) = surface(below)?;
    Some(Vec3::new(point.x, h, point.z))
}
