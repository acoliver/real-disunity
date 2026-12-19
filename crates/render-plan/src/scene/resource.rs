//! Owned renderer-domain textures and materials addressed by dense handles.
//!
//! The tables are closed CPU state: no paths, no dataset identifiers, no
//! borrowed publication data, and no defaults. Every payload length is
//! validated against its exact format arithmetic, so a zero-byte payload
//! survives only where its format permits one.

pub use super::material::{
    MATERIAL_MICRO_SCALE, SceneAlphaMode, SceneMaterial, SceneMaterialParts,
};
use crate::scene::error::SceneValidationError;
#[path = "texture_descriptor.rs"]
mod descriptor;
#[path = "resource_tables.rs"]
mod tables;
pub use descriptor::{
    SceneCubeDescriptor, SceneDdsDescriptor, SceneDdsFormat, SceneTexelDescriptor,
    SceneTextureDescriptor,
};

macro_rules! dense_handle {
    ($(#[$doc:meta])* $name:ident, $table:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u32);

        impl $name {
            /// Adopts one raw table index.
            #[must_use]
            pub const fn from_raw(raw: u32) -> Self {
                Self(raw)
            }

            /// Returns the raw table index.
            #[must_use]
            pub const fn raw(self) -> u32 {
                self.0
            }
        }
    };
}

dense_handle!(
    /// Dense index of one texture inside a [`SceneResources`] texture table.
    TextureHandle,
    "textures"
);
dense_handle!(
    /// Dense index of one material inside a [`SceneResources`] material table.
    MaterialHandle,
    "materials"
);

/// Closed texel formats with a fixed whole byte length per texel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexelFormat {
    Rg16Float,
    Rgba16Float,
    /// One unsigned normalized byte per texel.
    R8Unorm,
    /// Two unsigned normalized bytes per texel.
    Rg8Unorm,
    /// Four unsigned normalized bytes per texel in red, green, blue, alpha order.
    Rgba8Unorm,
    /// Four unsigned normalized bytes per texel in blue, green, red, alpha order.
    Bgra8Unorm,
}

impl TexelFormat {
    /// Returns the exact whole byte length of one texel.
    #[must_use]
    pub const fn bytes_per_texel(self) -> u64 {
        match self {
            Self::Rgba16Float => 8,
            Self::R8Unorm => 1,
            Self::Rg8Unorm => 2,
            Self::Rg16Float | Self::Rgba8Unorm | Self::Bgra8Unorm => 4,
        }
    }
}

/// Closed container encodings of one exact encoded texture payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureEncoding {
    /// One `DirectDraw` Surface (`DDS`) container; requires a non-empty payload.
    DdsContainer,
    /// One KTX container; requires a non-empty payload.
    KtxContainer,
    /// Caller-owned exact opaque bytes; a zero-byte payload is a legal empty
    /// payload because the encoding asserts no container header of its own.
    OpaqueExact,
}

impl TextureEncoding {
    /// Returns whether this encoding permits a zero-byte payload.
    #[must_use]
    pub const fn permits_empty_payload(self) -> bool {
        matches!(self, Self::OpaqueExact)
    }
}

/// Closed colour spaces one sampled texture may be authored in.
///
/// Encoded container formats do not reliably carry this distinction, so it is
/// declared alongside the payload rather than inferred from it. Sampling an
/// [`Self::Srgb`] texture as linear, or a [`Self::Linear`] texture as sRGB,
/// silently corrupts every lighting term that consumes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureColorSpace {
    /// Values are sRGB-encoded and must be decoded to linear before lighting.
    Srgb,
    /// Values are already linear and must be sampled unchanged.
    Linear,
}

/// One owned texture as either an explicit texel grid or one exact encoded payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneTexture {
    /// Validated linear radiance cube, prefiltered or carrying a preparation request.
    SpecularCube(super::SceneSpecularCube),
    /// Per-texture sampling with an unchanged owned payload.
    Sampled {
        texture: Box<SceneTexture>,
        sampler: super::TextureSampler,
    },
    /// An explicit texel grid with its own mip chain payload.
    Texels {
        /// Closed texel format of every level.
        format: TexelFormat,
        /// Colour space the stored values are authored in.
        color_space: TextureColorSpace,
        /// Texel width of the base level; strictly positive.
        width: u32,
        /// Texel height of the base level; strictly positive.
        height: u32,
        /// Whole mip levels including the base level; at least one.
        mips: u32,
        /// Concatenated level payloads from the base level upward.
        bytes: Box<[u8]>,
    },
    /// One exact encoded container payload.
    Encoded {
        /// Closed container encoding of the payload.
        encoding: TextureEncoding,
        /// Colour space the decoded values are authored in.
        color_space: TextureColorSpace,
        /// The exact encoded bytes.
        bytes: Box<[u8]>,
    },
    /// Validated metadata that replaced a source payload. The source bytes are not
    /// held here, so any operation that needs them reports the texture as released.
    Released(SceneTextureDescriptor),
}

impl SceneTexture {
    /// Returns the declared colour space of this texture.
    #[must_use]
    pub const fn color_space(&self) -> TextureColorSpace {
        match self {
            Self::SpecularCube(_) => TextureColorSpace::Linear,
            Self::Sampled { texture, .. } => texture.color_space(),
            Self::Texels { color_space, .. } | Self::Encoded { color_space, .. } => *color_space,
            Self::Released(descriptor) => descriptor.color_space(),
        }
    }

    /// Validates the payload arithmetic of one owned texture.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] when dimensions are zero, the mip
    /// count is zero or unaddressable, the texel byte length does not satisfy
    /// the exact level arithmetic, or a container encoding that requires
    /// content carries an empty payload.
    pub fn validate(&self) -> Result<(), SceneValidationError> {
        match self {
            Self::SpecularCube(_) => Ok(()),
            Self::Sampled { texture, .. } => texture.validate(),
            Self::Texels {
                format,
                width,
                height,
                mips,
                bytes,
                ..
            } => validate_texels(*format, *width, *height, *mips, bytes),
            Self::Encoded {
                encoding, bytes, ..
            } => {
                if bytes.is_empty() && !encoding.permits_empty_payload() {
                    return Err(SceneValidationError::EmptyEncodedPayload {
                        part: "texture encoded payload",
                        encoding: encoding_name(*encoding),
                    });
                }
                Ok(())
            }
            Self::Released(descriptor) => descriptor.validate(),
        }
    }
}

/// Returns the diagnostic name of one container encoding.
const fn encoding_name(encoding: TextureEncoding) -> &'static str {
    match encoding {
        TextureEncoding::DdsContainer => "dds_container",
        TextureEncoding::KtxContainer => "ktx_container",
        TextureEncoding::OpaqueExact => "opaque_exact",
    }
}

/// Validates one explicit texel grid payload.
fn validate_texels(
    format: TexelFormat,
    width: u32,
    height: u32,
    mips: u32,
    bytes: &[u8],
) -> Result<(), SceneValidationError> {
    const PART: &str = "texture texels";
    let observed = u64::try_from(bytes.len())
        .map_err(|_| SceneValidationError::ArithmeticOverflow { part: PART })?;
    validate_texel_layout(format, width, height, mips, observed)
}

/// Validates a texel layout against an exact payload length.
fn validate_texel_layout(
    format: TexelFormat,
    width: u32,
    height: u32,
    mips: u32,
    observed: u64,
) -> Result<(), SceneValidationError> {
    const PART: &str = "texture texels";
    validate_extent(PART, width, height, mips)?;
    let expected = texel_bytes(format, width, height, mips, PART)?;
    if expected != observed {
        return Err(SceneValidationError::ByteLengthMismatch {
            part: PART,
            reason: "texel payload must equal the concatenated level sizes",
            expected,
            observed,
        });
    }
    Ok(())
}

/// Requires nonzero extents and a mip count the extents can address.
fn validate_extent(
    part: &'static str,
    width: u32,
    height: u32,
    mips: u32,
) -> Result<(), SceneValidationError> {
    if width == 0 || height == 0 {
        return Err(SceneValidationError::InvalidDimensions {
            part,
            width,
            height,
        });
    }
    let maximum = max_mips(width, height);
    if mips == 0 || mips > maximum {
        return Err(SceneValidationError::MipOverflow {
            part,
            observed: mips,
            maximum,
        });
    }
    Ok(())
}

/// Highest addressable mip count of one nonzero grid, base level included.
///
/// Levels halve with floor division, so the chain ends once both extents
/// reach one texel: `floor(log2(max(width, height))) + 1` levels exist.
const fn max_mips(width: u32, height: u32) -> u32 {
    let width_bits = u32::BITS - width.leading_zeros();
    let height_bits = u32::BITS - height.leading_zeros();
    if width_bits > height_bits {
        width_bits
    } else {
        height_bits
    }
}

/// Computes the concatenated mip payload size with checked arithmetic.
fn texel_bytes(
    format: TexelFormat,
    width: u32,
    height: u32,
    mips: u32,
    part: &'static str,
) -> Result<u64, SceneValidationError> {
    let bpp = format.bytes_per_texel();
    let mut total = 0_u64;
    for level in 0..mips {
        let divisor = 1_u64 << level;
        let level_width = (u64::from(width) / divisor).max(1);
        let level_height = (u64::from(height) / divisor).max(1);
        let texels = level_width
            .checked_mul(level_height)
            .and_then(|value| value.checked_mul(bpp))
            .ok_or(SceneValidationError::ArithmeticOverflow { part })?;
        total = total
            .checked_add(texels)
            .ok_or(SceneValidationError::ArithmeticOverflow { part })?;
    }
    Ok(total)
}

/// Closed tables of owned textures and materials addressed by dense handles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneResources {
    textures: std::sync::Arc<Vec<SceneTexture>>,
    materials: std::sync::Arc<Vec<SceneMaterial>>,
    /// Checked sum of every texture's logical source bytes; always equal to
    /// `logical_total(&textures)`, so the aggregate query and the overflow check on
    /// append and replacement never walk the table.
    logical_bytes: u64,
    /// Textures the scene declares level-reducible (`RenderScene::with_reducible_textures`).
    pub(super) reducible_textures: std::sync::Arc<[TextureHandle]>,
    /// Device bytes the game's own render programs keep resident beside this scene
    /// (`RenderScene::with_program_resident_bytes`).
    pub(super) program_resident_bytes: u64,
}

impl SceneResources {
    /// Adopts the tables after validating every texture and material handle.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] when one texture payload violates its
    /// format arithmetic or one material references a texture handle outside
    /// the texture table.
    pub fn new(
        textures: Vec<SceneTexture>,
        materials: Vec<SceneMaterial>,
    ) -> Result<Self, SceneValidationError> {
        Self::adopt(textures.into(), materials.into())
    }

    /// Returns the owned texture table.
    #[must_use]
    pub fn textures(&self) -> &[SceneTexture] {
        &self.textures
    }

    /// Returns the owned material table.
    #[must_use]
    pub fn materials(&self) -> &[SceneMaterial] {
        &self.materials
    }
}

#[path = "resource_validation.rs"]
mod validation;

#[path = "resource_append.rs"]
mod append;

#[cfg(test)]
#[path = "resource_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "resource_table_tests.rs"]
mod table_tests;

#[cfg(test)]
#[path = "texture_descriptor_tests.rs"]
mod descriptor_tests;
