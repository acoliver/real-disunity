use crate::geometry::GeometryError;
use crate::instances::skin::SkinMeshError;
use crate::terrain::TerrainError;
use crate::terrain_uniform::TerrainUniformError;
use crate::texture::TextureError;

/// Why one scene could not be turned into GPU resources.
#[derive(Debug, thiserror::Error)]
pub enum DrawError {
    #[error("layered terrain is unsupported by the device limits")]
    LayeredLimit,
    #[error(transparent)]
    TerrainPages(
        #[from]
        worldrunner_render_gpu::configuration::ConfigurationError<
            worldrunner_render_gpu::configuration::DriverAllocationError,
        >,
    ),
    #[error(transparent)]
    LayeredGpu(#[from] crate::terrain::pages::layered_gpu::LayeredGpuError),
    #[error(transparent)]
    Layered(#[from] crate::terrain::pages::layered::LayeredError),
    #[error(transparent)]
    Atmosphere(#[from] crate::sky::preparation::PreparationError),
    /// The selected terrain contact samples cannot be sized in GPU address space.
    #[error("terrain contact height buffer byte size overflow")]
    ContactHeightSizeOverflow,
    /// Exact triangle source exceeds the device's buffer or storage binding limit.
    #[error("terrain triangle source needs {required} bytes, device limit is {limit}")]
    TerrainPlaneLimit { required: u64, limit: u64 },
    #[error("terrain instance buffer byte size overflow")]
    TerrainInstanceSizeOverflow,
    /// Terrain instances exceed the device's vertex buffer size limit.
    #[error("terrain instances need {required} bytes, device buffer limit is {limit}")]
    TerrainInstanceLimit { required: u64, limit: u64 },
    /// Contact samples exceed the device buffer or storage binding limit.
    #[error("terrain contact needs {required} bytes, device limit is {limit}")]
    ContactHeightLimit {
        /// Bytes required by the selected terrain geometry.
        required: u64,
        /// Smaller of the buffer and storage binding limits.
        limit: u64,
    },
    /// A replacement names a handle outside its table, or one handle twice.
    #[error("{0}")]
    Replacement(#[source] worldrunner_render_plan::SceneValidationError),
    /// The device refused to create a buffer or texture of a scene upload, almost always because
    /// it is out of memory.
    #[error("the device could not allocate {bytes} bytes for {label}: {reason}")]
    DeviceAllocation {
        /// What the allocation was for.
        label: &'static str,
        /// Bytes the allocation asked for.
        bytes: u64,
        /// What the driver reported.
        reason: String,
    },
    /// The upload would not fit the device's free memory beside what is resident.
    #[error("the scene upload does not fit the device: {0}")]
    Memory(#[from] worldrunner_render_gpu::census::MemoryRefusal),
    #[error(transparent)]
    TexturePreparation(#[from] crate::texture::TextureError),
    /// The scene's skin palettes need more entries than the shader indexes with 32 bits.
    #[error("skin palettes need {entries} entries, beyond the 32-bit palette index")]
    SkinPalette {
        /// Entries the palettes of every pose need.
        entries: u64,
    },
    /// A replacement mesh has a material slot outside the resident table.
    #[error("mesh {mesh} does not fit the resident material table: {source}")]
    MeshMaterialReference {
        /// Table index of the mesh.
        mesh: usize,
        /// The out-of-range material handle.
        #[source]
        source: worldrunner_render_plan::SceneValidationError,
    },
    /// A mesh's skin references do not fit the resident skeleton and pose tables.
    #[error("mesh {mesh} does not fit the resident skin tables: {source}")]
    SkinReference {
        /// Table index of the mesh.
        mesh: usize,
        /// What does not fit.
        #[source]
        source: SkinMeshError,
    },
    /// The device cannot hold the skin palette or read it from the vertex stage.
    #[error(transparent)]
    SkinAdmission(#[from] crate::skinning::admission::SkinAdmissionError),
    #[error(transparent)]
    Submission(#[from] worldrunner_render_gpu::submission::SubmitError),
    /// The environmental profile requests an unsupported stock effect.
    #[error(transparent)]
    Frame(#[from] crate::frame::FrameError),
    #[error(transparent)]
    Upload(#[from] worldrunner_render_gpu::texture::UploadError),
    /// One texture payload could not be read as an uploadable container.
    #[error("scene texture {index} could not be prepared: {source}")]
    Texture {
        /// Index of the offending texture in the scene texture table.
        index: usize,
        /// The underlying container or format failure.
        #[source]
        source: TextureError,
    },
    /// A mesh level names a declared vertex format the scene's table does not have. Appended
    /// meshes carry no table, so their levels must be in the engine formats.
    #[error(
        "mesh {mesh} level {level} names declared vertex format {id}, which the scene does not declare"
    )]
    UnknownDeclaredFormat { mesh: usize, level: usize, id: u16 },
    /// A level has more indices than a draw can name.
    #[error("mesh {mesh} level {level} has {count} indices, beyond the 32-bit index count")]
    IndexCount {
        mesh: usize,
        level: usize,
        count: usize,
    },
    /// The declared levels need more unpack slots than 32-bit uniform offsets reach.
    #[error("declared level unpack slot {slot} lies beyond the 32-bit uniform offsets")]
    DeclaredUnpackSlot { slot: usize },
    /// A game material program the scene cannot draw with.
    #[error(transparent)]
    GameProgram(#[from] crate::object::GameMaterialProgramError),
    /// One mesh level could not be packed into vertex bytes.
    #[error("mesh {mesh} level {level} could not be packed: {source}")]
    Geometry {
        /// Index of the offending mesh in the scene mesh table.
        mesh: usize,
        /// Level index within that mesh's chain.
        level: usize,
        /// The underlying packing failure.
        #[source]
        source: GeometryError,
    },
    /// An appended or replaced resource depends on state the whole resident scene shares, so
    /// only a full replacement can take it.
    #[error("{item} {index} needs the resident scene rebuilt: {reason}")]
    NeedsRebuild {
        /// Which kind of resource: texture, material, mesh or append.
        item: &'static str,
        /// Its table index.
        index: usize,
        /// What it depends on.
        reason: &'static str,
    },
    /// The terrain heightfield could not be tessellated into its mesh.
    #[error("the scene terrain could not be tessellated: {source}")]
    Terrain {
        /// The underlying tessellation failure.
        #[source]
        source: TerrainError,
    },
    /// The terrain grid and surface table could not be encoded for the shader.
    #[error("the scene terrain could not be encoded into its uniform: {source}")]
    TerrainUniform {
        /// The underlying encoding failure.
        #[source]
        source: TerrainUniformError,
    },
    /// A terrain palette layer was missing a map the blend requires.
    ///
    /// Terrain samples all three maps unconditionally, so a layer that lacks
    /// one cannot be substituted with the placeholder the way an object
    /// material's optional map can: every layer of an array texture must agree
    /// on format and extent, and the placeholder agrees with neither.
    #[error("terrain palette layer {layer} has no {map} map")]
    TerrainPaletteMap {
        /// Index of the offending layer in the palette arrays.
        layer: usize,
        /// Which map the layer's material failed to provide.
        map: &'static str,
    },
}
