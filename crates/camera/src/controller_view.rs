//! Controller lens policies adapted to the common resolved camera.

use crate::{
    CameraLens, CameraPose, CameraState, CameraView, FreeFlyCamera, MAX_FOV_RADIANS,
    MIN_FOV_RADIANS, MIN_NEAR_PLANE_METERS, ResolvedView, RtsCamera, ViewConvention, ViewError,
    ViewHandedness, Viewport, finite_plane, resolved,
};
use glam::{DVec3, Mat4};

#[derive(Clone, Copy)]
struct ControllerView {
    eye: DVec3,
    forward: DVec3,
    vertical_fov_radians: f64,
    handedness: ViewHandedness,
}

fn normalized_aspect(aspect: f64) -> f64 {
    if aspect.is_finite() {
        aspect.max(0.01)
    } else {
        1.0
    }
}

fn resolve_controller_view(
    view: ControllerView,
    viewport: Viewport,
    aspect: f64,
    near_plane_meters: f64,
    far_plane_meters: f64,
) -> Result<ResolvedView, ViewError> {
    let aspect = normalized_aspect(aspect);
    let near = finite_plane(near_plane_meters, MIN_NEAR_PLANE_METERS).max(MIN_NEAR_PLANE_METERS);
    let far = finite_plane(far_plane_meters, near + 1.0).max(near + 1.0);
    resolved::resolve_with_aspect(
        &CameraState {
            pose: CameraPose {
                eye_meters: view.eye,
                forward: view.forward,
                up: DVec3::Y,
            },
            lens: CameraLens::Perspective {
                vertical_fov_radians: view
                    .vertical_fov_radians
                    .clamp(MIN_FOV_RADIANS, MAX_FOV_RADIANS),
                near_meters: near,
                far_meters: far,
            },
            viewport,
            convention: ViewConvention {
                handedness: view.handedness,
            },
        },
        aspect,
    )
}

fn camera_view(
    view: ControllerView,
    aspect: f64,
    near_plane_meters: f64,
    far_plane_meters: f64,
) -> CameraView {
    let result = resolve_controller_view(
        view,
        Viewport {
            width: 1,
            height: 1,
        },
        aspect,
        near_plane_meters,
        far_plane_meters,
    );
    CameraView {
        view_projection: result.map_or(Mat4::NAN, |view| view.view_projection_matrix()),
        position: view.eye.as_vec3(),
    }
}

impl FreeFlyCamera {
    fn controller_view(self) -> ControllerView {
        ControllerView {
            eye: self.position,
            forward: self.forward(),
            vertical_fov_radians: self.vertical_fov_radians,
            handedness: self.handedness,
        }
    }

    /// Resolves this controller through the shared CPU camera contract.
    pub fn resolved_view(
        self,
        viewport: Viewport,
        near: f64,
        far: f64,
    ) -> Result<ResolvedView, ViewError> {
        let aspect = f64::from(viewport.width) / f64::from(viewport.height);
        resolve_controller_view(self.controller_view(), viewport, aspect, near, far)
    }

    pub fn camera_view(
        self,
        aspect: f64,
        near_plane_meters: f64,
        far_plane_meters: f64,
    ) -> CameraView {
        camera_view(
            self.controller_view(),
            aspect,
            near_plane_meters,
            far_plane_meters,
        )
    }
}

impl RtsCamera {
    fn controller_view(self, aspect: f64) -> ControllerView {
        let aspect = normalized_aspect(aspect);
        let horizontal_fov = self.horizontal_fov_radians_for_aspect(aspect);
        let vertical_fov_radians = 2.0 * ((horizontal_fov * 0.5).tan() / aspect).atan();
        ControllerView {
            eye: self.eye(),
            forward: self.look_at() - self.eye(),
            vertical_fov_radians,
            handedness: self.handedness,
        }
    }

    /// Resolves this controller through the shared CPU camera contract.
    pub fn resolved_view(
        self,
        viewport: Viewport,
        near: f64,
        far: f64,
    ) -> Result<ResolvedView, ViewError> {
        let aspect = normalized_aspect(f64::from(viewport.width) / f64::from(viewport.height));
        resolve_controller_view(self.controller_view(aspect), viewport, aspect, near, far)
    }

    pub fn camera_view(
        self,
        aspect: f64,
        near_plane_meters: f64,
        far_plane_meters: f64,
    ) -> CameraView {
        let aspect = normalized_aspect(aspect);
        camera_view(
            self.controller_view(aspect),
            aspect,
            near_plane_meters,
            far_plane_meters,
        )
    }
}
