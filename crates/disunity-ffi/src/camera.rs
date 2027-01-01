//! Camera component settings: projection size, clip planes, clear mode and draw order.
use crate::{DisunityResult, callbacks::mutate, physics::component};
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, WorldError,
    graphics::{CameraBuffers, MAX_COLOR_TARGETS, RenderTextureId},
    presentation::{Camera, CameraClear, CameraFlags, Projection},
};

/// A camera's serialized settings. `clear_flags` uses Unity's `CameraClearFlags` values:
/// 1 Skybox, 2 SolidColor, 3 Depth, 4 Nothing. `orthographic` is 1 for an orthographic lens and 0
/// for a perspective one with `field_of_view` degrees; both sizes are kept. `culling_mask` is one
/// bit per layer, the viewport is a normalized rectangle, `depth_texture_mode` and `camera_type`
/// use Unity's flag values, and `target_texture` is the id of a world render texture (0 for the
/// screen; see `disunity_render_texture_create`). The id is stored as given and may be stale. A nonzero
/// `target_texture` replaces the camera's target buffers (`disunity_camera_target_buffers_write`); a
/// zero one leaves them as they are. Custom matrices have their own calls. Boolean settings are 0 or 1.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DisunityCamera {
    pub enabled: u32,
    pub clear_flags: u32,
    pub orthographic: u32,
    pub depth: i32,
    pub orthographic_size: f32,
    pub near: f32,
    pub far: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
    pub field_of_view: f32,
    pub target_texture: u64,
    pub culling_mask: u32,
    pub viewport_x: f32,
    pub viewport_y: f32,
    pub viewport_width: f32,
    pub viewport_height: f32,
    pub depth_texture_mode: u32,
    pub allow_hdr: u32,
    pub allow_msaa: u32,
    pub allow_dynamic_resolution: u32,
    pub use_occlusion_culling: u32,
    pub target_display: u32,
    pub camera_type: u32,
}

impl Default for DisunityCamera {
    /// The settings of a new camera component.
    fn default() -> Self {
        Self::from_native(Camera::default())
    }
}

impl DisunityCamera {
    fn from_native(camera: Camera) -> Self {
        let [r, g, b, a] = camera.background.map(|channel| channel as f32);
        let [viewport_x, viewport_y, viewport_width, viewport_height] = camera.viewport;
        let flag = |flag| u32::from(camera.flags.contains(flag));
        Self {
            enabled: u32::from(camera.enabled),
            clear_flags: camera.clear as u32,
            orthographic: u32::from(camera.projection == Projection::Orthographic),
            depth: camera.depth,
            orthographic_size: camera.half_height,
            near: camera.near,
            far: camera.far,
            r,
            g,
            b,
            a,
            field_of_view: camera.field_of_view,
            target_texture: camera.target_texture.map_or(0, RenderTextureId::to_bits),
            culling_mask: camera.culling_mask,
            viewport_x,
            viewport_y,
            viewport_width,
            viewport_height,
            depth_texture_mode: camera.depth_texture_mode,
            allow_hdr: flag(CameraFlags::HDR),
            allow_msaa: flag(CameraFlags::MSAA),
            allow_dynamic_resolution: flag(CameraFlags::DYNAMIC_RESOLUTION),
            use_occlusion_culling: flag(CameraFlags::OCCLUSION_CULLING),
            target_display: camera.target_display,
            camera_type: camera.camera_type,
        }
    }

    /// The camera these settings describe, keeping `current`'s custom matrices.
    fn to_native(self, current: Camera) -> Result<Camera, crate::errors::AbiError> {
        let projection = match self.orthographic {
            1 => Projection::Orthographic,
            0 => Projection::Perspective,
            _ => return Err("camera orthographic must be 0 or 1".into()),
        };
        let booleans = [
            self.enabled,
            self.allow_hdr,
            self.allow_msaa,
            self.allow_dynamic_resolution,
            self.use_occlusion_culling,
        ];
        if booleans.iter().any(|value| *value > 1) {
            return Err("camera boolean settings must be 0 or 1".into());
        }
        let clear =
            CameraClear::from_flags(self.clear_flags).ok_or("unknown camera clear flags")?;
        let flags = [
            (CameraFlags::HDR, self.allow_hdr),
            (CameraFlags::MSAA, self.allow_msaa),
            (
                CameraFlags::DYNAMIC_RESOLUTION,
                self.allow_dynamic_resolution,
            ),
            (CameraFlags::OCCLUSION_CULLING, self.use_occlusion_culling),
        ]
        .into_iter()
        .fold(current.flags, |flags, (flag, on)| flags.with(flag, on == 1));
        let camera = Camera {
            enabled: self.enabled == 1,
            projection,
            half_height: self.orthographic_size,
            field_of_view: self.field_of_view,
            near: self.near,
            far: self.far,
            clear,
            background: [self.r, self.g, self.b, self.a].map(f64::from),
            depth: self.depth,
            culling_mask: self.culling_mask,
            viewport: [
                self.viewport_x,
                self.viewport_y,
                self.viewport_width,
                self.viewport_height,
            ],
            depth_texture_mode: self.depth_texture_mode,
            flags,
            target_display: self.target_display,
            target_texture: (self.target_texture != 0)
                .then(|| RenderTextureId::from_bits(self.target_texture)),
            camera_type: self.camera_type,
            ..current
        };
        camera.validate()?;
        Ok(camera)
    }
}

pub(crate) fn camera(
    session: &crate::store::Session,
    handle: u64,
) -> Result<(ComponentHandle, Camera), crate::errors::AbiError> {
    let id = component(session, handle)?;
    match session.native.component(id)?.desc {
        ComponentDesc::Camera(camera) => Ok((id, camera)),
        _ => Err("component is not a Camera".into()),
    }
}

/// # Safety
/// Output is writable for one Camera record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_camera_read(
    world: u64,
    handle: u64,
    output: *mut DisunityCamera,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let (_, value) = camera(s, handle)?;
        // SAFETY: The caller guarantees `output` is writable for one camera record, and the null check above rejects null.
        unsafe { *output = DisunityCamera::from_native(value) };
        Ok(())
    })
}

/// Validates every setting before changing the camera. Custom matrices are left as they are.
/// # Safety
/// Value is readable for one Camera record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_camera_write(
    world: u64,
    handle: u64,
    value: *const DisunityCamera,
) -> DisunityResult {
    if value.is_null() {
        return DisunityResult::invalid_argument();
    }
    // SAFETY: The caller guarantees `value` is readable for one camera record, and the null check above rejects null.
    let value = unsafe { *value };
    mutate(world, |s| {
        let (id, current) = camera(s, handle)?;
        s.native
            .set_component(id, ComponentDesc::Camera(value.to_native(current)?))?;
        if value.target_texture != 0 {
            s.native.set_camera_buffers(id, None)?;
        }
        Ok(())
    })
}

const MATRIX_PROJECTION: u32 = 0;
const MATRIX_WORLD_TO_CAMERA: u32 = 1;

fn matrix_slot(
    camera: &mut Camera,
    kind: u32,
) -> Result<&mut Option<[f32; 16]>, crate::errors::AbiError> {
    match kind {
        MATRIX_PROJECTION => Ok(&mut camera.projection_matrix),
        MATRIX_WORLD_TO_CAMERA => Ok(&mut camera.world_to_camera),
        _ => Err("unknown camera matrix kind".into()),
    }
}

/// Reads a custom matrix as 16 column-major floats. `is_set` is 0, with `matrix` untouched, when
/// the camera derives that matrix from its settings and transform.
/// `kind` is 0 for the projection matrix and 1 for the world-to-camera matrix.
/// # Safety
/// `matrix` is writable for 16 floats and `is_set` for one `u32`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_camera_matrix_read(
    world: u64,
    handle: u64,
    kind: u32,
    matrix: *mut f32,
    is_set: *mut u32,
) -> DisunityResult {
    if matrix.is_null() || is_set.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let (_, mut value) = camera(s, handle)?;
        let slot = *matrix_slot(&mut value, kind)?;
        // SAFETY: The caller guarantees `is_set` is writable for one u32 and `matrix` for 16 floats; the null check above rejects both null pointers and the native matrix has 16 elements when present.
        unsafe {
            *is_set = u32::from(slot.is_some());
            if let Some(values) = slot {
                std::ptr::copy_nonoverlapping(values.as_ptr(), matrix, values.len());
            }
        }
        Ok(())
    })
}

/// Sets a custom matrix from 16 column-major floats, or clears it when `matrix` is null.
/// Nothing changes when a value is not finite. Frames reject a camera with a custom matrix.
/// # Safety
/// `matrix` is null or readable for 16 floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_camera_matrix_write(
    world: u64,
    handle: u64,
    kind: u32,
    matrix: *const f32,
) -> DisunityResult {
    let values = if matrix.is_null() {
        None
    } else {
        let mut values = [0.; 16];
        // SAFETY: The caller contract guarantees `matrix` is readable for 16 floats when non-null, and the null branch above excludes null.
        unsafe { std::ptr::copy_nonoverlapping(matrix, values.as_mut_ptr(), values.len()) };
        Some(values)
    };
    mutate(world, |s| {
        let (id, mut value) = camera(s, handle)?;
        *matrix_slot(&mut value, kind)? = values;
        value.validate()?;
        s.native.set_component(id, ComponentDesc::Camera(value))?;
        Ok(())
    })
}

/// Reads the buffers the camera draws into when its script set them with `SetTargetBuffers`.
/// `colors` is writable for 8 ids; `color_count` is 0, with `colors` and `depth` untouched, when the
/// camera has no target buffers. `depth` is 0 when the buffers have no depth texture.
/// # Safety
/// `colors` is writable for 8 ids, `color_count` and `depth` for one value each.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_camera_target_buffers_read(
    world: u64,
    handle: u64,
    colors: *mut u64,
    color_count: *mut u32,
    depth: *mut u64,
) -> DisunityResult {
    if colors.is_null() || color_count.is_null() || depth.is_null() {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let (id, _) = camera(s, handle)?;
        let Some(buffers) = s.native.camera_buffers(id) else {
            // SAFETY: The caller guarantees `color_count` is writable for one u32, and the null check above rejects null.
            unsafe { *color_count = 0 };
            return Ok(());
        };
        for (index, id) in buffers.colors().iter().enumerate() {
            // SAFETY: The caller guarantees `colors` has eight writable ids, the null check above rejects null, and CameraBuffers limits this list to eight entries.
            unsafe { *colors.add(index) = id.to_bits() };
        }
        // SAFETY: The caller guarantees `color_count` and `depth` are writable for one u32 and u64, and the null check above rejects both null pointers.
        unsafe {
            *color_count = buffers.colors().len() as u32;
            *depth = buffers.depth().map_or(0, RenderTextureId::to_bits);
        }
        Ok(())
    })
}

/// Sets the render textures the camera draws into: the color buffers of the `color_count` textures
/// at `colors` (1 to 8, none twice) in output order, and the depth buffer of the texture `depth`
/// (0 for none). Every id must name a live render texture. The camera's target texture is cleared,
/// as Unity's `SetTargetBuffers` replaces `targetTexture`. A `color_count` of 0 removes the buffers
/// and leaves the target texture as it is. Nothing changes when a value is refused.
/// # Safety
/// `colors` is readable for `color_count` ids, or null when the count is zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_camera_target_buffers_write(
    world: u64,
    handle: u64,
    colors: *const u64,
    color_count: u32,
    depth: u64,
) -> DisunityResult {
    let count = color_count as usize;
    if count > MAX_COLOR_TARGETS || (count > 0 && colors.is_null()) || (count == 0 && depth != 0) {
        return DisunityResult::invalid_argument();
    }
    let ids: Vec<RenderTextureId> = if count == 0 {
        Vec::new()
    } else {
        // SAFETY: `colors` is non-null for a nonzero count by the check above, and the caller guarantees `count` readable ids.
        unsafe { std::slice::from_raw_parts(colors, count) }
            .iter()
            .map(|bits| RenderTextureId::from_bits(*bits))
            .collect()
    };
    let depth = (depth != 0).then(|| RenderTextureId::from_bits(depth));
    mutate(world, |s| {
        let (id, _) = camera(s, handle)?;
        let buffers = if ids.is_empty() {
            None
        } else {
            Some(CameraBuffers::new(&ids, depth).map_err(WorldError::from)?)
        };
        s.native.set_camera_buffers(id, buffers)?;
        Ok(())
    })
}
