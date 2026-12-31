//! Pathless height-aware terrain inputs. Coordinates advance east and north.

use super::{
    SceneTerrain, SceneTerrainSurface, SceneTexture, SceneValidationError, TextureColorSpace,
    TextureHandle,
};

/// Checked byte layout for one packed layered-terrain allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainLayeredLayout {
    total_bytes: u64,
    grid_bytes: u64,
}

impl TerrainLayeredLayout {
    /// Builds a layout from surface, sample, descriptor, and payload counts.
    #[must_use]
    pub fn new(surfaces: u64, samples: u64, textures: u64, payload_bytes: u64) -> Option<Self> {
        Self::from_encoded(
            surfaces.checked_add(1)?.checked_mul(64)?,
            samples,
            textures.checked_mul(16)?,
            payload_bytes,
        )
    }

    /// Counts the encoder's complete parameter records, raw grid, image descriptors
    /// and prepared mip slices. Only the byte grid can end in a partial word.
    #[must_use]
    pub fn from_encoded(
        parameters_bytes: u64,
        raw_grid_bytes: u64,
        image_descriptor_bytes: u64,
        payload_bytes: u64,
    ) -> Option<Self> {
        let grid_bytes = Self::buffer_bytes(raw_grid_bytes)?;
        let total_bytes = parameters_bytes
            .checked_add(grid_bytes)?
            .checked_add(image_descriptor_bytes)?
            .checked_add(payload_bytes)?;
        Some(Self {
            total_bytes,
            grid_bytes,
        })
    }

    /// Rounds a raw grid size up to a four-byte boundary.
    #[must_use]
    pub const fn buffer_bytes(raw: u64) -> Option<u64> {
        raw.checked_next_multiple_of(4)
    }

    /// Returns the complete allocation size.
    #[must_use]
    pub const fn total_bytes(self) -> u64 {
        self.total_bytes
    }

    /// Returns the aligned type-grid allocation size.
    #[must_use]
    pub const fn grid_bytes(self) -> u64 {
        self.grid_bytes
    }
}

/// Texture products and mapping for one ordered terrain surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainLayer {
    /// First texture slot. Default packing: RGB albedo, linear metallic alpha.
    pub albedo_metallic: TextureHandle,
    /// Second texture slot. Default packing: tangent normal, roughness alpha.
    /// Normal +X follows increasing layer U, +Y increasing V, and +Z up.
    /// At zero appearance rotation, U is east and V is north. Sampling rotates
    /// world XY by the appearance angle; normals rotate by its inverse before
    /// blending into the shared east/north frame.
    pub normal_roughness: TextureHandle,
    pub normal_encoding: super::SceneNormalEncoding,
    /// Third texture slot. Default packing: linear red-channel height in [0, 1].
    pub height: TextureHandle,
    /// Positive world-space repeat period before appearance rotation.
    pub repeat_millimeters: u32,
    /// World-space translation applied after appearance rotation.
    pub offset_millimeters: [i32; 2],
    /// Additive roughness and metallic adjustments in millionths.
    pub roughness_metallic_offset_micro: [i32; 2],
}

impl TerrainLayer {
    pub fn validate(self) -> Result<(), SceneValidationError> {
        if self.repeat_millimeters == 0 {
            return Err(SceneValidationError::ExtentNotPositive {
                part: "terrain layer repeat",
            });
        }
        if self
            .roughness_metallic_offset_micro
            .iter()
            .any(|x| x.unsigned_abs() > 1_000_000)
        {
            return Err(SceneValidationError::UnsupportedInput {
                part: "terrain layer material adjustment outside [-1, 1]",
            });
        }
        Ok(())
    }
}

/// Coverage filtering and its corresponding height recurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainSplatFilter {
    /// Bilinear type membership, scaled by 0.75 before height weighting.
    Bilinear,
    /// Fourteen weighted, spatially rotated taps and height-aware crossover.
    Spiral14,
}

/// Colorization channel interpretation, sampled with linear clamp filtering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainColorizationChannels {
    Rgb,
    Grayscale,
    /// BGR tint and signed alpha roughness adjustment.
    BgrRoughness,
}

/// Low-frequency tint mapping in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainColorization {
    pub texture: TextureHandle,
    pub channels: TerrainColorizationChannels,
    /// World position corresponding to UV zero, in millimeters.
    pub origin_millimeters: [i64; 2],
    /// Positive world extent corresponding to one UV unit.
    pub extent_millimeters: [u32; 2],
}

/// Independent material-cell grid and the terrain's ordered surface palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerrainLayeredSource {
    /// Shared filtering ratio for source images. Cached page reads remain isotropic.
    pub anisotropy: super::TextureAnisotropy,
    /// None preserves the original per-layer packing and declared color space.
    pub channel_map: Option<super::TerrainLayerChannelMap>,
    pub type_grid: TerrainTypeGrid,
    pub filter: TerrainSplatFilter,
    pub colorization: Option<TerrainColorization>,
}

impl TerrainLayeredSource {
    pub(crate) fn validate(&self, terrain: &SceneTerrain) -> Result<(), SceneValidationError> {
        self.type_grid.validate_indices(terrain.surfaces().len())?;
        if terrain.surfaces().len() > 256 {
            return Err(SceneValidationError::UnsupportedInput {
                part: "layered terrain supports at most 256 surfaces",
            });
        }
        for surface in terrain.surfaces() {
            surface
                .appearance()
                .layered
                .ok_or(SceneValidationError::UnsupportedInput {
                    part: "layered terrain requires a layer on every surface",
                })?
                .validate()?;
        }
        if self
            .colorization
            .is_some_and(|map| map.extent_millimeters.contains(&0))
        {
            return Err(SceneValidationError::ExtentNotPositive {
                part: "terrain colorization extent",
            });
        }
        Ok(())
    }

    pub(crate) fn validate_handles(
        &self,
        terrain: &SceneTerrain,
        texture_count: usize,
    ) -> Result<(), SceneValidationError> {
        let limit = texture_count as u64;
        let check = |handle: TextureHandle| {
            if u64::from(handle.raw()) >= limit {
                Err(SceneValidationError::HandleOutOfRange {
                    part: "terrain layered source",
                    resource: "texture",
                    handle: handle.raw(),
                    limit,
                })
            } else {
                Ok(())
            }
        };
        for surface in terrain.surfaces() {
            let layer = surface
                .appearance()
                .layered
                .expect("validated layered source");
            for handle in [layer.albedo_metallic, layer.normal_roughness, layer.height] {
                check(handle)?;
            }
        }
        if let Some(map) = self.colorization {
            check(map.texture)?;
        }
        Ok(())
    }
}

impl TerrainLayeredSource {
    /// Returns distinct texture handles referenced by the supplied surfaces.
    ///
    /// # Errors
    /// Returns an error when a surface does not declare a layer.
    pub fn texture_handles(
        &self,
        surfaces: &[SceneTerrainSurface],
    ) -> Result<std::collections::BTreeSet<u32>, SceneValidationError> {
        let mut handles = std::collections::BTreeSet::new();
        for surface in surfaces {
            let layer =
                surface
                    .appearance()
                    .layered
                    .ok_or(SceneValidationError::UnsupportedInput {
                        part: "layered terrain requires a layer on every surface",
                    })?;
            handles.extend([
                layer.albedo_metallic.raw(),
                layer.normal_roughness.raw(),
                layer.height.raw(),
            ]);
        }
        if let Some(colorization) = self.colorization {
            handles.insert(colorization.texture.raw());
        }
        Ok(handles)
    }

    /// Sizes a prepared palette against the full texture table, including unrelated handles.
    /// This does not replace channel mapping and device validation at scene submission.
    ///
    /// # Errors
    /// Rejects missing layers or handles, invalid payloads and allocation overflow.
    pub fn packed_layout<'a>(
        &self,
        surfaces: &[SceneTerrainSurface],
        textures: impl Iterator<Item = &'a SceneTexture>,
    ) -> Result<TerrainLayeredLayout, SceneValidationError> {
        let mut needed = self.texture_handles(surfaces)?;
        let overflow = || SceneValidationError::ArithmeticOverflow {
            part: "terrain layered allocation",
        };
        let mut payload = 0_u64;
        let mut descriptors = 0_u64;
        for texture in textures {
            let handle = u32::try_from(descriptors).map_err(|_| overflow())?;
            descriptors += 1;
            if needed.remove(&handle) {
                let bytes = super::terrain_channels::terrain_payload_bytes(texture)?;
                payload = payload.checked_add(bytes).ok_or_else(overflow)?;
            }
        }
        if let Some(handle) = needed.pop_first() {
            return Err(SceneValidationError::HandleOutOfRange {
                part: "terrain layered source",
                resource: "texture",
                handle,
                limit: descriptors,
            });
        }
        TerrainLayeredLayout::new(
            surfaces.len() as u64,
            self.type_grid.indices().len() as u64,
            descriptors,
            payload,
        )
        .ok_or_else(overflow)
    }

    /// Resolves the source map, or the original packing for this layer.
    pub fn channels(
        &self,
        layer: TerrainLayer,
        textures: &[SceneTexture],
    ) -> Result<super::TerrainLayerChannelMap, SceneValidationError> {
        if let Some(map) = self.channel_map {
            return Ok(map);
        }
        let texture = textures.get(layer.albedo_metallic.raw() as usize).ok_or(
            SceneValidationError::HandleOutOfRange {
                part: "terrain layered source",
                resource: "texture",
                handle: layer.albedo_metallic.raw(),
                limit: textures.len() as u64,
            },
        )?;
        Ok(super::TerrainLayerChannelMap::packed(
            layer.normal_encoding,
            texture.color_space(),
        ))
    }

    /// Validates texture references, channel layouts, and data color spaces.
    pub fn validate_resources(
        &self,
        terrain: &SceneTerrain,
        textures: &[SceneTexture],
    ) -> Result<(), SceneValidationError> {
        self.validate(terrain)?;
        self.validate_handles(terrain, textures.len())?;
        for surface in terrain.surfaces() {
            let layer = surface
                .appearance()
                .layered
                .expect("validated layered source");
            for handle in [layer.albedo_metallic, layer.normal_roughness, layer.height] {
                super::terrain_channels::channel_count(&textures[handle.raw() as usize])?;
            }
            self.channels(layer, textures)?.validate(layer, textures)?;
        }
        if let Some(map) = self.colorization {
            validate_colorization(&textures[map.texture.raw() as usize], map.channels)?;
        }
        Ok(())
    }
}

fn validate_colorization(
    texture: &SceneTexture,
    channels: TerrainColorizationChannels,
) -> Result<(), SceneValidationError> {
    texture.validate()?;
    let required = match channels {
        TerrainColorizationChannels::Grayscale => 1,
        TerrainColorizationChannels::Rgb => 3,
        TerrainColorizationChannels::BgrRoughness => 4,
    };
    if super::terrain_channels::channel_count(texture)? < required {
        return Err(SceneValidationError::UnsupportedInput {
            part: "terrain colorization component out of range",
        });
    }
    if channels == TerrainColorizationChannels::Grayscale
        && texture.color_space() != TextureColorSpace::Linear
    {
        return Err(SceneValidationError::UnsupportedInput {
            part: "terrain data textures must be linear",
        });
    }
    Ok(())
}

/// Cell membership independent of geometry resolution. The origin is the lower
/// cell corner; cell centers lie half a spacing east and north of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerrainTypeGrid {
    dimensions: [u32; 2],
    origin_millimeters: [i64; 2],
    spacing_millimeters: u32,
    indices: Box<[u8]>,
}

impl TerrainTypeGrid {
    pub fn new(
        dimensions: [u32; 2],
        origin_millimeters: [i64; 2],
        spacing_millimeters: u32,
        indices: Vec<u8>,
    ) -> Result<Self, SceneValidationError> {
        if dimensions.contains(&0) || spacing_millimeters == 0 {
            return Err(SceneValidationError::ExtentNotPositive {
                part: "terrain type grid",
            });
        }
        let expected = u64::from(dimensions[0]) * u64::from(dimensions[1]);
        if indices.len() as u64 != expected {
            return Err(SceneValidationError::TerrainSampleCount {
                part: "terrain type grid",
                expected,
                observed: indices.len() as u64,
            });
        }
        Ok(Self {
            dimensions,
            origin_millimeters,
            spacing_millimeters,
            indices: indices.into_boxed_slice(),
        })
    }
    pub const fn dimensions(&self) -> [u32; 2] {
        self.dimensions
    }
    pub const fn origin_millimeters(&self) -> [i64; 2] {
        self.origin_millimeters
    }
    pub const fn spacing_millimeters(&self) -> u32 {
        self.spacing_millimeters
    }
    pub fn indices(&self) -> &[u8] {
        &self.indices
    }

    fn validate_indices(&self, limit: usize) -> Result<(), SceneValidationError> {
        if let Some(index) = self
            .indices
            .iter()
            .find(|index| usize::from(**index) >= limit)
        {
            return Err(SceneValidationError::MaterialIndexOutOfRange {
                part: "terrain type grid",
                index: *index,
                limit: limit as u64,
            });
        }
        Ok(())
    }
}
