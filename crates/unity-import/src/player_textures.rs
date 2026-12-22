//! Texture decodes shared by the admitter and the decode-ahead pool.
//!
//! A texture decode reads the object and, when the pixels live in the
//! object, the pixel bytes into a planned asset with the pixel location
//! left open. The admitter assigns the asset number and hands inline
//! pixels to an encoder thread, exactly as `plan_texture` and the
//! layered planners do on the admitter.

use std::ops::Range;

use worldrunner_unity_serialized::{
    ClassId,
    graphics::{Cubemap, StreamingInfo, Texture2D, Texture2DArray, Texture3D, TextureSettings},
};

use crate::{
    PlayerError,
    player_files::WorkerFiles,
    player_objects::OpenFile,
    player_resource_assets::LayeredTextureAsset,
    player_resources::{
        ObjectKey,
        pipeline::{DecodedTexture, DecodedTextureAsset},
    },
    player_sprites::{Texture2DAsset, TextureData, locate_stream, texture_asset},
};

/// The decode a decode-ahead worker runs for a texture of `class` at
/// `key`. The pool routes by queue class, so a class the pool does not
/// decode never reaches here.
pub(crate) fn decode_texture_owned(
    files: &mut WorkerFiles,
    key: &ObjectKey,
    class: ClassId,
    scratch: &mut Vec<u8>,
) -> Result<DecodedTexture, PlayerError> {
    let (file, path_id) = key;
    let open = files.open_path(file)?;
    match class {
        ClassId::TEXTURE_2D => {
            let texture: Texture2D = open.decode_into(*path_id, scratch)?;
            let (asset, pixels) = decode_2d(open, file, *path_id, texture, scratch)?;
            Ok(DecodedTexture {
                class,
                asset: DecodedTextureAsset::Texture2D(asset),
                pixels,
            })
        }
        ClassId::TEXTURE_2D_ARRAY => {
            let array: Texture2DArray = open.decode_into(*path_id, scratch)?;
            let settings = array.settings;
            let (asset, pixels) = decode_layered(
                open,
                file,
                *path_id,
                &array.image_data,
                &array.stream,
                &format!("texture array {}", array.name),
                settings,
                LayeredTextureFields {
                    name: array.name,
                    width: array.width,
                    height: array.height,
                    depth: array.depth,
                    graphics_format: array.format,
                    mip_count: array.mip_count,
                    readable: array.is_readable,
                    color_space: array.color_space,
                },
                scratch,
            )?;
            Ok(DecodedTexture {
                class,
                asset: DecodedTextureAsset::Layered(asset),
                pixels,
            })
        }
        ClassId::CUBEMAP => {
            let cube: Cubemap = open.decode_into(*path_id, scratch)?;
            let (asset, pixels) = decode_2d(open, file, *path_id, cube.texture, scratch)?;
            Ok(DecodedTexture {
                class,
                asset: DecodedTextureAsset::Texture2D(asset),
                pixels,
            })
        }
        ClassId::TEXTURE_3D => {
            let volume: Texture3D = open.decode_into(*path_id, scratch)?;
            let settings = volume.settings;
            let (asset, pixels) = decode_layered(
                open,
                file,
                *path_id,
                &volume.image_data,
                &volume.stream,
                &format!("texture {}", volume.name),
                settings,
                LayeredTextureFields {
                    name: volume.name,
                    width: volume.width,
                    height: volume.height,
                    depth: volume.depth,
                    graphics_format: volume.format,
                    mip_count: volume.mip_count,
                    readable: volume.is_readable,
                    color_space: volume.color_space,
                },
                scratch,
            )?;
            Ok(DecodedTexture {
                class,
                asset: DecodedTextureAsset::Layered(asset),
                pixels,
            })
        }
        _ => Err(PlayerError::Io {
            path: file.clone(),
            source: std::io::Error::other("texture class not decoded ahead"),
        }),
    }
}

struct LayeredTextureFields {
    name: String,
    width: i32,
    height: i32,
    depth: i32,
    graphics_format: i32,
    mip_count: i32,
    readable: bool,
    color_space: i32,
}

/// The planned asset over `data`, with `data` left open for inline
/// pixels: the admitter fills it in once the asset number is known.
fn layered_asset(
    fields: LayeredTextureFields,
    settings: TextureSettings,
    data: TextureData,
) -> LayeredTextureAsset {
    LayeredTextureAsset {
        name: fields.name,
        width: fields.width,
        height: fields.height,
        depth: fields.depth,
        graphics_format: fields.graphics_format,
        mip_count: fields.mip_count,
        readable: fields.readable,
        color_space: fields.color_space,
        filter_mode: settings.filter_mode,
        wrap_u: settings.wrap[0],
        wrap_v: settings.wrap[1],
        wrap_w: settings.wrap[2],
        aniso_level: settings.aniso,
        mip_bias: settings.mip_bias,
        data,
    }
}

fn open_data() -> TextureData {
    TextureData {
        file: std::path::PathBuf::default(),
        offset: 0,
        size: 0,
    }
}

/// A 2D texture or cubemap: the planned asset and the inline pixel
/// bytes when the object holds them, or the streamed location.
fn decode_2d(
    open: &mut OpenFile,
    file: &std::path::Path,
    path_id: i64,
    texture: Texture2D,
    scratch: &mut Vec<u8>,
) -> Result<(Texture2DAsset, Option<Vec<u8>>), PlayerError> {
    if texture.stream.path.is_empty() {
        let object = *open.file.object(path_id).expect("decoded objects exist");
        open.bytes_into(&object, scratch)?;
        let pixels = scratch
            .get(texture.image_data.clone())
            .ok_or_else(|| PlayerError::InvalidHierarchy {
                path: file.to_owned(),
                reason: format!("texture {}: image data lies outside it", texture.name),
            })?
            .to_vec();
        Ok((texture_asset(texture, open_data()), Some(pixels)))
    } else {
        let data = locate_stream(file, &texture.stream, &format!("texture {}", texture.name))?;
        Ok((texture_asset(texture, data), None))
    }
}

/// A texture array or volume: the planned asset and the inline pixel
/// bytes when the object holds them, or the streamed location.
#[allow(clippy::too_many_arguments)]
fn decode_layered(
    open: &mut OpenFile,
    file: &std::path::Path,
    path_id: i64,
    image_data: &Range<usize>,
    stream: &StreamingInfo,
    what: &str,
    settings: TextureSettings,
    fields: LayeredTextureFields,
    scratch: &mut Vec<u8>,
) -> Result<(LayeredTextureAsset, Option<Vec<u8>>), PlayerError> {
    if !stream.path.is_empty() {
        return Ok((
            layered_asset(fields, settings, locate_stream(file, stream, what)?),
            None,
        ));
    }
    let object = *open.file.object(path_id).expect("decoded objects exist");
    open.bytes_into(&object, scratch)?;
    let pixels = scratch
        .get(image_data.clone())
        .ok_or_else(|| PlayerError::InvalidHierarchy {
            path: file.to_owned(),
            reason: format!("{what}: image data lies outside it"),
        })?
        .to_vec();
    Ok((layered_asset(fields, settings, open_data()), Some(pixels)))
}
