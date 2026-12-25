//! Retained scene uploads, pipeline-compatible batches, and draw submission.
use crossbeam_utils::atomic::AtomicCell;
use std::array;
use worldrunner_jobs::JobSystem;
use worldrunner_render_gpu::submission::SubmissionAuthority;

use wgpu::BindGroup;
use wgpu::BindGroupLayout;
use wgpu::Buffer;
use wgpu::BufferUsages;
use wgpu::Device;
use wgpu::RenderPass;
use wgpu::Sampler;
use wgpu::Texture;
use wgpu::TextureView;
use wgpu::TextureViewDescriptor;

use worldrunner_render_plan::MaterialHandle;
use worldrunner_render_plan::RenderScene;
use worldrunner_render_plan::TextureHandle;

use crate::frame::FRAME_UNIFORM_BYTES;
use crate::frame::FrameUniform;
use crate::geometry::GeometryError;
use crate::geometry::pack_indices;
use crate::geometry::pack_vertices;
use crate::object::prepared::declared::DeclaredUnpack;
use crate::renderer::ScenePipelines;
use crate::terrain::TerrainError;
use crate::terrain::build_terrain_mesh;
use crate::terrain_uniform::TerrainUniformError;
use crate::terrain_uniform::TerrainUniformState;
use crate::texture::PreparedTexture;
use crate::texture::TextureError;
use crate::texture::prepare_texture;
use crate::upload::FRAME_GROUP;
use crate::upload::placeholder_with_view;
use crate::upload::upload_palette_array;
use crate::upload::upload_texture;
use crate::upload::upload_type_grid;
use worldrunner_render_gpu::resource::upload_buffer;

mod admission;
mod append;
pub use append::PreparedAppend;
pub use append::PreparedReplacements;
pub use append::ResourceBase;
mod resource_storage;
pub use resource_storage::ResourceAllocations;
pub use resource_storage::ResourceReservations;
mod blend_summary;
mod caster_edits;
mod celestial;
mod compaction;
#[cfg(test)]
pub(crate) use compaction::cull::outside_clip;
mod contact;
mod contours;
pub(crate) mod decals;
pub(crate) mod deferred;
pub use deferred::{DeferredRoute, DeferredSlot};
pub(crate) mod local_light_diagnostics;
pub(crate) mod local_lights;
mod skin_poses;
pub(crate) use contours::ContourDraw;
pub use decals::validate_decal_materials;
pub(crate) use lent_meshes::LentLevel;
pub(crate) use lent_meshes::LentMesh;
pub use local_light_diagnostics::{
    LOCAL_LIGHT_HISTOGRAM_BINS, LocalLightCapture, LocalLightDiagnostics,
    LocalLightDiagnosticsError, LocalLightHistogram, LocalLightHistogramSummary,
    PendingLocalLightDiagnostics,
};
pub use local_lights::LocalLightFrameStatistics;
mod descriptors;
pub use descriptors::validate_object_placement;
mod dynamic;
mod lent_meshes;
mod lod_material;
mod mesh_arena;
use mesh_arena::GpuMesh;
use mesh_arena::MeshArena;
mod object_runtime;
pub(crate) mod overlay;
pub use overlay::OverlayInstallError;
mod pages;
pub(crate) mod pass_statistics;
mod programs;
mod publication;
mod raw;
mod retained;
pub use retained::reflections_enabled;
mod effect_statistics;
pub(crate) mod geometry_statistics;
mod statistics;
pub use effect_statistics::EffectEnabled;
pub use effect_statistics::EffectStatistics;
pub use effect_statistics::PassExecution;
pub use effect_statistics::PassInstallation;
pub use effect_statistics::ReceiverBinding;
pub use effect_statistics::ReceiverBindings;
pub use effect_statistics::ShadowStatistics;
pub use effect_statistics::SsaoStatistics;
pub use geometry_statistics::TerrainGeometryStatistics;
pub use geometry_statistics::TerrainLeafIdentity;
pub use geometry_statistics::TerrainStreamingStatistics;
pub use pass_statistics::ObjectDraws;
pub use pass_statistics::ObjectRecording;
pub use pass_statistics::PassDrawStatistics;
mod streaming;
mod terrain_runtime;
pub(crate) use publication::ColorDraw;
pub(crate) use publication::DrawPublications;
pub(crate) use publication::DrawnObjects;
pub(crate) use publication::SceneDrawn;
pub(crate) use publication::SelectionPublication;
pub use statistics::DrawCount;
pub use statistics::ResourceStatistics;
pub use statistics::SceneStatistics;
pub use statistics::TerrainPageStatistics;
pub use streaming::TerrainChunkBuffers;
pub use streaming::TerrainChunkDraw;
pub use streaming::TerrainChunkEdge;
pub use streaming::TerrainChunkNeighbor;
pub use streaming::TerrainChunkViewError;
pub use streaming::TerrainGeometryRequest;
#[cfg(test)]
pub(crate) use streaming::await_builds;
#[cfg(test)]
pub(crate) use terrain_runtime::paths as terrain_paths;
mod visibility;
pub use crate::instances::InstanceError;
pub use crate::instances::InstanceHandle;
pub use crate::instances::InstanceWrite;
use crate::instances::Instances;
pub use crate::instances::skin::SkinMeshError;
use visibility::MeshSelection;
pub use visibility::ViewStats;

/// Which pass a colour-pass draw records for, which decides whether the forward-only draws follow
/// the objects and the terrain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    /// The forward pass: then the sky, the celestial meshes and the dynamic meshes.
    Forward,
    /// The metadata prepass: objects and terrain only.
    Prepass,
    /// The capture terms: objects and terrain only.
    Capture,
}

#[cfg(test)]
thread_local! {
    pub(crate) static STREAMING_PREPARATIONS: std::cell::RefCell<Option<Vec<StreamingPreparation>>> = const { std::cell::RefCell::new(None) };
}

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

/// One terrain level held as the buffer pair a draw needs.
#[derive(Clone, Debug)]
pub(crate) struct GpuLod {
    pub(crate) vertices: Buffer,
    pub(crate) indices: Buffer,
    pub(crate) index_count: u32,
    /// The census count of a streamed level's buffers, released with its last clone; `None` for
    /// a level counted elsewhere.
    pub(crate) _counted: Option<worldrunner_render_gpu::census::CensusEntry>,
}

/// The terrain surface, as the one draw it has become.
///
/// There is no material index and no batch table entry here. Terrain is a
/// single mesh drawn once, with its own prepared pipeline and material set, so the
/// indirection the object path needs to share meshes between placements would
/// only obscure that.
#[derive(Debug)]
struct GpuTerrain {
    lod: Option<GpuLod>,
    streaming: Option<streaming::Streaming>,
    instances: Buffer,
    bounds: visibility::Bounds,
    page_bounds: [f32; 4],
    page_elevation: [f32; 2],
    /// The stock page pool, present while the camera passes draw the terrain.
    pages: parking_lot::RwLock<
        Option<std::sync::Arc<parking_lot::RwLock<crate::terrain::pages::scene::ScenePages>>>,
    >,
    /// What the stock page pool is made from, kept so that it is made again when the terrain
    /// stops being replaced.
    page_setup: Option<crate::terrain::pages::scene::PageSetup>,
    layered: Option<std::sync::Arc<crate::terrain::pages::layered_gpu::LayeredGpuSource>>,
    /// What the program runtime draws are lent, held by every draw made from it.
    resources: std::sync::Arc<crate::terrain::prepared::Resources>,
    /// The pipelines, material sets and chunk geometry prepared for the program runtime.
    prepared: crate::terrain::prepared::PreparedTerrain,
    authority: worldrunner_render_gpu::submission::SubmissionAuthority,
}

/// Resources the bind groups reference.
///
/// wgpu reference-counts these internally, so dropping them here would not
/// invalidate the bind groups that use them. They are kept anyway, so that the
/// lifetime of a scene's GPU memory is visible in this type rather than
/// implied by another crate's internals.
#[derive(Debug)]
struct Retained {
    contact_heights: Buffer,
    /// Scene textures, counted under `ResourceClass::Texture` while resident.
    textures: Vec<worldrunner_render_gpu::census::Tracked<Texture>>,
    /// The table as the game's passes are lent it, made on first use and dropped whenever
    /// `textures` changes.
    lent_textures: parking_lot::RwLock<Option<std::sync::Arc<[Texture]>>>,
    /// The mesh table as the game's passes are lent it, kept the same way.
    lent_meshes: parking_lot::RwLock<Option<std::sync::Arc<[lent_meshes::LentMesh]>>>,
    placeholder: Texture,
    sampler: Sampler,
    material_uniforms: Vec<Buffer>,
}

/// One scene resident on the GPU, ready to draw. Every pass of a frame may read it from the
/// thread that records the pass.
#[derive(Debug)]
pub struct SceneGpu {
    device: Device,
    census: worldrunner_render_gpu::census::MemoryCensus,
    pub(crate) pass_counters: pass_statistics::PassCounters,
    effect_statistics: std::sync::Arc<crossbeam_utils::atomic::AtomicCell<EffectStatistics>>,
    resource_counters: statistics::ResourceCounters,
    decal_counts: std::sync::Arc<crossbeam_utils::atomic::AtomicCell<[usize; 2]>>,
    decals: decals::Decals,
    sky: Option<crate::sky::Sky>,
    celestial: Option<crate::sky::meshes::Meshes>,
    /// The scene's deferred route, which plans the engine G-buffer pass.
    deferred: Option<deferred::Deferred>,
    declared_resources: Option<crate::compositor::GameResources>,
    declared_programs: Option<crate::object::GameMaterialPrograms>,
    declared_route: Option<deferred::DeferredRoute>,
    casters: caster_edits::CasterEdits,
    pub(crate) ssao: Option<worldrunner_render_plan::SceneSsao>,
    pub(crate) post: worldrunner_render_post::HdrPostSettings,
    pub(crate) ssr: Option<worldrunner_render_plan::SceneSsr>,
    pub(crate) water: Vec<worldrunner_render_plan::SceneWaterBody>,
    pub(crate) water_inputs: Vec<[Option<TextureView>; 3]>,
    frame_buffer: Buffer,
    frame_group: BindGroup,
    local_lights: local_lights::PackedLights,
    light_capture: std::sync::Weak<local_light_diagnostics::Capture>,
    frame_slots: Vec<(Buffer, BindGroup)>,
    /// The committed frame group and the frame slot whose uniform it binds.
    committed_frame_group: std::sync::Arc<parking_lot::RwLock<decals::FrameBinding>>,
    /// What the program runtime draws objects with: the resources each material lends, and the
    /// sets and pipelines prepared from them.
    objects: crate::object::prepared::PreparedObjects,
    /// Packs the levels of every mesh the scene uploads or replaces.
    arena: MeshArena,
    meshes: Vec<GpuMesh>,
    mesh_selection: Vec<MeshSelection>,
    instances: Instances,
    instance_history:
        std::sync::Arc<parking_lot::RwLock<Vec<crate::instances::history::Candidate>>>,
    frame: std::sync::Arc<crossbeam_utils::atomic::AtomicCell<Option<FrameUniform>>>,
    drawing_frame: parking_lot::RwLock<
        Option<(
            worldrunner_render_gpu::submission::Publications,
            FrameUniform,
            decals::FrameBinding,
        )>,
    >,
    views: [selection_reuse::View; 5],
    caster_fits: selection_reuse::CasterFits,
    /// The pairs the batches draw, until a placement or table changes.
    drawn_pair_memo: parking_lot::RwLock<object_runtime::DrawnPairs>,
    blend_summary: blend_summary::BlendSummary,
    /// What the recording sinks of the scene's passes fill: each recording takes one for itself
    /// and returns it, so a pass reuses the storage an earlier pass grew.
    sink_scratch: object_runtime::ScratchPool,
    /// What every view's selection reads of each batch that holds while no placement or table
    /// changes.
    placement_rows: parking_lot::RwLock<visibility::PlacementRows>,
    /// The shared job system a frame's view selection runs on.
    tasks: &'static JobSystem,
    /// The instance mirror and pipelines every view's compaction gathers with.
    gather: compaction::Shared,
    terrain: Option<GpuTerrain>,
    /// Whether a game feature draws the terrain surface; set by the renderer each frame.
    terrain_surface_replaced: crossbeam_utils::atomic::AtomicCell<bool>,
    /// Whether the device runs indirect draws, from the negotiated device at upload; a test
    /// override replaces it so the direct path can be exercised on a capable device.
    pub(crate) indirect_draws: crossbeam_utils::atomic::AtomicCell<bool>,
    pub(crate) overlay: Option<std::sync::Arc<overlay::OverlayGpu>>,
    // Scene replacements can share buffers until one of the two scenes is dropped.
    overlay_lineage: std::sync::Arc<parking_lot::RwLock<crate::dynamic::StreamResidency>>,
    dynamic: crate::dynamic::DynamicGpu,
    player: programs::PlayerWork,
    unlit: crate::dynamic::UnlitRuntime,
    retained: Retained,
}

const _: () = worldrunner_render_post::assert_send_sync::<SceneGpu>();

fn mesh_selections(scene: &RenderScene) -> Vec<MeshSelection> {
    scene
        .geometry()
        .meshes()
        .iter()
        .map(MeshSelection::new)
        .collect()
}

fn upload_skin_palette(device: &Device, palette: &crate::skinning::ScenePalette) -> Option<Buffer> {
    // Written in place when the host updates a pose.
    (!palette.is_empty()).then(|| {
        upload_buffer(
            device,
            "scene skin palette",
            BufferUsages::STORAGE | BufferUsages::COPY_DST,
            palette.bytes(),
        )
    })
}

fn upload_scene_materials(
    device: &Device,
    scene: &RenderScene,
    views: &[TextureView],
    placeholder: &TextureView,
    heights: &Buffer,
) -> resources::MaterialUpload {
    resources::upload_materials(
        device,
        scene,
        &resources::MaterialBindings {
            views,
            placeholder,
            heights,
        },
    )
}

fn material_sampler(device: &Device) -> Sampler {
    device.create_sampler(&crate::upload::material_sampler_descriptor(
        worldrunner_render_plan::TextureAnisotropy::default(),
    ))
}

fn upload_sky(
    device: &Device,
    authority: &SubmissionAuthority,
    scene: &RenderScene,
    pipelines: &ScenePipelines,
    views: &[TextureView],
    white: &TextureView,
) -> Result<Option<crate::sky::Sky>, DrawError> {
    crate::sky::Sky::upload(device, scene, pipelines, views, white, authority).map_err(|error| {
        match error {
            crate::sky::preparation::PreparationError::Memory(memory) => DrawError::Memory(memory),
            error => DrawError::Atmosphere(error),
        }
    })
}

impl SceneGpu {
    /// The full-resolution terrain type grid for game programs, when terrain is resident.
    pub fn terrain_type_grid(&self) -> Option<(&wgpu::TextureView, [u32; 2])> {
        self.terrain.as_ref().map(|terrain| {
            let scene = terrain.resources.scene.as_ref();
            (
                &terrain.resources.grid_view,
                [scene.columns(), scene.rows()],
            )
        })
    }

    /// Every resident scene texture by table index, as one shared snapshot that stays the same
    /// object until an append or a texture replacement changes the table.
    pub(crate) fn lent_textures(&self) -> std::sync::Arc<[Texture]> {
        self.retained
            .lent_textures
            .write()
            .get_or_insert_with(|| {
                self.retained
                    .textures
                    .iter()
                    .map(|texture| (**texture).clone())
                    .collect()
            })
            .clone()
    }

    /// Uploads every texture, material, mesh and placement of one CPU-prepared scene, sharing
    /// unchanged streamed chunk buffers with `previous`, the preceding retained generation.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError`] for unsupported profiles or GPU upload constraints.
    pub fn upload(
        device: &Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        prepared: PreparedScene,
        pipelines: &ScenePipelines,
        previous: Option<&Self>,
    ) -> Result<Self, DrawError> {
        let scene = &prepared.scene;
        prepared.validate_device(device, pipelines)?;
        let storage = prepared.resident_allocations().merged();
        admission::admit(device, authority.census(), &storage)?;
        let contact_heights = contact::height_buffer(device, &prepared.contact)?;
        let (textures, views) = upload_textures(device, authority, &prepared.textures)?;
        let (placeholder, placeholder_view) = placeholder_with_view(device, authority);
        let sampler = material_sampler(device);
        let (material_uniforms, material_imports) =
            upload_scene_materials(device, scene, &views, &placeholder_view, &contact_heights);
        let arena =
            MeshArena::new(mesh_arena::MAX_CHUNK_BYTES.min(device.limits().max_buffer_size));
        let unpack = DeclaredUnpack::new(device, authority.census(), scene)?;
        let meshes = arena.upload(
            device,
            authority.census(),
            &prepared.meshes,
            |mesh, level| unpack.slot(mesh, level).map(|(offset, _)| offset),
        )?;
        let palette = upload_skin_palette(device, &prepared.palette);
        let objects = prepared_objects(
            unpack,
            authority,
            (material_imports, palette),
            scene,
            pipelines,
        );
        let terrain = resources::upload_terrain(device, authority, &prepared, &sampler, previous)?;
        let (decals, frame_slots) =
            decals::Decals::allocate(device, authority, &prepared, pipelines.frame_layout())?;
        let gpu = Self {
            device: device.clone(),
            census: authority.census().clone(),
            pass_counters: pass_statistics::PassCounters::default(),
            effect_statistics: std::sync::Arc::default(),
            resource_counters: statistics::ResourceCounters::new(&prepared),
            decal_counts: std::sync::Arc::default(),
            committed_frame_group: std::sync::Arc::new(parking_lot::RwLock::new(decals.binding())),
            decals,
            celestial: celestial::upload(device, authority, scene, pipelines, &meshes)?,
            deferred: None,
            declared_resources: None,
            declared_programs: None,
            declared_route: None,
            sky: upload_sky(
                device,
                authority,
                scene,
                pipelines,
                &views,
                &placeholder_view,
            )?,
            casters: caster_edits::CasterEdits::default(),
            post: resources::post_settings(scene)?,
            ssr: scene.effects().and_then(|effects| effects.ssr()).copied(),
            ssao: scene.effects().and_then(|effects| effects.ssao()).copied(),
            water: water_bodies(scene),
            water_inputs: crate::water::surface::inputs(scene, &views),
            frame_buffer: frame_slots[0].0.clone(),
            frame_group: frame_slots[0].1.clone(),
            frame_slots,
            local_lights: local_lights::PackedLights::new(prepared.scene.local_lights()),
            light_capture: std::sync::Weak::new(),
            objects,
            arena,
            meshes,
            mesh_selection: prepared.selection,
            instances: Instances::new(scene)
                .tracking_previous(pipelines.writes_velocity())
                .counted(authority.census().clone()),
            frame: std::sync::Arc::new(crossbeam_utils::atomic::AtomicCell::new(None)),
            drawing_frame: parking_lot::RwLock::new(None),
            instance_history: std::sync::Arc::default(),
            views: Default::default(),
            caster_fits: selection_reuse::CasterFits::default(),
            drawn_pair_memo: parking_lot::RwLock::default(),
            blend_summary: blend_summary::BlendSummary::default(),
            sink_scratch: object_runtime::ScratchPool::default(),
            placement_rows: parking_lot::RwLock::default(),
            tasks: JobSystem::shared(),
            gather: compaction::Shared::default(),
            terrain,
            terrain_surface_replaced: AtomicCell::new(prepared.terrain_surface_replaced),
            indirect_draws: AtomicCell::new(authority.supports_indirect_draws()),
            overlay: previous.and_then(|gpu| gpu.overlay.clone()),
            overlay_lineage: overlay::lineage(device, authority, previous),
            dynamic: crate::dynamic::DynamicGpu::default(),
            player: programs::PlayerWork::default(),
            unlit: crate::dynamic::UnlitRuntime::default(),
            retained: Retained {
                contact_heights,
                textures,
                lent_textures: parking_lot::RwLock::new(None),
                lent_meshes: parking_lot::RwLock::new(None),
                placeholder,
                sampler,
                material_uniforms,
            },
        };
        gpu.finish_upload(device, authority, scene)
    }

    /// Writes the per-frame uniform the next draw will read.
    /// Takes `programs` as the game material programs the scene's declared-format levels draw
    /// with, one per declared format, replacing any registered before. Shadow casters draw those
    /// levels with them from the next frame; a format without a program draws nothing.
    ///
    /// # Errors
    /// [`DrawError::GameProgram`] for a program of a format the scene does not declare, or whose
    /// vertex locations collide with the engine instance stream; nothing changes then.
    /// Replaces the route's resident resource store, independent of renderer-generation stores.
    pub fn set_declared_resources(&mut self, resources: crate::compositor::GameResources) {
        self.declared_resources = Some(resources);
    }

    /// Returns the route's resident resource store, if one has been registered.
    pub fn declared_resources(&self) -> Option<&crate::compositor::GameResources> {
        self.declared_resources.as_ref()
    }

    /// Carries declared route state across a retained resource edit without re-registering a
    /// second store for the same resident route.
    pub fn retain_declared_route_from(&mut self, previous: &Self) -> Result<(), DrawError> {
        self.declared_resources
            .clone_from(&previous.declared_resources);
        if let Some(programs) = &previous.declared_programs {
            self.set_game_material_programs(programs)?;
        }
        let slot = previous.deferred_slot();
        self.set_deferred_route_with_slot(previous.declared_route.clone(), slot);
        Ok(())
    }

    pub fn set_game_material_programs(
        &mut self,
        programs: &crate::object::GameMaterialPrograms,
    ) -> Result<(), DrawError> {
        let materials = programs
            .iter()
            .flat_map(|(_, program)| program.materials.keys().copied())
            .collect();
        if self.instances.declared_materials_have_foliage(&materials) {
            return Err(crate::object::prepared::GameProgramError::EngineFoliage.into());
        }
        self.objects
            .set_game_programs(programs, &self.device, &self.census)?;
        self.instances.set_declared_object_ids(&materials);
        self.instances
            .set_game_displacements(programs.iter().flat_map(|(_, program)| {
                program
                    .materials
                    .keys()
                    .map(|&material| (material, program.caster_displacement))
            }));
        self.declared_programs
            .get_or_insert_with(|| programs.clone())
            .clone_from(programs);
        Ok(())
    }

    /// How far the vertices of `material` may move from rest, which widens its caster bounds.
    #[cfg(test)]
    pub(crate) fn wind_extent(&self, material: usize) -> glam::Vec3 {
        self.instances.wind_extent(material)
    }

    pub fn set_frame(&self, writer: &SubmissionAuthority, frame: FrameUniform) {
        let bytes = self.decals.prepare(&frame, &self.frame_buffer);
        self.decal_counts
            .store([decals::selected_count(&bytes), self.decals.count()]);
        self.frame.store(Some(frame));
        *self.committed_frame_group.write() = self.decals.binding();
        *self.drawing_frame.write() = None;
        self.local_lights
            .write(writer, self.decals.slot, self.decals.light_buffer());
        writer.write_buffer(&self.frame_buffer, 0, &frame.to_bytes());
        writer.write_buffer(
            self.decals.previous_buffer(),
            0,
            &frame.previous_frame_bytes(),
        );
        writer.write_buffer(&self.decals.buffers[self.decals.slot], 0, &bytes);
    }

    pub(crate) fn draw_prepass(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: &ScenePipelines,
        group: &BindGroup,
    ) -> Result<DrawnObjects, worldrunner_render_post::FrameError> {
        // Both passes consume the same camera selection, compacted instances and terrain stream.
        // The forward-only draws are appended after that paired prefix.
        pass.set_bind_group(3, group, &[]);
        Ok(self
            .draw_color_pass(pass, pipelines, None, Route::Prepass)?
            .drawn)
    }

    /// The forward pass's draws after terrain and objects.
    fn draw_forward_tail(
        &self,
        pass: &mut RenderPass<'_>,
        frame_group: &BindGroup,
        pipelines: &ScenePipelines,
    ) -> DrawCount {
        let mut sky_count = DrawCount::default();
        if let Some(sky) = &self.sky {
            sky_count = sky.draw_targets(pass, frame_group, pipelines.sky_variant());
        }
        if let Some(meshes) = &self.celestial {
            self.sky
                .as_ref()
                .expect("celestial atmosphere")
                .bind_background(pass, frame_group);
            meshes.draw(pass, pipelines.sky_variant());
        }
        self.dynamic
            .draw(pass, self.drawing_frame_slot(), pipelines);
        sky_count
    }

    pub(crate) fn draw_shadowed(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: &ScenePipelines,
        shadow: &BindGroup,
    ) -> Result<ColorDraw, worldrunner_render_post::FrameError> {
        self.draw_color(pass, pipelines, Some(shadow))
    }

    pub(crate) fn draw_opaque_capture(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: &ScenePipelines,
        shadow: Option<&BindGroup>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        self.draw_color_pass(pass, pipelines, shadow, Route::Capture)?;
        Ok(())
    }

    pub(crate) fn draw_color(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: &ScenePipelines,
        shadow: Option<&BindGroup>,
    ) -> Result<ColorDraw, worldrunner_render_post::FrameError> {
        self.draw_color_pass(pass, pipelines, shadow, Route::Forward)
    }

    fn drawing_uniform(&self) -> FrameUniform {
        self.drawing_frame
            .read()
            .as_ref()
            .and_then(|(owner, frame, _)| {
                worldrunner_render_gpu::submission::Publications::current()
                    .filter(|current| current.same_transaction(owner))
                    .map(|_| *frame)
            })
            .or_else(|| self.frame.load())
            .expect("set frame before drawing")
    }

    /// The pipelines a draw in `frame` records with: the sibling of `pipelines` that matches the
    /// scene's AO receiver and the frame's specular convention and winding.
    fn selected_pipelines(
        &self,
        pipelines: &ScenePipelines,
        frame: &FrameUniform,
    ) -> ScenePipelines {
        let receiver = self
            .ssao
            .map_or(worldrunner_render_plan::SceneSsaoReceiver::Nearest, |ao| {
                ao.receiver
            });
        pipelines
            .for_receiver(receiver)
            .for_raster(frame.specular_convention, frame.front_face())
    }

    // Pair both passes here so object batches, compacted instances and terrain primitives
    // retain the same API order. The last surface in that order wins an exact depth tie.
    fn draw_color_pass(
        &self,
        pass: &mut RenderPass<'_>,
        pipelines: &ScenePipelines,
        shadow: Option<&BindGroup>,
        route: Route,
    ) -> Result<ColorDraw, worldrunner_render_post::FrameError> {
        if pipelines.depth != crate::renderer::depth::DepthMode::Independent {
            pass.set_stencil_reference(crate::renderer::depth::STENCIL_REFERENCE);
        }
        let frame = self.drawing_uniform();
        let selected = self.selected_pipelines(pipelines, &frame);
        let frame_group = self.drawing_frame_group();
        let diagnostic = (route == Route::Forward)
            .then(|| self.instrument_forward(&selected))
            .flatten();
        let diagnostic_group = diagnostic.as_ref().map(|lit| self.forward_frame_group(lit));
        let light_statistics = diagnostic
            .as_ref()
            .and_then(|_| self.forward_light_statistics());
        let lit = diagnostic.as_ref().unwrap_or(&selected);
        let drawn = self.draw_objects_prepared(
            pass,
            diagnostic_group.as_ref().unwrap_or(&frame_group),
            lit.object_context(),
        )?;
        let (terrain, terrain_bound) = self.draw_terrain_runtime(pass, lit, shadow);
        let sky_count = if route == Route::Forward {
            self.draw_forward_tail(pass, &frame_group, &selected)
        } else {
            DrawCount::default()
        };
        Ok(ColorDraw {
            drawn,
            terrain,
            sky: sky_count,
            shadows: ReceiverBindings::new(shadow.is_some(), terrain_bound && shadow.is_some()),
            ssao: ReceiverBindings::new(
                lit.has_ao_receiver(),
                terrain_bound && lit.has_ao_receiver(),
            ),
            light_statistics,
        })
    }

    /// Owned statistics from the most recently submitted main-camera pass.
    pub fn view_stats(&self) -> ViewStats {
        self.views[selection_reuse::CAMERA]
            .published
            .read()
            .stats
            .clone()
    }

    /// Owned statistics from the most recently submitted shadow cascade zero.
    pub fn shadow_view_stats(&self) -> ViewStats {
        self.cascade_view_stats(0)
    }

    /// Owned statistics for one of the four supported shadow view indices.
    pub fn cascade_view_stats(&self, index: usize) -> ViewStats {
        self.views[index + 1].published.read().stats.clone()
    }

    pub(crate) fn has_transmission(&self) -> bool {
        self.instances.batches.iter().any(|(key, batch)| {
            batch.has_instances()
                && (self.instances.transmission[key.2]
                    || self.mesh_selection[key.1]
                        .material_slots
                        .iter()
                        .flatten()
                        .flatten()
                        .any(|slot| self.instances.transmission[slot.material().raw() as usize]))
        })
    }

    pub(crate) fn has_shadow_receivers(&self) -> bool {
        self.terrain.is_some()
            || self
                .instances
                .batches
                .values()
                .any(crate::instances::batch::InstanceBatch::has_instances)
    }

    /// Relief fragment-depth equivalence must be proved before consuming its metadata winner.
    pub(crate) fn has_relief(&self) -> bool {
        visibility::has_relief(&self.instances, &self.mesh_selection)
    }
}

use resources::upload_textures;

mod environment;
mod prepared;
mod resources;
mod selection_reuse;
mod slice_hull;
pub(crate) use selection_reuse::ShadowCascade;
pub(crate) use slice_hull::SliceHull;
#[cfg(test)]
pub(crate) use slice_hull::UNCULLED as UNCULLED_CASCADES;
#[cfg(test)]
pub(crate) use streaming::casters::CAMERA_CASTERS;
pub mod source_environment;
pub use prepared::PreparedScene;

#[cfg(test)]
mod test_hooks;
#[cfg(test)]
pub(crate) use test_hooks::StreamingPreparation;
#[cfg(test)]
pub(crate) mod tests;

fn water_bodies(scene: &RenderScene) -> Vec<worldrunner_render_plan::SceneWaterBody> {
    scene
        .effects()
        .map_or_else(Vec::new, |effects| effects.water_bodies().to_vec())
}

mod fade;

#[cfg(test)]
mod statistics_tests;

/// The objects of an uploaded scene: what each material lends, the skin palette and the vertex
/// formats the scene declares, with the object pipelines of `pipelines` built ahead of drawing.
fn prepared_objects(
    unpack: DeclaredUnpack,
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    (materials, palette): (Vec<crate::object::prepared::LentMaterial>, Option<Buffer>),
    scene: &worldrunner_render_plan::RenderScene,
    pipelines: &ScenePipelines,
) -> crate::object::prepared::PreparedObjects {
    let objects =
        crate::object::prepared::PreparedObjects::new(authority.clone(), materials, palette)
            .declaring(scene.geometry().declared_formats(), unpack);
    objects.warm(pipelines.object_context());
    objects
}
