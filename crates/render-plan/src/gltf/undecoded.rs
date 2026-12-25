//! Images returned as the file stores them, for callers that hold their own compressed copies.

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};

use crate::{SceneTexture, TextureColorSpace, TextureHandle};

use super::{
    GltfError, GltfLimits,
    images::{self, ImageFormat, ImageInput},
    limits::Budget,
};

/// How a load returns the images its materials use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GltfImages {
    /// Decoded to RGBA8 with a full mip chain, in the asset's `textures`.
    #[default]
    Decoded,
    /// As stored in the file, in the asset's `undecoded_textures`. Texture handles index that
    /// table and `textures` is empty.
    Undecoded,
}

/// One entry of the table that texture handles index after a [`GltfImages::Undecoded`] load.
#[derive(Clone, Debug)]
pub enum GltfUndecodedTexture {
    /// The opaque white texel for stock materials without a base colour texture.
    White,
    Image(GltfUndecodedImage),
}

impl GltfUndecodedTexture {
    /// Decodes the texture as [`GltfImages::Decoded`] would have. The limits apply to this
    /// texture alone, not to the asset's total.
    pub fn decode(&self, limits: GltfLimits) -> Result<SceneTexture, GltfError> {
        match self {
            Self::White => Ok(images::white_texture()),
            Self::Image(image) => ImageInput {
                index: image.index,
                bytes: &image.bytes,
            }
            .decode_texture(image.format, image.color_space, limits),
        }
    }
}

/// An embedded image and one use of it. An image used both as colour and as data has an entry
/// for each, because their mip chains are filtered differently.
#[derive(Clone, Debug)]
pub struct GltfUndecodedImage {
    index: usize,
    color_space: TextureColorSpace,
    format: ImageFormat,
    bytes: Arc<Vec<u8>>,
}

impl GltfUndecodedImage {
    /// Position in the file's image list. Images with the same bytes and use share one entry,
    /// which has the position of the first one loaded.
    pub fn index(&self) -> usize {
        self.index
    }

    /// [`TextureColorSpace::Srgb`] when used as colour, [`TextureColorSpace::Linear`] as data.
    pub fn color_space(&self) -> TextureColorSpace {
        self.color_space
    }

    /// The PNG or JPEG file. Only its header has been checked.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

struct Stored {
    bytes: Arc<Vec<u8>>,
    /// The entries for use as data and as colour.
    handles: [Option<TextureHandle>; 2],
}

pub(super) struct UndecodedTextures<'a> {
    budget: Budget,
    record_budget: Budget,
    content: HashMap<&'a [u8], Stored>,
    pub(super) table: Vec<GltfUndecodedTexture>,
}

impl<'a> UndecodedTextures<'a> {
    pub(super) fn new(limits: GltfLimits, record_budget: Budget) -> Self {
        Self {
            // Buffer views may overlap, so the copies can add up to more than the input.
            budget: Budget::new("undecoded image bytes", limits.max_texture_bytes),
            record_budget,
            content: HashMap::new(),
            table: Vec::new(),
        }
    }

    pub(super) fn insert(
        &mut self,
        input: &ImageInput<'a>,
        format: ImageFormat,
        srgb: bool,
    ) -> Result<TextureHandle, GltfError> {
        input.check_header(format)?;
        self.content
            .try_reserve(1)
            .map_err(|_| self.record_budget.allocation_error())?;
        let stored = match self.content.entry(input.bytes) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                self.budget.charge(input.bytes.len())?;
                let mut bytes = self.budget.capacity(input.bytes.len())?;
                bytes.extend_from_slice(input.bytes);
                entry.insert(Stored {
                    bytes: Arc::new(bytes),
                    handles: [None; 2],
                })
            }
        };
        let slot = &mut stored.handles[usize::from(srgb)];
        if let Some(handle) = *slot {
            return Ok(handle);
        }
        self.record_budget.reserve(&mut self.table, 1)?;
        let handle = images::next_handle(self.table.len());
        self.table
            .push(GltfUndecodedTexture::Image(GltfUndecodedImage {
                index: input.index,
                color_space: images::color_space(srgb),
                format,
                bytes: stored.bytes.clone(),
            }));
        *slot = Some(handle);
        Ok(handle)
    }

    pub(super) fn white(&mut self) -> Result<TextureHandle, GltfError> {
        self.record_budget.reserve(&mut self.table, 1)?;
        let handle = images::next_handle(self.table.len());
        self.table.push(GltfUndecodedTexture::White);
        Ok(handle)
    }
}
