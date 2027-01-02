//! Each draw supplies its object transforms, each view supplies its camera properties, and
//! frame globals supply lighting and ambient defaults. Explicit global values take precedence
//! over these defaults. A blit has no camera or renderer, so it uses identity transforms.
//!
//! Matrices use the same column order as script properties. The view-projection matrix applies
//! the view, the supplied projection, then the clip conversion. With reversed depth, the eye
//! distance `1 / (depth * _ZBufferParams.z + _ZBufferParams.w)` gives the near plane at depth 1
//! and the far plane at 0. A projection without finite planes omits both depth parameter vectors.
//! A singular object or view matrix has no corresponding inverse property.
//!
//! A reflection reverses the cross product used to reconstruct a bitangent. The determinant sign
//! in `unity_WorldTransformParams.w` restores its handedness. Instanced draws lack an individual
//! object matrix here and use positive handedness.

use glam::{Mat4, Vec3, Vec4};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::properties::PropertyValue;

use super::camera::{clip_from_gl, projection, world_to_camera};
use crate::scene_light::{AMBIENT_SKY_IRRADIANCE, main_light_index};
use worldrunner_world_simulation::graphics::{CameraView, WorldLight};

pub const OBJECT_TO_WORLD: &str = "unity_ObjectToWorld";
pub const WORLD_TO_OBJECT: &str = "unity_WorldToObject";
pub const VIEW: &str = "unity_MatrixV";
pub const VIEW_INVERSE: &str = "unity_MatrixInvV";
pub const VIEW_PROJECTION: &str = "unity_MatrixVP";
pub const PROJECTION: &str = "glstate_matrix_projection";
pub const CAMERA_POSITION: &str = "_WorldSpaceCameraPos";
pub const MAIN_LIGHT_POSITION: &str = "_MainLightPosition";
pub const MAIN_LIGHT_COLOR: &str = "_MainLightColor";
pub const ORTHO_PARAMS: &str = "unity_OrthoParams";
pub const PROJECTION_PARAMS: &str = "_ProjectionParams";
/// Clip Y is negated by compiled stages before rasterization into bottom-first rows.
const SCREEN_Y_SIGN: f32 = -1.0;
/// A screen-position draw without camera clip planes still has a defined screen Y sign.
pub(super) const DEPTHLESS_PROJECTION_PARAMS: [f32; 4] = [SCREEN_Y_SIGN, 0.0, 0.0, 0.0];
pub const Z_BUFFER_PARAMS: &str = "_ZBufferParams";
pub const SCREEN_PARAMS: &str = "_ScreenParams";
pub const WORLD_TRANSFORM_PARAMS: &str = "unity_WorldTransformParams";
pub const SH_AR: &str = "unity_SHAr";
pub const SH_AG: &str = "unity_SHAg";
pub const SH_AB: &str = "unity_SHAb";
pub const SH_BR: &str = "unity_SHBr";
pub const SH_BG: &str = "unity_SHBg";
pub const SH_BB: &str = "unity_SHBb";
pub const SH_C: &str = "unity_SHC";
pub const SPEC_CUBE0_HDR: &str = "unity_SpecCube0_HDR";

/// A matrix is singular when its determinant is this small next to 1.
const SINGULAR: f32 = 1.0e-12;

/// The per-draw values of a draw whose object matrices the shader reads per instance from a
/// buffer: the sign of the matrix determinant is not known, so the handedness is positive.
#[must_use]
pub fn instanced_draw_layer() -> PropertyLayer {
    let mut layer = PropertyLayer::default();
    layer.values.set_static(
        WORLD_TRANSFORM_PARAMS,
        PropertyValue::Vector([0.0, 0.0, 0.0, 1.0]),
    );
    layer
}

/// The per-draw values of a renderer at `local_to_world`.
#[must_use]
pub fn draw_layer(local_to_world: &[f32; 16]) -> PropertyLayer {
    let matrix = Mat4::from_cols_array(local_to_world);
    let determinant = matrix.determinant();
    let mut layer = instanced_draw_layer();
    layer
        .values
        .set_static(OBJECT_TO_WORLD, PropertyValue::Matrix(*local_to_world));
    if determinant < 0.0 {
        layer.values.set_static(
            WORLD_TRANSFORM_PARAMS,
            PropertyValue::Vector([0.0, 0.0, 0.0, -1.0]),
        );
    }
    if determinant.abs() > SINGULAR {
        layer.values.set_static(
            WORLD_TO_OBJECT,
            PropertyValue::Matrix(matrix.inverse().to_cols_array()),
        );
    }
    layer
}

/// The values a blit with a material draws with. The blit's quad is in clip space (see
/// `adapter::blit_mesh`), so the pass places it with the identity as its object-to-world,
/// world-to-object and world-to-clip matrices. A blit has no renderer and no camera, so no other
/// layer holds them, and without them a vertex stage that multiplies its position by one packs a
/// zero matrix and puts every vertex at the origin.
///
/// `_ProjectionParams` holds -1 in its first component and 0 in the others, which are clip-plane
/// distances a blit does not have. A stage that maps its clip position to a texture coordinate as
/// `(x + w, y * _ProjectionParams.x + w) / 2` addresses its own texel only with -1. The compiled
/// stage negates the quad's clip y on the way out, and the target stores its rows bottom first
/// (see [`clip_from_gl`](super::camera::clip_from_gl)). Without the value every texel samples the
/// middle row.
#[must_use]
pub fn blit_layer() -> PropertyLayer {
    let mut layer = PropertyLayer::default();
    for name in [OBJECT_TO_WORLD, WORLD_TO_OBJECT, VIEW_PROJECTION] {
        layer
            .values
            .set_static(name, PropertyValue::Matrix(Mat4::IDENTITY.to_cols_array()));
    }
    layer.values.set(
        PROJECTION_PARAMS,
        PropertyValue::Vector(DEPTHLESS_PROJECTION_PARAMS),
    );
    layer
}

/// The values of a native camera render into a render texture of `size` pixels.
#[must_use]
pub fn camera_layer(view: &CameraView, size: [u32; 2]) -> PropertyLayer {
    let aspect = pixels(size[0]) / pixels(size[1]);
    view_layer(
        &world_to_camera(view),
        &projection(&view.settings, aspect),
        Some(size),
        Some(view.settings.half_height),
    )
}

/// The values of a view from the world to the camera `world_to_camera` and the OpenGL projection
/// `projection`, which a script sets as they are, drawn into a target of `size` pixels when one is
/// bound. `camera_half_height` is the orthographic half height of the camera the view belongs to,
/// which `unity_OrthoParams` keeps while the camera draws in perspective.
#[must_use]
pub(super) fn view_layer(
    world_to_camera: &Mat4,
    projection: &Mat4,
    size: Option<[u32; 2]>,
    camera_half_height: Option<f32>,
) -> PropertyLayer {
    let clip_projection = clip_from_gl() * *projection;
    let view_projection = clip_projection * *world_to_camera;
    let position: Vec4 = world_to_camera.inverse().w_axis;
    let mut layer = PropertyLayer::default();
    layer
        .values
        .set(VIEW, PropertyValue::Matrix(world_to_camera.to_cols_array()));
    layer.values.set(
        VIEW_PROJECTION,
        PropertyValue::Matrix(view_projection.to_cols_array()),
    );
    layer.values.set(
        PROJECTION,
        PropertyValue::Matrix(clip_projection.to_cols_array()),
    );
    layer.values.set(
        CAMERA_POSITION,
        PropertyValue::Vector([position.x, position.y, position.z, 0.0]),
    );
    layer.values.set(
        ORTHO_PARAMS,
        PropertyValue::Vector(ortho_params(projection, camera_half_height)),
    );
    if let Some((near, far)) = clip_planes(projection) {
        layer.values.set(
            PROJECTION_PARAMS,
            PropertyValue::Vector([SCREEN_Y_SIGN, near, far, far.recip()]),
        );
        layer.values.set(
            Z_BUFFER_PARAMS,
            PropertyValue::Vector([far / near - 1.0, 1.0, (far / near - 1.0) / far, far.recip()]),
        );
    }
    if world_to_camera.determinant().abs() > SINGULAR {
        layer.values.set(
            VIEW_INVERSE,
            PropertyValue::Matrix(world_to_camera.inverse().to_cols_array()),
        );
    }
    if let Some([width, height]) = size.map(|size| size.map(pixels)) {
        layer.values.set(
            SCREEN_PARAMS,
            PropertyValue::Vector([width, height, 1.0 + width.recip(), 1.0 + height.recip()]),
        );
    }
    layer
}

/// Puts vertices at the far plane for perspective projections and retains a tiny depth gradient
/// for orthographic projections so vertices behind the camera are clipped.
pub(super) fn pin_to_far_plane(
    layer: &mut PropertyLayer,
    world_to_camera: &Mat4,
    projection: &Mat4,
) {
    let flat = Mat4::from_scale(Vec3::new(1.0, 1.0, 0.0)) * clip_from_gl() * *projection;
    let flat = orthographic_far_plane(flat, projection);
    layer
        .values
        .set(PROJECTION, PropertyValue::Matrix(flat.to_cols_array()));
    layer.values.set(
        VIEW_PROJECTION,
        PropertyValue::Matrix((flat * *world_to_camera).to_cols_array()),
    );
}

/// Keeps orthographic sky vertices behind the eye outside the clip volume while staying far.
const ORTHOGRAPHIC_SKY_DEPTH_SCALE: f32 = 1.0e-12;

fn orthographic_far_plane(mut flat: Mat4, projection: &Mat4) -> Mat4 {
    if projection.row(3) == Vec4::W {
        // The tiny reversed-depth slope clips the rear half without moving visible sky from far.
        flat.z_axis.z = -ORTHOGRAPHIC_SKY_DEPTH_SCALE;
    }
    flat
}

/// A light's forward axis shorter than this points in no direction.
const SHORTEST_AXIS: f32 = 1.0e-6;

/// Adds the main light of `lights` to a layer as its fallback: `_MainLightPosition` is the unit
/// direction from a surface toward the light and `_MainLightColor` the light's colour times its
/// intensity, each with 0 in the fourth component. The main light is the one the retained scene
/// follows ([`main_light_index`]). With no directional light, or one whose forward axis has no
/// length, both stay missing. A name the layer already holds keeps its value.
///
/// A frame adds its light to the globals the script starts from, below every global the world or
/// the script sets, so a light the pipeline sets as a global replaces the host's at
/// the place in the frame where it sets it (see `Mapper::new`).
/// A default a shader declares for either name sits below the globals too (see
/// `split_below_globals`), so the host's light is not hidden by it.
pub fn add_main_light(layer: &mut PropertyLayer, lights: &[WorldLight]) {
    let Some(index) = main_light_index(lights.iter().map(|light| &light.settings)) else {
        return;
    };
    let light = &lights[index];
    let forward = Mat4::from_cols_array(&light.world_matrix).z_axis.truncate();
    let length = forward.length();
    if !length.is_finite() || length < SHORTEST_AXIS {
        return;
    }
    let toward = -forward / length;
    let [r, g, b, _] = light.settings.color;
    let intensity = light.settings.intensity;
    if layer.values.get(MAIN_LIGHT_POSITION).is_none() {
        layer.values.set(
            MAIN_LIGHT_POSITION,
            PropertyValue::Vector([toward.x, toward.y, toward.z, 0.0]),
        );
    }
    if layer.values.get(MAIN_LIGHT_COLOR).is_none() {
        layer.values.set(
            MAIN_LIGHT_COLOR,
            PropertyValue::Vector([r * intensity, g * intensity, b * intensity, 0.0]),
        );
    }
}

/// A neutral decode for `unity_SpecCube0_HDR`; available inputs do not define a
/// reflection-probe decode convention.
const NEUTRAL_SPEC_CUBE_HDR: [f32; 4] = [1.0, 1.0, 0.0, 0.0];

/// Adds the engine's default ambient lighting to a layer, for each name the layer holds no value
/// for: a flat ambient light of [`AMBIENT_SKY_IRRADIANCE`] in the fourth component of
/// `unity_SHAr`, `unity_SHAg` and `unity_SHAb`, zero in `unity_SHBr`, `unity_SHBg`, `unity_SHBb`
/// and `unity_SHC`, and (1, 1, 0, 0) in `unity_SpecCube0_HDR`.
///
/// This is an engine default for a frame in which nothing sets these names, and nothing more.
/// A world whose scene wrote an environment gets its ambient light from `add_environment`, which
/// packs the scene's probe; this flat ambient stands for a world that wrote none.
/// Without a fallback the packed coefficients would all be zero, eliminating ambient light.
///
/// A frame adds the default to the globals its script starts from, next to the main light (see
/// `Mapper::new`), so a global the world holds and a `SetGlobalVector` of the script replace it.
pub fn add_ambient(layer: &mut PropertyLayer) {
    let flat = [0.0, 0.0, 0.0, AMBIENT_SKY_IRRADIANCE];
    let defaults = [
        (SH_AR, flat),
        (SH_AG, flat),
        (SH_AB, flat),
        (SH_BR, [0.0; 4]),
        (SH_BG, [0.0; 4]),
        (SH_BB, [0.0; 4]),
        (SH_C, [0.0; 4]),
        (SPEC_CUBE0_HDR, NEUTRAL_SPEC_CUBE_HDR),
    ];
    for (name, value) in defaults {
        if layer.values.get(name).is_none() {
            layer.values.set(name, PropertyValue::Vector(value));
        }
    }
}

/// A side in pixels as a float. Sides above 65535 saturate, and no render texture reaches them.
fn pixels(side: u32) -> f32 {
    f32::from(u16::try_from(side).unwrap_or(u16::MAX))
}

/// The near and far plane distances of a conventional OpenGL projection, derived from its z row.
/// Returns `None` when either plane is non-finite or the far plane is zero. The far-plane result
/// inherits floating-point rounding from the projection matrix. An oblique projection rewrites
/// the row, so these values describe that row rather than the camera's original planes.
fn clip_planes(projection: &Mat4) -> Option<(f32, f32)> {
    let (scale, offset) = (projection.z_axis.z, projection.w_axis.z);
    let (near, far) = if orthographic_flag(projection) > 0.0 {
        ((offset + 1.0) / scale, (offset - 1.0) / scale)
    } else {
        (offset / (scale - 1.0), offset / (scale + 1.0))
    };
    (near.is_finite() && far.is_finite() && far.recip().is_finite()).then_some((near, far))
}

/// `unity_OrthoParams`: half width, half height, zero, and the projection kind. An orthographic
/// projection supplies both sizes through its x and y scales. A perspective projection can use
/// the owning camera's half height and the projection aspect when supplied; a view with no camera
/// size uses zero. The aspect is the ratio of the y scale to the x scale.
fn ortho_params(projection: &Mat4, camera_half_height: Option<f32>) -> [f32; 4] {
    let kind = orthographic_flag(projection);
    let (x_scale, y_scale) = (projection.x_axis.x, projection.y_axis.y);
    let half_height = if kind > 0.0 {
        y_scale.recip()
    } else {
        camera_half_height.unwrap_or(0.0)
    };
    let half_width = half_height * y_scale / x_scale;
    let finite = |value: f32| if value.is_finite() { value } else { 0.0 };
    [finite(half_width), finite(half_height), 0.0, kind]
}

/// 1 for a projection without a perspective divide, whose clip w does not depend on depth, and 0
/// for one with it.
fn orthographic_flag(projection: &Mat4) -> f32 {
    if projection.row(3).z.abs() < f32::MIN_POSITIVE {
        1.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::{PROJECTION, VIEW_PROJECTION, pin_to_far_plane, view_layer};
    use glam::{Mat4, Vec3, Vec4};

    fn pinned_matrix(view: &Mat4, projection: &Mat4, name: &str) -> Mat4 {
        let mut layer = view_layer(view, projection, None, None);
        pin_to_far_plane(&mut layer, view, projection);
        let value = layer.values.get(name).expect("pinned matrix is present");
        let worldrunner_render_program::properties::PropertyValue::Matrix(matrix) = value else {
            panic!("pinned matrix has matrix value");
        };
        Mat4::from_cols_array(matrix)
    }

    fn point_depth(matrix: &Mat4, point: Vec3) -> (f32, f32) {
        let clip = *matrix * point.extend(1.0);
        (clip.z, clip.w)
    }

    fn projection_point(view: &Mat4, point: Vec3, name: &str) -> Vec3 {
        if name == PROJECTION {
            (*view * point.extend(1.0)).truncate()
        } else {
            point
        }
    }

    fn orthographic_projection() -> Mat4 {
        Mat4::from_cols(
            Vec4::new(1.0, 0.0, 0.0, 0.0),
            Vec4::new(0.0, 1.0, 0.0, 0.0),
            Vec4::new(0.0, 0.0, -2.0 / 99.9, 0.0),
            Vec4::new(0.0, 0.0, -100.1 / 99.9, 1.0),
        )
    }

    #[test]
    fn orthographic_sky_matrices_keep_ahead_points_far_and_clip_behind_points() {
        let projection = orthographic_projection();
        let cases = [
            (
                Mat4::IDENTITY,
                Vec3::new(0.0, 0.0, -10.0),
                Vec3::new(0.0, 0.0, 10.0),
            ),
            (
                Mat4::from_translation(Vec3::new(-5000.0, 0.0, 0.0)),
                Vec3::new(5000.0, 0.0, -10.0),
                Vec3::new(5000.0, 0.0, 10.0),
            ),
            (
                Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2)
                    * Mat4::from_translation(Vec3::new(-5000.0, 0.0, 0.0)),
                Vec3::new(5010.0, 0.0, 0.0),
                Vec3::new(4990.0, 0.0, 0.0),
            ),
        ];
        for (view, ahead, behind) in cases {
            for name in [PROJECTION, VIEW_PROJECTION] {
                let matrix = pinned_matrix(&view, &projection, name);
                let ahead = projection_point(&view, ahead, name);
                let behind = projection_point(&view, behind, name);
                let (ahead_z, _) = point_depth(&matrix, ahead);
                let (behind_z, _) = point_depth(&matrix, behind);
                assert!((0.0..1.0e-6).contains(&ahead_z), "{name}: {ahead_z}");
                assert!(behind_z < 0.0, "{name}: {behind_z}");
            }
        }
    }

    #[test]
    fn perspective_sky_matrices_keep_zero_depth_and_clip_behind_by_negative_w() {
        let projection = glam::camera::rh::proj::opengl::perspective(
            std::f32::consts::FRAC_PI_2,
            1.0,
            0.1,
            100.0,
        );
        let view = Mat4::IDENTITY;
        for name in [PROJECTION, VIEW_PROJECTION] {
            let matrix = pinned_matrix(&view, &projection, name);
            let (ahead_z, _) = point_depth(&matrix, Vec3::new(0.0, 0.0, -10.0));
            let (behind_z, behind_w) = point_depth(&matrix, Vec3::new(0.0, 0.0, 10.0));
            assert_eq!(ahead_z.to_bits(), 0.0_f32.to_bits());
            assert_eq!(behind_z.to_bits(), 0.0_f32.to_bits());
            assert!(behind_w < 0.0);
        }
    }
}
