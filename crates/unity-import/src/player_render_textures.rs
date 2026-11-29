//! Render textures that the resource container, materials and script fields reference, as plan
//! assets.
//!
//! A render texture plans once, whoever references it: its size, formats, sample count, mip
//! settings and sampler, and the serialized file and object it is. A resource plan and a scene
//! plan that reference the same object each plan it with the same `file` and `path_id`, and the
//! engine builds one texture for them, so a scene camera draws into the texture a resource
//! prefab's image shows. A render texture that does not decode is an error entry, and a
//! reference to it binds `null`.

use std::path::Path;

use serde::Serialize;
use worldrunner_unity_serialized::{object::PPtr, render_texture::RenderTexture};

use crate::{
    player_files::PlayerFiles,
    player_resources::{ObjectKey, ResourceAsset},
    player_shader_refs::file_name,
};

/// A planned render texture. `depth_format` is the `GraphicsFormat` of the depth buffer (0 for
/// none) and `color_format` that of the color buffer; `dimension`, `filter_mode` and the wrap
/// modes are the engine's enum values. `file` and `path_id` name the serialized object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlanRenderTexture {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub depth_format: i32,
    pub color_format: i32,
    pub anti_aliasing: i32,
    pub mip_maps: bool,
    pub generate_mips: bool,
    pub dimension: i32,
    pub filter_mode: i32,
    pub aniso_level: i32,
    pub wrap_u: i32,
    pub wrap_v: i32,
    pub wrap_w: i32,
    pub file: String,
    pub path_id: i64,
}

/// The plan of the decoded render texture `key` of a player whose data directory is `data_dir`.
pub(crate) fn render_texture_asset(
    data_dir: &Path,
    key: &ObjectKey,
    texture: RenderTexture,
) -> PlanRenderTexture {
    let (file, path_id) = key;
    PlanRenderTexture {
        name: texture.name,
        width: texture.width,
        height: texture.height,
        depth_format: texture.depth_stencil_format,
        color_format: texture.color_format,
        anti_aliasing: texture.anti_aliasing,
        mip_maps: texture.mip_map,
        generate_mips: texture.generate_mips,
        dimension: texture.dimension,
        filter_mode: texture.filter_mode,
        aniso_level: texture.aniso,
        wrap_u: texture.wrap[0],
        wrap_v: texture.wrap[1],
        wrap_w: texture.wrap[2],
        file: file_name(data_dir, file),
        path_id: *path_id,
    }
}

/// Decodes the render texture object `key`, or says why it does not.
pub(crate) fn decode_render_texture(
    files: &mut PlayerFiles,
    key: &ObjectKey,
) -> Result<RenderTexture, String> {
    let (file, path_id) = key;
    files
        .open_path(file)
        .and_then(|open| open.decode(*path_id))
        .map_err(|error| error.to_string())
}

/// Why a reference to a render texture that did not plan is left out.
pub(crate) fn unplanned_reference(pptr: PPtr, cause: &str) -> String {
    format!(
        "references render texture object {} of file {}, which did not plan: {cause}",
        pptr.path_id, pptr.file_id
    )
}

/// The plan asset for the render texture `key` as decoded, or an error entry naming the object
/// and the cause. The error is also added to `differences`.
pub(crate) fn plan_render_texture(
    data_dir: &Path,
    key: &ObjectKey,
    decoded: Result<RenderTexture, String>,
    differences: &mut Vec<String>,
) -> ResourceAsset {
    match decoded {
        Ok(texture) => ResourceAsset::RenderTexture {
            texture: render_texture_asset(data_dir, key, texture),
        },
        Err(cause) => {
            let (file, path_id) = key;
            let error = format!(
                "render texture object {path_id} of {}: {cause}",
                file.display()
            );
            differences.push(format!("render texture did not plan: {error}"));
            ResourceAsset::UnplannedRenderTexture { error }
        }
    }
}
