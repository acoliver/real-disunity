//! Textures, sprites and sprite atlases of a player's `Resources` as plan assets.
//!
//! A texture names the byte range of its pixels. Pixels stored in the texture's own object
//! are written to `resources/<n>.bin` beside the plan; pixels in a `.resS` file next to the
//! serialized file are named in place. Sprites and atlases reference their textures and
//! sprites as `{"$asset": i}`. A sprite's mesh, physics shape, bones and secondary textures
//! are not planned: the engine draws a sprite as its rectangle.

use std::path::{Path, PathBuf};

use serde::Serialize;
use worldrunner_unity_serialized::{
    graphics::{StreamingInfo, Texture2D},
    object::PPtr,
    sprite::{Sprite, SpriteAtlas},
};

use crate::{
    PlayerError,
    player_files::{PlayerFiles, WorkerFiles},
    player_resources::{ObjectKey, Registry, ResourceAsset},
};

/// A reference to another planned asset, written as `{"$asset": i}`.
#[derive(Debug, Serialize)]
pub struct AssetRef {
    #[serde(rename = "$asset")]
    pub asset: usize,
}

/// The pixels of a texture: `size` bytes at `offset` in `file`, which is relative to the plan's
/// directory for inline pixels and absolute for streamed ones.
#[derive(Debug, Serialize)]
pub struct TextureData {
    pub file: PathBuf,
    pub offset: u64,
    pub size: u64,
}

/// A 2D texture as a plan holds it, in resource plans and scene plans alike. `format` is the
/// `TextureFormat` value and `color_space` the decoded value; `filter_mode` and the wrap modes
/// are the sampler's values.
#[derive(Debug, Serialize)]
pub struct Texture2DAsset {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub format: i32,
    pub mip_count: i32,
    pub readable: bool,
    pub color_space: i32,
    pub filter_mode: i32,
    pub wrap_u: i32,
    pub wrap_v: i32,
    pub wrap_w: i32,
    pub aniso_level: i32,
    pub mip_bias: f32,
    pub data: TextureData,
}

/// A rectangle of a texture, in resource plans and scene plans alike. Rectangles and the border
/// are in pixels (x, y, width, height and left, bottom, right, top); the pivot is a fraction of
/// the rectangle. `packing_rotation` and `mesh_type` are the sprite's packed settings bits.
#[derive(Debug, Serialize)]
pub struct SpriteAsset {
    pub name: String,
    pub rect: [f32; 4],
    pub pivot: [f32; 2],
    pub pixels_per_unit: f32,
    pub border: [f32; 4],
    pub extrude: u32,
    pub texture: Option<AssetRef>,
    pub texture_rect: [f32; 4],
    pub texture_rect_offset: [f32; 2],
    pub packed: bool,
    pub packing_rotation: u32,
    pub mesh_type: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authored_geometry_unsupported: Option<&'static str>,
}

const SETTINGS_PACKED: u32 = 1;
const SETTINGS_RECTANGULAR: u32 = 1 << 1;
const SETTINGS_ROTATION_SHIFT: u32 = 2;
const SETTINGS_ROTATION_MASK: u32 = 0xf;
const SETTINGS_MESH_SHIFT: u32 = 6;

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> PlayerError {
    let path = path.to_owned();
    move |source| PlayerError::Io { path, source }
}

fn invalid(file: &Path, reason: String) -> PlayerError {
    PlayerError::InvalidHierarchy {
        path: file.to_owned(),
        reason,
    }
}

/// Writes `bytes` to `relative` under `output`, creating the directory.
pub(crate) fn write_resource(
    output: &Path,
    relative: &str,
    bytes: &[u8],
) -> Result<(), PlayerError> {
    let target = output.join(relative);
    let parent = target.parent().ok_or_else(|| PlayerError::Io {
        path: target.clone(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "resource path has no parent",
        ),
    })?;
    std::fs::create_dir_all(parent).map_err(io_error(parent))?;
    std::fs::write(&target, bytes).map_err(io_error(&target))
}

/// Why the engine cannot build the texture, as a difference line, or `None` when it can.
/// Only 2D textures with one image are built.
pub(crate) fn texture_flaw(
    files: &mut PlayerFiles,
    key: &ObjectKey,
) -> Result<Option<String>, PlayerError> {
    let (file, path_id) = key;
    let texture: Texture2D = files.open_path(file)?.decode(*path_id)?;
    if texture.image_count == 1 && texture.dimension == 2 {
        return Ok(None);
    }
    Ok(Some(format!(
        "resource texture {}: {} images of dimension {} are not built",
        texture.name, texture.image_count, texture.dimension
    )))
}

/// Plans the texture, asset number `index`.
pub(crate) fn plan_texture(
    registry: &mut Registry,
    key: &ObjectKey,
    output: &Path,
    index: usize,
) -> Result<ResourceAsset, PlayerError> {
    let (file, path_id) = key;
    let open = registry.files.open_path(file)?;
    let texture: Texture2D = open.decode(*path_id)?;
    let data = if texture.stream.path.is_empty() {
        let object = open.object(*path_id)?;
        let bytes = open.bytes(&object)?;
        let pixels = bytes.get(texture.image_data.clone()).ok_or_else(|| {
            invalid(
                file,
                format!("texture {}: image data lies outside it", texture.name),
            )
        })?;
        let relative = format!("resources/{index}.bin");
        write_resource(output, &relative, pixels)?;
        TextureData {
            file: PathBuf::from(relative),
            offset: 0,
            size: pixels.len() as u64,
        }
    } else {
        streamed_data(file, &texture)?
    };
    Ok(ResourceAsset::Texture2D {
        texture: texture_asset(texture, data),
    })
}

/// The texture's planned fields over the pixels at `data`.
pub(crate) fn texture_asset(texture: Texture2D, data: TextureData) -> Texture2DAsset {
    let settings = texture.settings;
    Texture2DAsset {
        name: texture.name,
        width: texture.width,
        height: texture.height,
        format: texture.format,
        mip_count: texture.mipmaps.count,
        readable: texture.is_readable,
        color_space: texture.color_space,
        filter_mode: settings.filter_mode,
        wrap_u: settings.wrap[0],
        wrap_v: settings.wrap[1],
        wrap_w: settings.wrap[2],
        aniso_level: settings.aniso,
        mip_bias: settings.mip_bias,
        data,
    }
}

/// Plans a texture for a scene plan, which has no directory of its own: pixels inside the
/// texture's object are named in place in the serialized file (an absolute path), and pixels in
/// a `.resS` file as for [`plan_texture`].
pub(crate) fn plan_scene_texture(
    files: &mut PlayerFiles,
    key: &ObjectKey,
) -> Result<Texture2DAsset, PlayerError> {
    let (file, path_id) = key;
    let texture: Texture2D = files.open_path(file)?.decode(*path_id)?;
    let what = format!("texture {}", texture.name);
    let data = scene_pixels(files, key, (&texture.image_data, &texture.stream), &what)?;
    Ok(texture_asset(texture, data))
}

/// Where the pixels of the object `key` are for a scene plan: in the serialized file itself, named
/// in place by an absolute path, when the object holds them (`image_data` is their range in the
/// object), and in the `.resS` file `stream` names otherwise. `what` names the object in errors.
pub(crate) fn scene_pixels(
    files: &mut PlayerFiles,
    key: &ObjectKey,
    (image_data, stream): (&std::ops::Range<usize>, &StreamingInfo),
    what: &str,
) -> Result<TextureData, PlayerError> {
    let (file, path_id) = key;
    if !stream.path.is_empty() {
        return locate_stream(file, stream, what);
    }
    let open = files.open_path(file)?;
    let object = open.object(*path_id)?;
    if image_data.end > object.size as usize {
        return Err(invalid(file, format!("{what}: image data lies outside it")));
    }
    Ok(TextureData {
        file: std::path::absolute(file).map_err(io_error(file))?,
        offset: object.offset + image_data.start as u64,
        size: image_data.len() as u64,
    })
}

/// The pixels a texture keeps in a `.resS` file beside its serialized `file`.
fn streamed_data(file: &Path, texture: &Texture2D) -> Result<TextureData, PlayerError> {
    locate_stream(file, &texture.stream, &format!("texture {}", texture.name))
}

/// The bytes the object `what` keeps in a `.resS` file beside its serialized `file`. The path
/// the object names ends in the file's name, after any `archive:/` prefix or directories.
pub(crate) fn locate_stream(
    file: &Path,
    stream: &StreamingInfo,
    what: &str,
) -> Result<TextureData, PlayerError> {
    let name = stream.path.rsplit(['/', '\\']).next().unwrap_or_default();
    let missing = |why: &str| {
        invalid(
            file,
            format!(
                "{what}: its data in {} ({why}) cannot be found",
                stream.path
            ),
        )
    };
    let path = file.parent().unwrap_or(Path::new("")).join(name);
    let length = match std::fs::metadata(&path) {
        Ok(meta) if !name.is_empty() && meta.is_file() => meta.len(),
        _ => return Err(missing("no such file")),
    };
    if stream
        .offset
        .checked_add(u64::from(stream.size))
        .is_none_or(|end| end > length)
    {
        return Err(missing("the range lies outside the file"));
    }
    Ok(TextureData {
        file: std::path::absolute(&path).map_err(io_error(&path))?,
        offset: stream.offset,
        size: u64::from(stream.size),
    })
}

/// The file access a sprite decode needs, shared by the admitter's
/// `PlayerFiles` and a decode worker's `WorkerFiles`.
pub(crate) trait SpriteFile {
    fn open_path(
        &mut self,
        path: &Path,
    ) -> Result<&mut crate::player_objects::OpenFile, PlayerError>;
    fn referenced_file(&mut self, path: &Path, pptr: PPtr) -> Result<PathBuf, PlayerError>;
}

impl SpriteFile for PlayerFiles {
    fn open_path(
        &mut self,
        path: &Path,
    ) -> Result<&mut crate::player_objects::OpenFile, PlayerError> {
        PlayerFiles::open_path(self, path)
    }
    fn referenced_file(&mut self, path: &Path, pptr: PPtr) -> Result<PathBuf, PlayerError> {
        PlayerFiles::referenced_file(self, path, pptr)
    }
}

impl SpriteFile for WorkerFiles {
    fn open_path(
        &mut self,
        path: &Path,
    ) -> Result<&mut crate::player_objects::OpenFile, PlayerError> {
        WorkerFiles::open_path(self, path)
    }
    fn referenced_file(&mut self, path: &Path, pptr: PPtr) -> Result<PathBuf, PlayerError> {
        WorkerFiles::referenced_file(self, path, pptr)
    }
}

/// Plans the sprite.
pub(crate) fn plan_sprite(
    registry: &mut Registry,
    key: &ObjectKey,
) -> Result<ResourceAsset, PlayerError> {
    let parts = read_sprite(&mut registry.files, key)?;
    registry.notes.extend(parts.notes.iter().cloned());
    let texture = asset_ref(
        registry,
        &parts.placed.owner,
        parts.placed.texture,
        &format!("{}.texture", parts.place),
    );
    Ok(ResourceAsset::Sprite {
        sprite: parts.into_asset(texture),
    })
}

/// A decoded sprite, before its texture is planned.
pub(crate) struct SpriteParts {
    sprite: Sprite,
    /// `resource sprite <name>`, which names the sprite in differences.
    pub(crate) place: String,
    /// What the plan leaves out of the sprite.
    pub(crate) notes: Vec<String>,
    pub(crate) placed: Placement,
}

impl SpriteParts {
    /// The file the texture reference is relative to, and the reference.
    pub(crate) fn texture(&self) -> (&Path, PPtr) {
        (&self.placed.owner, self.placed.texture)
    }

    /// The sprite over its planned texture, `None` when it has none.
    pub(crate) fn into_asset(self, texture: Option<AssetRef>) -> SpriteAsset {
        let authored_geometry_unsupported = self.placed.unsupported_geometry(&self.sprite);
        let (sprite, placed) = (self.sprite, self.placed);
        SpriteAsset {
            rect: sprite.rect,
            pivot: sprite.pivot,
            pixels_per_unit: sprite.pixels_to_units,
            border: sprite.border,
            extrude: sprite.extrude,
            texture,
            texture_rect: placed.texture_rect,
            texture_rect_offset: placed.texture_rect_offset,
            packed: placed.settings & SETTINGS_PACKED != 0,
            packing_rotation: (placed.settings >> SETTINGS_ROTATION_SHIFT) & SETTINGS_ROTATION_MASK,
            mesh_type: (placed.settings >> SETTINGS_MESH_SHIFT) & 1,
            name: sprite.name,
            authored_geometry_unsupported,
        }
    }
}

/// Decodes the sprite and finds the texture it draws.
pub(crate) fn read_sprite(
    files: &mut PlayerFiles,
    key: &ObjectKey,
) -> Result<SpriteParts, PlayerError> {
    read_sprite_from(files, key)
}

/// The sprite decode as a decode-ahead worker runs it. Same result as
/// [`read_sprite`].
pub(crate) fn read_sprite_owned(
    files: &mut WorkerFiles,
    key: &ObjectKey,
) -> Result<SpriteParts, PlayerError> {
    read_sprite_from(files, key)
}

fn read_sprite_from<F: SpriteFile>(
    files: &mut F,
    key: &ObjectKey,
) -> Result<SpriteParts, PlayerError> {
    let (file, path_id) = key;
    let sprite: Sprite = files.open_path(file)?.decode(*path_id)?;
    let place = format!("resource sprite {}", sprite.name);
    let mut notes = Vec::new();
    if !sprite.bones.is_empty() {
        notes.push(format!("{place}: bones are not built"));
    }
    if !sprite.render_data.secondary_textures.is_empty() {
        notes.push(format!("{place}: secondary textures are not built"));
    }
    let placed = placement_from(files, file, &sprite)?;
    // A sprite with bones already has a named difference above.
    if sprite.bones.is_empty()
        && let Some(reason) = placed.unsupported_geometry(&sprite)
    {
        notes.push(format!(
            "{place}: authored SpriteRenderer geometry is unsupported ({reason})"
        ));
    }
    Ok(SpriteParts {
        sprite,
        place,
        notes,
        placed,
    })
}

/// The texture a sprite's pixels are in, where in it, and the packing settings.
pub(crate) struct Placement {
    /// The file whose references `texture` is relative to.
    pub(crate) owner: PathBuf,
    pub(crate) texture: PPtr,
    texture_rect: [f32; 4],
    texture_rect_offset: [f32; 2],
    settings: u32,
    alpha_texture: PPtr,
    downscale: f32,
}

impl Placement {
    fn unsupported_geometry(&self, sprite: &Sprite) -> Option<&'static str> {
        if !sprite.bones.is_empty() || !sprite.render_data.bindposes.is_empty() {
            return Some("skinned sprite");
        }
        if !self.alpha_texture.is_null() {
            return Some("split alpha texture");
        }
        if self.settings & SETTINGS_PACKED == 0 {
            return None;
        }
        if self.settings & SETTINGS_RECTANGULAR == 0 {
            return Some("tight-packed sprite");
        }
        if (self.settings >> SETTINGS_ROTATION_SHIFT) & SETTINGS_ROTATION_MASK != 0 {
            return Some("rotated atlas crop");
        }
        if self.downscale.to_bits() != 1_f32.to_bits() {
            return Some("scaled atlas crop");
        }
        None
    }
}

/// The sprite's own render data, or, for a sprite packed into an atlas whose own render data
/// names no texture, the atlas's entry for the sprite's render data key, which holds the packed
/// texture and the sprite's place in it.
fn placement_from<F: SpriteFile>(
    files: &mut F,
    file: &Path,
    sprite: &Sprite,
) -> Result<Placement, PlayerError> {
    let data = &sprite.render_data;
    let own = Placement {
        owner: file.to_owned(),
        texture: data.texture,
        texture_rect: data.texture_rect,
        texture_rect_offset: data.texture_rect_offset,
        settings: data.settings,
        alpha_texture: data.alpha_texture,
        downscale: data.downscale_multiplier,
    };
    if !data.texture.is_null() || sprite.sprite_atlas.is_null() {
        return Ok(own);
    }
    let owner = files.referenced_file(file, sprite.sprite_atlas)?;
    let atlas: SpriteAtlas = files
        .open_path(&owner)?
        .decode(sprite.sprite_atlas.path_id)?;
    let Some((_, entry)) = atlas
        .render_data
        .iter()
        .find(|(key, _)| *key == sprite.render_data_key)
    else {
        return Ok(own);
    };
    Ok(Placement {
        owner,
        texture: entry.texture,
        texture_rect: entry.texture_rect,
        texture_rect_offset: entry.texture_rect_offset,
        settings: entry.settings,
        alpha_texture: entry.alpha_texture,
        downscale: entry.downscale_multiplier,
    })
}

/// Plans the atlas. A packed sprite the plan cannot hold is left out and noted.
pub(crate) fn plan_atlas(
    registry: &mut Registry,
    key: &ObjectKey,
) -> Result<ResourceAsset, PlayerError> {
    let (file, path_id) = key;
    let atlas: SpriteAtlas = registry.files.open_path(file)?.decode(*path_id)?;
    let sprites = atlas
        .packed_sprites
        .iter()
        .enumerate()
        .filter_map(|(i, &pptr)| {
            asset_ref(
                registry,
                file,
                pptr,
                &format!("resource atlas {}.packed[{i}]", atlas.name),
            )
        })
        .collect();
    Ok(ResourceAsset::SpriteAtlas {
        name: atlas.name,
        tag: atlas.tag,
        is_variant: atlas.is_variant,
        sprites,
    })
}

/// The reference from `owner` to a planned asset, or `None` for a null reference or one the
/// plan does not hold, which is noted at `place`.
pub(crate) fn asset_ref(
    registry: &mut Registry,
    owner: &Path,
    pptr: PPtr,
    place: &str,
) -> Option<AssetRef> {
    if pptr.is_null() {
        return None;
    }
    match registry.asset_index(owner, pptr) {
        Ok(asset) => Some(AssetRef { asset }),
        Err(reason) => {
            registry.notes.push(format!("{place}: {reason}"));
            None
        }
    }
}
