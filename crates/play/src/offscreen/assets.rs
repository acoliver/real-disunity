//! The meshes and textures the managed engine stored, as render-program's meshes and source
//! textures.
//!
//! A mesh keeps the vertex channels the managed engine stored it with, under their own numbers,
//! which are the numbers the shaders' vertex input tables use: 0 position, 1 normal, 2 tangent,
//! 3 colour, 4 to 11 the texture coordinate sets 0 to 7, 12 blend weights and 13 blend indices
//! (four floats each, the indices as floats). A pass reads the blend channels of a skinned mesh as
//! it reads any other channel.

use worldrunner_disunity_runtime::{
    MeshChannels, PlayerTexture, StoredAssetReader, TextureDimension, TextureSampler,
};
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::sampler::{Filter, SamplerState, Wrap};
use worldrunner_render_program::unity::offscreen::frame::{
    ChannelFormat, Mesh, MeshChannel, MeshIndices, SourceDimension, SourceTexture, SubMesh,
};
use worldrunner_world_simulation::MAX_RENDERER_MATERIALS;
use worldrunner_world_simulation::graphics::WorldSampler;

use super::layer_assets::{Layered, check_levels, layers_of};
use super::volume_assets::volume_of;
use crate::textures::{PlayerTextureError, player_rgba8_mips};

/// The vertex channel numbers of the positions and of the first texture coordinate set.
pub const POSITION: i8 = 0;
pub const TEXTURE_COORDINATES: i8 = 4;

/// `GraphicsFormat` codes of 8-bit RGBA, in linear and in sRGB.
pub(super) const RGBA8_LINEAR: u32 = 8;
/// The engine's `TextureFormat` of BC6H, and the `GraphicsFormat` of its unsigned-float form,
/// which the managed engine maps it to. High dynamic range data does not fit RGBA8, so the
/// blocks go to the device as they are.
pub(super) const BC6H: u32 = 24;
pub(super) const BC6H_UFLOAT: u32 = 106;
pub(super) const RGBA8_SRGB: u32 = 4;
/// The `GraphicsFormat`s of DXT1 and DXT5 blocks, in sRGB and in linear.
pub(super) const DXT1_SRGB: u32 = 96;
pub(super) const DXT1_LINEAR: u32 = 97;
pub(super) const DXT5_SRGB: u32 = 100;
pub(super) const DXT5_LINEAR: u32 = 101;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct AssetError(pub String);

/// Where the host reads what the managed engine stored.
pub trait Assets {
    /// The channels, indices and sub-meshes stored under `identity`, or `None` when none are
    /// stored or their generation is still `known_generation`.
    fn mesh(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<MeshChannels>, AssetError>;

    /// The texture stored under `identity`, or `None` when none is stored or its generation is
    /// still `known_generation`.
    fn texture(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<PlayerTexture>, AssetError>;

    /// How the texture stored under `identity` is sampled, or `None` when none is stored.
    fn sampler(&self, identity: u64) -> Result<Option<TextureSampler>, AssetError>;
}

impl<T: StoredAssetReader> Assets for T {
    fn mesh(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<MeshChannels>, AssetError> {
        self.mesh_channels_since(identity, known_generation)
            .map_err(|error| AssetError(error.to_string()))
    }

    fn texture(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<PlayerTexture>, AssetError> {
        self.player_texture(identity, known_generation)
            .map_err(|error| AssetError(error.to_string()))
    }

    fn sampler(&self, identity: u64) -> Result<Option<TextureSampler>, AssetError> {
        self.texture_sampler(identity)
            .map_err(|error| AssetError(error.to_string()))
    }
}

/// What a mesh that has nothing to draw holds. A mesh like that is skipped without a failure and
/// counted by this description, which has no counts that differ from mesh to mesh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Emptiness {
    /// Whether the mesh has vertices.
    pub vertices: bool,
    /// Whether the mesh has indices.
    pub indices: bool,
    /// The sub-mesh records, and the distinct topologies among them in ascending order.
    pub ranges: usize,
    pub topologies: Vec<u32>,
}

impl std::fmt::Display for Emptiness {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} sub-meshes with topologies {:?}, {} indices, {} vertices",
            self.ranges,
            self.topologies,
            if self.indices { "with" } else { "no" },
            if self.vertices { "with" } else { "no" },
        )
    }
}

impl Emptiness {
    fn of(mesh: &MeshChannels) -> Self {
        let mut topologies: Vec<u32> = mesh.ranges.iter().map(|range| range.topology).collect();
        topologies.sort_unstable();
        topologies.dedup();
        Self {
            vertices: mesh.vertex_count > 0,
            indices: !mesh.indices.is_empty(),
            ranges: mesh.ranges.len(),
            topologies,
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MeshError {
    /// Not a failure: no sub-mesh has an index to draw, or the mesh has no vertices.
    #[error("the mesh has nothing to draw: {0}")]
    Empty(Emptiness),
    #[error("a sub-mesh draws from indices, and the mesh has none")]
    IndicesMissing,
    #[error("the mesh has no position channel")]
    NoPositions,
    #[error("channel {number} has {found} floats for {expected}")]
    ChannelLength {
        number: u32,
        found: usize,
        expected: usize,
    },
    #[error("channel {number} has {dimension} floats a vertex, not 1 to 4")]
    Dimension { number: u32, dimension: u32 },
    #[error("the mesh has {0} sub-meshes, past the {MAX_SLOTS} a renderer holds")]
    SubMeshSlot(usize),
    #[error("a sub-mesh is drawn as quads, which this renderer does not draw")]
    QuadTopology,
    #[error("a sub-mesh is drawn as lines, which this renderer does not draw")]
    LineTopology,
    #[error("a sub-mesh is drawn as a line strip, which this renderer does not draw")]
    LineStripTopology,
    #[error("a sub-mesh is drawn as points, which this renderer does not draw")]
    PointTopology,
    #[error("a sub-mesh has topology {0}, which the engine does not define")]
    UnknownTopology(u32),
}

/// Most material slots, and so most sub-meshes, the world gives a renderer.
const MAX_SLOTS: usize = MAX_RENDERER_MATERIALS as usize;

fn format_of(number: u32, dimension: u32) -> Result<ChannelFormat, MeshError> {
    match dimension {
        1 => Ok(ChannelFormat::Float32),
        2 => Ok(ChannelFormat::Float32x2),
        3 => Ok(ChannelFormat::Float32x3),
        4 => Ok(ChannelFormat::Float32x4),
        _ => Err(MeshError::Dimension { number, dimension }),
    }
}

/// The sub-meshes by range number, which is the material slot. A range with no indices stays as
/// a gap that draws nothing. The managed engine has applied each range's base vertex to its
/// indices, so the sub-mesh adds none. A range that draws is refused unless it is triangles.
fn sub_meshes(mesh: &MeshChannels) -> Result<Vec<SubMesh>, MeshError> {
    if mesh.ranges.len() > MAX_SLOTS {
        return Err(MeshError::SubMeshSlot(mesh.ranges.len()));
    }
    mesh.ranges
        .iter()
        .map(|range| {
            if range.count > 0 {
                match range.topology {
                    0 => {}
                    1 => return Err(MeshError::QuadTopology),
                    2 => return Err(MeshError::LineTopology),
                    3 => return Err(MeshError::LineStripTopology),
                    4 => return Err(MeshError::PointTopology),
                    other => return Err(MeshError::UnknownTopology(other)),
                }
            }
            Ok(SubMesh {
                first: range.start,
                count: range.count,
                base_vertex: 0,
            })
        })
        .collect()
}

/// The stored channels of a mesh as a render-program mesh.
///
/// # Errors
/// Fails with [`MeshError::Empty`] when there is nothing to draw: no vertices, or no sub-mesh
/// with an index to draw. Fails by name when a sub-mesh draws from indices the mesh lacks, the mesh
/// has no position channel, a channel does not have `dimension` floats for each vertex, a range
/// that draws is not triangles, or the mesh has more sub-meshes than a renderer has slots.
pub fn mesh_of(stored: &MeshChannels) -> Result<Mesh, MeshError> {
    let vertices = stored.vertex_count as usize;
    let draws = stored.ranges.iter().any(|range| range.count > 0);
    if stored.vertex_count == 0 || !draws {
        return Err(MeshError::Empty(Emptiness::of(stored)));
    }
    if stored.indices.is_empty() {
        return Err(MeshError::IndicesMissing);
    }
    if !stored
        .channels
        .iter()
        .any(|channel| channel.number == u32::from(POSITION.unsigned_abs()))
    {
        return Err(MeshError::NoPositions);
    }
    let mut channels = Vec::new();
    for channel in &stored.channels {
        let format = format_of(channel.number, channel.dimension)?;
        let expected = vertices * channel.dimension as usize;
        if channel.data.len() != expected {
            return Err(MeshError::ChannelLength {
                number: channel.number,
                found: channel.data.len(),
                expected,
            });
        }
        channels.push(MeshChannel {
            source: i8::try_from(channel.number).unwrap_or(i8::MAX),
            format,
            bytes: channel
                .data
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect(),
        });
    }
    Ok(Mesh {
        vertex_count: stored.vertex_count,
        channels,
        indices: MeshIndices::U32(stored.indices.clone()),
        sub_meshes: sub_meshes(stored)?,
    })
}

fn wrap_of(mode: u32) -> Wrap {
    match mode {
        1 => Wrap::Clamp,
        // Mirror once repeats the mirrored image once and then clamps; render-program has no such
        // mode, and the mirror matches it inside one mirrored tile.
        2 | 3 => Wrap::Mirror,
        _ => Wrap::Repeat,
    }
}

fn filter_of(mode: u32) -> Filter {
    match mode {
        0 => Filter::Point,
        2 => Filter::Trilinear,
        _ => Filter::Bilinear,
    }
}

/// The wrap along each axis, filter and anisotropy of a stored texture's sampler. A value the
/// engine does not define reads as the engine's default: repeat and bilinear. The project defines
/// anisotropy levels 0 to 16 and the default as 1, and says nothing different for 0, so 0 and 1
/// both read as no anisotropy and a level above 16 as 16. The sampler applies the level only to
/// a trilinear filter. The mip bias is not carried: wgpu samplers have no LOD bias.
#[must_use]
pub fn sampler_of_stored(sampler: &TextureSampler) -> SamplerState {
    sampler_state(
        [sampler.wrap_u, sampler.wrap_v, sampler.wrap_w],
        sampler.filter,
        sampler.aniso_level,
    )
}

/// The render-plan sampler of a stored texture's sampler, mapping wrap modes and filters the
/// way [`sampler_of_stored`] does. The render-plan sampler carries only wrap along u and v and
/// a filter, so the wrap along w and the anisotropy are dropped.
#[must_use]
pub fn sampler_of_stored_plan(sampler: &TextureSampler) -> worldrunner_render_plan::TextureSampler {
    plan_sampler(sampler_of_stored(sampler))
}

/// The render-plan sampler of a render texture's sampler; see [`sampler_of_stored_plan`].
#[must_use]
pub fn sampler_of_world_plan(sampler: &WorldSampler) -> worldrunner_render_plan::TextureSampler {
    plan_sampler(sampler_of_world(sampler))
}

fn plan_sampler(state: SamplerState) -> worldrunner_render_plan::TextureSampler {
    worldrunner_render_plan::TextureSampler {
        filter: match state.filter {
            Filter::Point => worldrunner_render_plan::TextureFilter::Point,
            Filter::Bilinear => worldrunner_render_plan::TextureFilter::Bilinear,
            Filter::Trilinear => worldrunner_render_plan::TextureFilter::Trilinear,
        },
        wrap_u: plan_wrap(state.wrap_u),
        wrap_v: plan_wrap(state.wrap_v),
    }
}

fn plan_wrap(wrap: Wrap) -> worldrunner_render_plan::TextureWrap {
    match wrap {
        Wrap::Repeat => worldrunner_render_plan::TextureWrap::Repeat,
        Wrap::Clamp => worldrunner_render_plan::TextureWrap::Clamp,
        Wrap::Mirror => worldrunner_render_plan::TextureWrap::Mirror,
    }
}

/// The sampler state of a render texture's sampler; see [`sampler_of_stored`].
#[must_use]
pub fn sampler_of_world(sampler: &WorldSampler) -> SamplerState {
    sampler_state(
        [sampler.wrap_u, sampler.wrap_v, sampler.wrap_w],
        sampler.filter,
        sampler.aniso_level,
    )
}

fn sampler_state(wrap: [u32; 3], filter: u32, aniso_level: u32) -> SamplerState {
    SamplerState {
        wrap_u: wrap_of(wrap[0]),
        wrap_v: wrap_of(wrap[1]),
        wrap_w: wrap_of(wrap[2]),
        filter: filter_of(filter),
        anisotropy: u16::try_from(aniso_level.clamp(1, MAX_ANISO_LEVEL)).unwrap_or(1),
    }
}

/// The highest anisotropy level the host stores.
const MAX_ANISO_LEVEL: u32 = 16;

/// The `GraphicsFormat` of a stored block-compressed texture's blocks and the bytes per 4x4 block,
/// for the engine `TextureFormat`s the device samples as they are: DXT1 (10), DXT5 (12), BC7 (25)
/// and BC4 (26). They follow the texture's colour space. BC4 has no sRGB form, so a BC4 texture
/// that is not linear is decoded like the decoded path reads it. BC6H (24) is handled apart
/// because it is always sent as blocks.
pub(super) fn block_upload(stored: &PlayerTexture) -> Option<(u32, usize, &'static str)> {
    let (srgb, linear, bytes, name) = match stored.format {
        10 => (DXT1_SRGB, DXT1_LINEAR, 8, "DXT1"),
        12 => (DXT5_SRGB, DXT5_LINEAR, 16, "DXT5"),
        25 => (108, 109, 16, "BC7"),
        26 if stored.linear => (102, 102, 8, "BC4"),
        _ => return None,
    };
    Some((if stored.linear { linear } else { srgb }, bytes, name))
}

/// A stored texture with its mip chain as a source texture. Arrays and cubes keep a chain per
/// layer or face, and volumes keep all slices of each level together. Rows stay bottom first,
/// as the engine stores them, which is the orientation
/// of a render texture's rows (see `camera::clip_from_gl`). It is read with `sampler`, or the fixed
/// sampler without one.
///
/// With `blocks`, a DXT1, DXT5, BC4 or BC7 texture whose sides are multiples of four goes to the
/// device as the blocks it was stored in, which sample to the texels the decoder here produces
/// and take a quarter to an eighth of the space. Without it, or for a texture of another size,
/// they are decoded to RGBA8.
///
/// # Errors
/// Fails with the texture's own error when its format is not one the host decodes or its bytes
/// are shorter than its stated levels. A stored array or cube fails when its bytes are not `depth`
/// equal layers of whole mip chains, when it is in a format it has no layout for, and when it is
/// DXT1 or DXT5 and `blocks` is false or its base level is not whole blocks: layers are not
/// decoded. A cube also fails unless it has six square faces. A stored 3D texture fails when its
/// bytes are not the whole chain of levels and when its format is not one it reads as texels: a
/// device samples block-compressed volumes only with a feature the host does not enable.
pub fn texture_of(
    id: TextureId,
    stored: &PlayerTexture,
    sampler: Option<SamplerState>,
    blocks: bool,
) -> Result<SourceTexture, PlayerTextureError> {
    match stored.dimension {
        TextureDimension::D2 => {}
        TextureDimension::D2Array => return layers_of(id, stored, sampler, blocks, Layered::Array),
        TextureDimension::Cube => return layers_of(id, stored, sampler, blocks, Layered::Cube),
        TextureDimension::D3 => return volume_of(id, stored, sampler),
    }
    let mips = stored.mips.max(1);
    let (graphics_format, bytes) =
        if let Some((format, block_bytes, name)) = flat_blocks(stored, blocks) {
            (format, block_levels(stored, mips, name, block_bytes)?)
        } else {
            (
                if stored.linear {
                    RGBA8_LINEAR
                } else {
                    RGBA8_SRGB
                },
                player_rgba8_mips(stored)?,
            )
        };
    Ok(SourceTexture {
        id,
        dimension: SourceDimension::D2,
        size: [stored.width, stored.height],
        graphics_format,
        bytes,
        mips,
        sampler,
    })
}

fn flat_blocks(stored: &PlayerTexture, blocks: bool) -> Option<(u32, usize, &'static str)> {
    if stored.format == BC6H {
        return Some((BC6H_UFLOAT, 16, "BC6H"));
    }
    if blocks && stored.width.is_multiple_of(4) && stored.height.is_multiple_of(4) {
        block_upload(stored)
    } else {
        None
    }
}

/// Copies tightly packed levels in their stored order, including one full block for a sub-block mip.
fn block_levels(
    stored: &PlayerTexture,
    mips: u32,
    format: &'static str,
    block_bytes: usize,
) -> Result<Vec<u8>, PlayerTextureError> {
    if mips > 1 {
        check_levels(stored, mips)?;
    }
    let blocks = |side: u32| side.div_ceil(4) as usize;
    let length = |width, height| blocks(width) * blocks(height) * block_bytes;
    let base = length(stored.width, stored.height);
    let actual = stored.bytes.len();
    if actual < base {
        return Err(PlayerTextureError::Short {
            format,
            width: stored.width,
            height: stored.height,
            needed: base,
            actual,
        });
    }
    let needed = base
        + (1..mips)
            .map(|mip| length((stored.width >> mip).max(1), (stored.height >> mip).max(1)))
            .sum::<usize>();
    stored
        .bytes
        .get(..needed)
        .map(<[u8]>::to_vec)
        .ok_or(PlayerTextureError::Levels {
            mips,
            needed,
            actual,
        })
}
