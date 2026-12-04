//! Converts the object matrices and the camera of a presented frame into scene space.
//!
//! The presentation already puts both in the frame's view basis (Z up, left handed), the basis
//! the player's mesh vertices are drawn in once their object matrix is applied, so the matrix
//! converts to the scene's own placement without a further basis change.

use worldrunner_camera::{CameraLens, CameraState};
use worldrunner_render_plan::{SceneCamera, SceneTransform, SceneValidationError};
use worldrunner_render_scene::CameraPose;
use worldrunner_scene_viewer::OrbitLimits;

use crate::player_meshes::round_to_i64;

const MILLIMETERS_PER_METER: f64 = 1_000.0;
/// Columns shorter than this have no direction to turn.
const MIN_SCALE: f64 = 1.0e-9;
/// The distance ahead of the eye that the orbit centres on when the view meets no ground.
const LEVEL_TARGET_METERS: f64 = 10.0;
const MIN_TARGET_METERS: f64 = 1.0;
const MAX_TARGET_METERS: f64 = 100_000.0;
/// The steepest angle the orbit target may sit above or below the eye. The orbit refuses poses
/// past its elevation limit, so a steeper view looks from further out instead.
const MAX_VIEW_ELEVATION: f64 = 1.4;

type Vec3 = [f64; 3];

fn length(a: Vec3) -> f64 {
    glam::DVec3::from_array(a).length()
}

/// Preserves the object's signed linear basis and translation without a basis change.
pub fn scene_transform(matrix: &[f32; 16]) -> Result<SceneTransform, SceneValidationError> {
    SceneTransform::from_matrix(glam::Mat4::from_cols_array(matrix), MILLIMETERS_PER_METER)
}

/// Why a camera cannot be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CameraError {
    #[error("the viewer draws a perspective camera and this one is orthographic")]
    Orthographic,
    #[error("the camera holds a value beyond the scene's range")]
    OutOfRange,
}

/// The orbit the player window's navigation keeps within: from 100 mm to a million metres away,
/// looking up or down at most 1.45 radians.
#[must_use]
pub fn orbit_limits() -> OrbitLimits {
    OrbitLimits {
        min_distance_millimeters: 100.0,
        max_distance_millimeters: 1.0e9,
        min_elevation_radians: -1.45,
        max_elevation_radians: 1.45,
    }
}

/// The scene pose and lens of a presented camera. The scene's orbit needs a point to turn about,
/// which a camera does not have: it is where the view meets the ground plane at height zero when
/// the camera looks down at it from above, otherwise ten metres ahead. A view steeper than the
/// orbit allows is centred further along the horizontal, so the orbit accepts the pose.
pub fn scene_camera(state: &CameraState) -> Result<(CameraPose, SceneCamera), CameraError> {
    let CameraLens::Perspective {
        vertical_fov_radians,
        near_meters,
        far_meters,
    } = state.lens
    else {
        return Err(CameraError::Orthographic);
    };
    let eye = state.pose.eye_meters;
    let eye = [eye.x, eye.y, eye.z];
    let forward = state.pose.forward;
    let forward = [forward.x, forward.y, forward.z];
    let norm = length(forward);
    if !(norm.is_finite() && norm > MIN_SCALE) || eye.iter().any(|part| !part.is_finite()) {
        return Err(CameraError::OutOfRange);
    }
    let target = view_target(eye, forward.map(|part| part / norm));
    let millimeters = |point: Vec3| {
        let mut out = [0; 3];
        for (slot, part) in out.iter_mut().zip(point) {
            *slot = round_to_i64(part * MILLIMETERS_PER_METER).ok_or(CameraError::OutOfRange)?;
        }
        Ok::<_, CameraError>(out)
    };
    let pose = CameraPose {
        eye_millimeters: millimeters(eye)?,
        target_millimeters: millimeters(target)?,
    };
    Ok((
        pose,
        scene_lens(vertical_fov_radians, near_meters, far_meters)?,
    ))
}

/// The point the orbit centres on for an eye looking along the unit vector `forward`.
fn view_target(eye: Vec3, forward: Vec3) -> Vec3 {
    let ground_hit = (forward[2] < -0.01 && eye[2] > 0.0).then(|| eye[2] / -forward[2]);
    let distance = ground_hit
        .unwrap_or(LEVEL_TARGET_METERS)
        .clamp(MIN_TARGET_METERS, MAX_TARGET_METERS);
    let mut target = [0, 1, 2].map(|axis| eye[axis] + forward[axis] * distance);
    let rise = (target[2] - eye[2]).abs();
    let reach = (target[0] - eye[0]).hypot(target[1] - eye[1]);
    let needed = rise / MAX_VIEW_ELEVATION.tan();
    if reach < needed {
        let heading = if reach > MIN_SCALE {
            [(target[0] - eye[0]) / reach, (target[1] - eye[1]) / reach]
        } else {
            [0.0, 1.0]
        };
        target[0] = eye[0] + heading[0] * needed;
        target[1] = eye[1] + heading[1] * needed;
    }
    target
}

fn scene_lens(fov_radians: f64, near: f64, far: f64) -> Result<SceneCamera, CameraError> {
    let whole = |value: f64, low: i64, high: i64| {
        round_to_i64(value)
            .map(|rounded| rounded.clamp(low, high))
            .and_then(|clamped| u32::try_from(clamped).ok())
            .ok_or(CameraError::OutOfRange)
    };
    let widest = i64::from(u32::MAX);
    let near_plane = whole(near * MILLIMETERS_PER_METER, 1, widest - 1)?;
    let far_plane = whole(far * MILLIMETERS_PER_METER, 1, widest)?.max(near_plane + 1);
    Ok(SceneCamera {
        vertical_fov_millidegrees: whole(fov_radians.to_degrees() * 1_000.0, 1, 179_999)?,
        near_plane_millimeters: near_plane,
        far_plane_millimeters: far_plane,
    })
}

#[cfg(test)]
#[path = "scene_transform_tests.rs"]
mod tests;
