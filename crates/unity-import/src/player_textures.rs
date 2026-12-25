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
    let open = files.open_path(&key.0)?;
    let (asset, pixels) = match class {
        ClassId::TEXTURE_2D => {
            let texture: Texture2D = open.decode_into(key.1, scratch)?;
            let (asset, pixels) = decode_2d(open, key, texture, scratch)?;
            (DecodedTextureAsset::Texture2D(asset), pixels)
        }
        ClassId::CUBEMAP => {
            let cube: Cubemap = open.decode_into(key.1, scratch)?;
            let (asset, pixels) = decode_2d(open, key, cube.texture, scratch)?;
            (DecodedTextureAsset::Texture2D(asset), pixels)
        }
        ClassId::TEXTURE_2D_ARRAY => {
            let array: Texture2DArray = open.decode_into(key.1, scratch)?;
            let (asset, pixels) = decode_layered(
                open,
                key,
                LayeredTextureFields::from_array(array),
                "texture array",
                scratch,
            )?;
            (DecodedTextureAsset::Layered(asset), pixels)
        }
        ClassId::TEXTURE_3D => {
            let volume: Texture3D = open.decode_into(key.1, scratch)?;
            let (asset, pixels) = decode_layered(
                open,
                key,
                LayeredTextureFields::from_volume(volume),
                "texture",
                scratch,
            )?;
            (DecodedTextureAsset::Layered(asset), pixels)
        }
        _ => return Err(unsupported_texture_class(&key.0)),
    };
    Ok(DecodedTexture {
        class,
        asset,
        pixels,
    })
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
    settings: TextureSettings,
    image_data: Range<usize>,
    stream: StreamingInfo,
}

impl LayeredTextureFields {
    fn from_array(array: Texture2DArray) -> Self {
        Self {
            name: array.name,
            width: array.width,
            height: array.height,
            depth: array.depth,
            graphics_format: array.format,
            mip_count: array.mip_count,
            readable: array.is_readable,
            color_space: array.color_space,
            settings: array.settings,
            image_data: array.image_data,
            stream: array.stream,
        }
    }

    fn from_volume(volume: Texture3D) -> Self {
        Self {
            name: volume.name,
            width: volume.width,
            height: volume.height,
            depth: volume.depth,
            graphics_format: volume.format,
            mip_count: volume.mip_count,
            readable: volume.is_readable,
            color_space: volume.color_space,
            settings: volume.settings,
            image_data: volume.image_data,
            stream: volume.stream,
        }
    }
}

/// The planned asset over `data`, with `data` left open for inline
/// pixels: the admitter fills it in once the asset number is known.
fn layered_asset(fields: LayeredTextureFields, data: TextureData) -> LayeredTextureAsset {
    LayeredTextureAsset {
        name: fields.name,
        width: fields.width,
        height: fields.height,
        depth: fields.depth,
        graphics_format: fields.graphics_format,
        mip_count: fields.mip_count,
        readable: fields.readable,
        color_space: fields.color_space,
        filter_mode: fields.settings.filter_mode,
        wrap_u: fields.settings.wrap[0],
        wrap_v: fields.settings.wrap[1],
        wrap_w: fields.settings.wrap[2],
        aniso_level: fields.settings.aniso,
        mip_bias: fields.settings.mip_bias,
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
    key: &ObjectKey,
    texture: Texture2D,
    scratch: &mut Vec<u8>,
) -> Result<(Texture2DAsset, Option<Vec<u8>>), PlayerError> {
    let (data, pixels) = pixels_of(
        open,
        key,
        (&texture.image_data, &texture.stream),
        "texture",
        &texture.name,
        scratch,
    )?;
    Ok((texture_asset(texture, data), pixels))
}

/// A texture array or volume: the planned asset and the inline pixel
/// bytes when the object holds them, or the streamed location.
fn decode_layered(
    open: &mut OpenFile,
    key: &ObjectKey,
    fields: LayeredTextureFields,
    kind: &str,
    scratch: &mut Vec<u8>,
) -> Result<(LayeredTextureAsset, Option<Vec<u8>>), PlayerError> {
    let (data, pixels) = pixels_of(
        open,
        key,
        (&fields.image_data, &fields.stream),
        kind,
        &fields.name,
        scratch,
    )?;
    Ok((layered_asset(fields, data), pixels))
}

/// Where the pixels of the object `key` are: the inline bytes, copied
/// from the object's bytes at `image_data`, when the object holds them,
/// or the streamed location. `kind` and `name` name the object in
/// errors. Inline textures need a label only when their range is invalid.
fn pixels_of(
    open: &mut OpenFile,
    key: &ObjectKey,
    (image_data, stream): (&Range<usize>, &StreamingInfo),
    kind: &str,
    name: &str,
    scratch: &mut Vec<u8>,
) -> Result<(TextureData, Option<Vec<u8>>), PlayerError> {
    if !stream.path.is_empty() {
        return Ok((
            locate_stream(&key.0, stream, &format!("{kind} {name}"))?,
            None,
        ));
    }
    let object = *open
        .file
        .object(key.1)
        .ok_or_else(|| missing_object(&key.0, key.1))?;
    open.bytes_into(&object, scratch)?;
    let pixels = scratch
        .get(image_data.clone())
        .ok_or_else(|| PlayerError::InvalidHierarchy {
            path: key.0.clone(),
            reason: format!("{kind} {name}: image data lies outside it"),
        })?
        .to_vec();
    Ok((open_data(), Some(pixels)))
}

fn missing_object(file: &std::path::Path, path_id: i64) -> PlayerError {
    PlayerError::MissingObject {
        path: file.to_owned(),
        path_id,
    }
}

fn unsupported_texture_class(file: &std::path::Path) -> PlayerError {
    PlayerError::Io {
        path: file.to_owned(),
        source: std::io::Error::other("texture class not decoded ahead"),
    }
}
