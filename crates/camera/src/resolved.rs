//! CPU camera contract shared by controllers, rasterization and screen queries.
//!
//! Inputs are in the caller's canonical metre space. No unit conversion or world-axis
//! swizzle occurs here. Matrices multiply column vectors, use non-reversed 0..1 depth,
//! and screen queries use top-left pixel coordinates at continuous pixel edges.

use glam::{DVec3, DVec4, Mat4, Vec2, Vec3, Vec4};

use crate::{ViewConvention, Viewport};

mod matrices;
mod queries;

pub use queries::Projection;

/// Eye and explicit forward/up directions. The resolver orthonormalizes the basis.
/// A planar camera must supply an up direction independent of its forward direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPose {
    pub eye_meters: DVec3,
    pub forward: DVec3,
    pub up: DVec3,
}

/// Lens dimensions in metres and radians. Orthographic size is half the vertical span.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraLens {
    Perspective {
        vertical_fov_radians: f64,
        near_meters: f64,
        far_meters: f64,
    },
    Orthographic {
        half_height_meters: f64,
        near_meters: f64,
        far_meters: f64,
    },
}

/// Complete inputs for one immutable resolved camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraState {
    pub pose: CameraPose,
    pub lens: CameraLens,
    pub viewport: Viewport,
    pub convention: ViewConvention,
}

/// Raster depth after homogeneous division.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthConvention {
    /// Near is zero and far is one; depth is not reversed.
    ZeroToOne,
}

/// Invalid camera inputs, unrepresentable transforms or invalid screen queries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewError {
    DegenerateViewport { width: u32, height: u32 },
    NonFinitePose,
    DegenerateDirection,
    DegenerateRoll,
    InvalidPerspectiveLens,
    InvalidOrthographicLens,
    SingularTransform,
    InvalidWorldPoint,
    InvalidScreenPoint,
    PointAtInfinity,
    ParallelRay,
    IntersectionBehindRay,
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DegenerateViewport { width, height } => {
                write!(f, "viewport {width}x{height} has a zero dimension")
            }
            Self::NonFinitePose => f.write_str("camera pose must be finite"),
            Self::DegenerateDirection => f.write_str("camera forward direction is undefined"),
            Self::DegenerateRoll => f.write_str("camera up direction does not constrain roll"),
            Self::InvalidPerspectiveLens => {
                f.write_str("perspective lens requires 0 < fov < pi and 0 < near < far")
            }
            Self::InvalidOrthographicLens => {
                f.write_str("orthographic lens requires positive half height and 0 <= near < far")
            }
            Self::SingularTransform => f.write_str(
                "camera transform or inverse is not representable as a finite GPU matrix",
            ),
            Self::InvalidWorldPoint => f.write_str("world point must be finite"),
            Self::InvalidScreenPoint => {
                f.write_str("screen point must be finite with depth in 0..=1")
            }
            Self::PointAtInfinity => f.write_str("point has no finite homogeneous projection"),
            Self::ParallelRay => f.write_str("ray is parallel to the plane"),
            Self::IntersectionBehindRay => {
                f.write_str("plane intersection is behind the ray origin")
            }
        }
    }
}

impl std::error::Error for ViewError {}

/// Coupled raster matrices, inverse and right-handed reconstruction matrices.
///
/// Reconstruction always uses a right-handed affine view. For the existing
/// DirectX-left-handed convention its projection mirrors clip X, preserving the
/// visible raster. Consumers must pair the reconstruction matrices from this value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedView {
    view: Mat4,
    projection: Mat4,
    view_projection: Mat4,
    inverse_view_projection: Mat4,
    query_inverse: glam::DMat4,
    reconstruction_view: Mat4,
    reconstruction_projection: Mat4,
    eye_meters: Vec3,
    clip_distances_meters: [f32; 2],
    viewport: Viewport,
    convention: ViewConvention,
}

impl ResolvedView {
    pub const fn view_matrix(&self) -> Mat4 {
        self.view
    }
    pub const fn projection_matrix(&self) -> Mat4 {
        self.projection
    }
    pub const fn view_projection_matrix(&self) -> Mat4 {
        self.view_projection
    }
    pub const fn inverse_view_projection_matrix(&self) -> Mat4 {
        self.inverse_view_projection
    }
    pub const fn reconstruction_view_matrix(&self) -> Mat4 {
        self.reconstruction_view
    }
    pub const fn reconstruction_projection_matrix(&self) -> Mat4 {
        self.reconstruction_projection
    }
    pub const fn eye_meters(&self) -> Vec3 {
        self.eye_meters
    }
    pub const fn clip_distances_meters(&self) -> [f32; 2] {
        self.clip_distances_meters
    }
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }
    pub const fn convention(&self) -> ViewConvention {
        self.convention
    }
    pub const fn depth_convention(&self) -> DepthConvention {
        DepthConvention::ZeroToOne
    }

    /// Retargets raster resolution and translates the projection by output-pixel offsets.
    /// The optical field of view and world basis are unchanged.
    pub fn with_raster_sample(
        mut self,
        viewport: Viewport,
        offset_pixels: [f32; 2],
    ) -> Result<Self, ViewError> {
        if viewport.width == 0 || viewport.height == 0 {
            return Err(ViewError::DegenerateViewport {
                width: viewport.width,
                height: viewport.height,
            });
        }
        let size = self.viewport_size();
        let offset = Vec2::from_array(offset_pixels) * Vec2::new(2.0, -2.0) / size;
        if !offset.is_finite() {
            return Err(ViewError::InvalidScreenPoint);
        }
        let shift = Mat4::from_translation(offset.extend(0.0));
        self.projection = shift * self.projection;
        self.reconstruction_projection = shift * self.reconstruction_projection;
        // The resolved product was rounded once from f64. Multiplying the rounded factors again
        // would change its last bits even for a zero offset.
        self.view_projection = shift * self.view_projection;
        self.inverse_view_projection = self.view_projection.inverse();
        self.query_inverse = self.view_projection.as_dmat4().inverse();
        if !self.view_projection.is_finite()
            || !self.inverse_view_projection.is_finite()
            || !self.query_inverse.is_finite()
            || !self.reconstruction_projection.is_finite()
        {
            return Err(ViewError::SingularTransform);
        }
        self.viewport = viewport;
        Ok(self)
    }

    /// Projects to continuous top-left pixel coordinates and 0..1 raster depth.
    /// Points outside the frustum are permitted; use `contains_point` for clipping.
    pub fn world_to_screen(&self, point: Vec3) -> Result<Vec3, ViewError> {
        if !point.is_finite() {
            return Err(ViewError::InvalidWorldPoint);
        }
        let ndc = homogeneous_point(self.view_projection, point)?;
        self.ndc_to_screen(ndc)
    }

    fn ndc_to_screen(&self, ndc: Vec3) -> Result<Vec3, ViewError> {
        let size = self.viewport_size();
        let screen = Vec3::new(
            (ndc.x + 1.0) * 0.5 * size.x,
            (1.0 - ndc.y) * 0.5 * size.y,
            ndc.z,
        );
        if !screen.is_finite() {
            return Err(ViewError::PointAtInfinity);
        }
        Ok(screen)
    }

    /// Unprojects continuous top-left pixels, including offscreen positions, using the f64
    /// query inverse and exact viewport dimensions. Depth is non-reversed and must be in `0..=1`.
    /// Nonfinite inputs or out-of-range depth return [`ViewError::InvalidScreenPoint`]. A zero
    /// homogeneous divisor or nonfinite f32 world coordinates return [`ViewError::PointAtInfinity`].
    pub fn screen_to_world(&self, point: Vec3) -> Result<Vec3, ViewError> {
        if !(0.0..=1.0).contains(&point.z) {
            return Err(ViewError::InvalidScreenPoint);
        }
        let near_h = self.query_near_homogeneous(point.truncate())?;
        query_world_point(near_h + f64::from(point.z) * self.query_inverse.z_axis)
    }

    fn query_near_homogeneous(&self, pixel: Vec2) -> Result<DVec4, ViewError> {
        if !pixel.is_finite() {
            return Err(ViewError::InvalidScreenPoint);
        }
        let ndc = DVec4::new(
            2.0 * f64::from(pixel.x) / f64::from(self.viewport.width) - 1.0,
            1.0 - 2.0 * f64::from(pixel.y) / f64::from(self.viewport.height),
            0.0,
            1.0,
        );
        Ok(self.query_inverse * ndc)
    }

    /// Tests all six homogeneous clip planes, rejecting nonfinite points.
    pub fn contains_point(&self, point: Vec3) -> bool {
        let clip = self.view_projection * point.extend(1.0);
        clip.is_finite()
            && clip.w > 0.0
            && clip.x.abs() <= clip.w
            && clip.y.abs() <= clip.w
            && clip.z >= 0.0
            && clip.z <= clip.w
    }

    /// Builds a unit ray originating on the near plane for either lens family.
    /// Its direction follows far minus near, even for offscreen pixels whose endpoints have
    /// opposite homogeneous divisor signs. It is computed before rounding the endpoints to f32,
    /// so finite endpoints that round to the same point can still define a ray.
    /// Nonfinite pixels return [`ViewError::InvalidScreenPoint`]. Either endpoint having a zero
    /// homogeneous divisor or nonfinite f32 world coordinates returns [`ViewError::PointAtInfinity`],
    /// as does an undefined direction.
    pub fn screen_ray(&self, pixel: Vec2) -> Result<ScreenRay, ViewError> {
        let near_h = self.query_near_homogeneous(pixel)?;
        let depth_axis = self.query_inverse.z_axis;
        let far_h = near_h + depth_axis;
        // Expand far minus near over the common denominator near_h.w * far_h.w.
        // Using the depth axis directly cancels the shared near term before rounding.
        let numerator = depth_axis.truncate() * near_h.w - near_h.truncate() * depth_axis.w;
        let origin_meters = query_world_point(near_h)?;
        query_world_point(far_h)?;
        let oriented = if near_h.w.is_sign_negative() == far_h.w.is_sign_negative() {
            numerator
        } else {
            -numerator
        };
        let direction = oriented
            .try_normalize()
            .ok_or(ViewError::PointAtInfinity)?
            .as_vec3();
        Ok(ScreenRay {
            origin_meters,
            direction,
        })
    }

    fn viewport_size(&self) -> Vec2 {
        Vec2::new(
            nearest_f32(self.viewport.width),
            nearest_f32(self.viewport.height),
        )
    }
}

/// The `f32` nearest to `value`. Both halves are exact, so only their sum rounds.
fn nearest_f32(value: u32) -> f32 {
    let [low, mid_low, mid_high, high] = value.to_le_bytes();
    f32::from(u16::from_le_bytes([mid_high, high])) * 65_536.0
        + f32::from(u16::from_le_bytes([low, mid_low]))
}

fn query_world_point(point_h: DVec4) -> Result<Vec3, ViewError> {
    let point = (point_h.truncate() / point_h.w).as_vec3();
    if point_h.w == 0.0 || !point.is_finite() {
        return Err(ViewError::PointAtInfinity);
    }
    Ok(point)
}

/// A unit world-space ray whose origin lies on the resolved near plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenRay {
    pub origin_meters: Vec3,
    pub direction: Vec3,
}

impl ScreenRay {
    /// Intersects the forward half-ray with a plane specified in canonical metres.
    pub fn intersect_plane(&self, point: Vec3, normal: Vec3) -> Result<Vec3, ViewError> {
        if !point.is_finite()
            || !normal.is_finite()
            || !self.origin_meters.is_finite()
            || !self.direction.is_finite()
        {
            return Err(ViewError::InvalidWorldPoint);
        }
        let normal = normal
            .as_dvec3()
            .try_normalize()
            .ok_or(ViewError::ParallelRay)?;
        let direction = self.direction.as_dvec3();
        let origin = self.origin_meters.as_dvec3();
        let denominator = direction.dot(normal);
        if denominator == 0.0 {
            return Err(ViewError::ParallelRay);
        }
        let distance = (point.as_dvec3() - origin).dot(normal) / denominator;
        if distance < 0.0 {
            return Err(ViewError::IntersectionBehindRay);
        }
        let intersection = (origin + direction * distance).as_vec3();
        if !intersection.is_finite() {
            return Err(ViewError::PointAtInfinity);
        }
        Ok(intersection)
    }
}

fn homogeneous_clip(matrix: Mat4, point: Vec3) -> Result<Vec4, ViewError> {
    let clip = matrix * point.extend(1.0);
    if !clip.is_finite() || clip.w == 0.0 {
        return Err(ViewError::PointAtInfinity);
    }
    Ok(clip)
}

fn homogeneous_point(matrix: Mat4, point: Vec3) -> Result<Vec3, ViewError> {
    let clip = homogeneous_clip(matrix, point)?;
    let point = clip.truncate() / clip.w;
    if !point.is_finite() {
        return Err(ViewError::PointAtInfinity);
    }
    Ok(point)
}

/// Resolves one validated, finite and invertible camera without changing world basis.
pub fn resolve(state: &CameraState) -> Result<ResolvedView, ViewError> {
    let aspect = f64::from(state.viewport.width) / f64::from(state.viewport.height);
    resolve_with_aspect(state, aspect)
}

pub(crate) fn resolve_with_aspect(
    state: &CameraState,
    aspect: f64,
) -> Result<ResolvedView, ViewError> {
    if state.viewport.width == 0 || state.viewport.height == 0 {
        return Err(ViewError::DegenerateViewport {
            width: state.viewport.width,
            height: state.viewport.height,
        });
    }
    matrices::resolve(state, aspect)
}
