//! Texture bytes the managed engine loaded from a player's data, read from the same native image.
use crate::{DisunityHost, HostError, StoredAssetReader, native};

/// The shape a stored texture has, from the `dimension` of its record. The record's codes are the
/// ones a shader declares for a property: 2 for a 2D texture, 3 for a 3D texture, 4 for a cube and
/// 5 for a 2D array.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextureDimension {
    /// One 2D texture, whose `depth` is 0 or 1.
    #[default]
    D2,
    /// A volume of `depth` slices.
    D3,
    /// A cube of six square faces.
    Cube,
    /// An array of `depth` 2D layers, which may be one.
    D2Array,
}

impl TextureDimension {
    /// The shape of a record's `dimension` code, or `None` for a code the ABI does not define.
    #[must_use]
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            2 => Some(Self::D2),
            3 => Some(Self::D3),
            4 => Some(Self::Cube),
            5 => Some(Self::D2Array),
            _ => None,
        }
    }
}

/// One texture a player's managed code gave the renderer: the engine's `TextureFormat` value, the
/// size, the mip chain's length, the raw bytes (base level first) and the generation of this copy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerTexture {
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub mips: u32,
    /// The texels are linear data rather than sRGB colour.
    pub linear: bool,
    /// Rises each time the managed engine stores the texture again.
    pub generation: u64,
    /// Zero for colour, data and coverage. For an `Alpha8` atlas holding signed distance fields,
    /// their spread in texels (see `DisunityTextureInfo`).
    pub distance_spread: u32,
    /// The layers of the texture: the layers of a 2D array, the six faces of a cube or the slices
    /// of a 3D texture, whose `bytes` hold them one after the other, each as long as the others.
    /// Zero or one for a 2D texture.
    pub depth: u32,
    /// The shape of the texture. Only [`TextureDimension::D2`] and [`TextureDimension::D2Array`]
    /// are drawn; a cube or a volume is stored for the host that takes them up.
    pub dimension: TextureDimension,
    /// The engine's `GraphicsFormat` of a layered texture, which its `format` may not describe: a
    /// format the engine has no `TextureFormat` for is stored with `format` zero. Zero for a
    /// texture that states none, as a 2D texture may.
    pub graphics_format: u32,
    pub bytes: Vec<u8>,
}

/// How a texture is sampled. `wrap_*` are the engine's `TextureWrapMode` (0 repeat, 1 clamp,
/// 2 mirror, 3 mirror once) and `filter` its `FilterMode` (0 point, 1 bilinear, 2 trilinear).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureSampler {
    /// Starts at 1 when the texture is first stored and rises each time a value changes.
    pub generation: u64,
    pub wrap_u: u32,
    pub wrap_v: u32,
    pub wrap_w: u32,
    pub filter: u32,
    /// 0 to 16.
    pub aniso_level: u32,
    pub mip_bias: f32,
}

pub(crate) type SamplerRead =
    unsafe extern "C" fn(u64, u64, *mut native::DisunitySampler) -> native::DisunityResult;

pub(crate) type Read = unsafe extern "C" fn(
    u64,
    u64,
    *mut native::DisunityTextureInfo,
    *mut u8,
    u32,
) -> native::DisunityResult;

impl StoredAssetReader for DisunityHost {
    fn mesh_channels_since(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<crate::MeshChannels>, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        // The symbol belongs to the image this host retains.
        let read: crate::mesh_channels::Read = unsafe {
            *self
                ._library
                .get(b"disunity_mesh_channels_read\0")
                .map_err(|_| HostError::MissingSymbol("disunity_mesh_channels_read".into()))?
        };
        crate::mesh_channels::read_channels(world, read, identity, known_generation, |result| {
            self.check(result)
        })
    }

    fn player_texture(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<PlayerTexture>, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        // The symbol belongs to the image this host retains.
        let read: Read = unsafe {
            *self
                ._library
                .get(b"disunity_texture_read\0")
                .map_err(|_| HostError::MissingSymbol("disunity_texture_read".into()))?
        };
        read_texture(world, read, identity, known_generation, |result| {
            self.check(result)
        })
    }

    fn texture_sampler(&self, identity: u64) -> Result<Option<TextureSampler>, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        // The symbol belongs to the image this host retains.
        let read: SamplerRead = unsafe {
            *self
                ._library
                .get(b"disunity_texture_sampler_read\0")
                .map_err(|_| HostError::MissingSymbol("disunity_texture_sampler_read".into()))?
        };
        read_sampler(world, read, identity, |result| self.check(result))
    }
}

/// Reads the texture stored under `identity` through `read`; see [`StoredAssetReader::player_texture`].
pub(crate) fn read_texture(
    world: u64,
    read: Read,
    identity: u64,
    known_generation: u64,
    check: impl Fn(native::DisunityResult) -> Result<(), HostError>,
) -> Result<Option<PlayerTexture>, HostError> {
    let mut info = native::DisunityTextureInfo::default();
    check(unsafe { read(world, identity, &mut info, std::ptr::null_mut(), 0) })?;
    if info.present == 0 || info.generation == known_generation {
        return Ok(None);
    }
    let dimension = TextureDimension::from_code(info.dimension).ok_or(HostError::TextureShape {
        identity,
        dimension: info.dimension,
    })?;
    let mut bytes = vec![0; info.length as usize];
    check(unsafe { read(world, identity, &mut info, bytes.as_mut_ptr(), info.length) })?;
    Ok(Some(PlayerTexture {
        format: info.format,
        width: info.width,
        height: info.height,
        mips: info.mips,
        linear: info.linear != 0,
        generation: info.generation,
        distance_spread: info.distance_spread,
        depth: info.depth,
        dimension,
        graphics_format: info.graphics_format,
        bytes,
    }))
}

/// Reads the sampler of the texture stored under `identity` through `read`; see
/// [`StoredAssetReader::texture_sampler`].
pub(crate) fn read_sampler(
    world: u64,
    read: SamplerRead,
    identity: u64,
    check: impl Fn(native::DisunityResult) -> Result<(), HostError>,
) -> Result<Option<TextureSampler>, HostError> {
    let mut sampler = native::DisunitySampler::default();
    check(unsafe { read(world, identity, &mut sampler) })?;
    Ok((sampler.present != 0).then_some(TextureSampler {
        generation: sampler.generation,
        wrap_u: sampler.wrap_u,
        wrap_v: sampler.wrap_v,
        wrap_w: sampler.wrap_w,
        filter: sampler.filter,
        aniso_level: sampler.aniso_level,
        mip_bias: sampler.mip_bias,
    }))
}
