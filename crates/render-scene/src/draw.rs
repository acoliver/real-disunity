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
use crate::geometry::pack_indices;
use crate::geometry::pack_vertices;
use crate::object::prepared::declared::DeclaredUnpack;
use crate::renderer::ScenePipelines;
use crate::terrain::build_terrain_mesh;
use crate::terrain_uniform::TerrainUniformState;
use crate::texture::PreparedTexture;
use crate::texture::prepare_texture;
use crate::upload::FRAME_GROUP;
use crate::upload::upload_palette_array;
use crate::upload::upload_texture;
use crate::upload::upload_type_grid;
use worldrunner_render_gpu::resource::upload_buffer;

mod admission;
mod error;
pub use error::DrawError;
mod append;
mod game_inputs;
mod retired;
pub use append::PreparedAppend;
pub use append::PreparedReplacements;
pub use append::ResourceBase;
mod resource_storage;
pub use resource_storage::ResourceAllocations;
pub use resource_storage::ResourceReservations;
mod blend_summary;
mod caster_edits;
mod caster_report;
mod celestial;
mod compaction;
#[cfg(test)]
pub(crate) use compaction::cull::outside_clip;
mod contact;
mod contours;
pub(crate) mod decals;
pub(crate) mod deferred;
pub(crate) use deferred::GbufferFrame;
pub use deferred::{
    DeclaredChoiceConstants, DeclaredFrame, DeclaredFrameSource, DeclaredFrameView,
    DeclaredPoseLookup, DeferredRoute, DeferredSlot,
};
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
pub use caster_report::{ShadowCasterReport, ShadowCasterRow, ShadowCasterStage};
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
mod view_queries;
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

/// One terrain level held as the buffer pair a draw needs.
#[derive(Clone, Debug)]
pub(crate) struct GpuLod {
    pub(crate) vertices: worldrunner_render_gpu::census::Tracked<Buffer>,
    pub(crate) indices: worldrunner_render_gpu::census::Tracked<Buffer>,
    pub(crate) index_count: u32,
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
    instances: worldrunner_render_gpu::census::Tracked<Buffer>,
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
    contact_heights: worldrunner_render_gpu::census::Tracked<Buffer>,
    /// Scene textures, counted under `ResourceClass::Texture` while resident.
    textures: Vec<worldrunner_render_gpu::census::Tracked<Texture>>,
    /// The table as the game's passes are lent it, made on first use and dropped whenever
    /// `textures` changes.
    lent_textures: parking_lot::RwLock<Option<std::sync::Arc<[Texture]>>>,
    /// The mesh table as the game's passes are lent it, kept the same way.
    lent_meshes: parking_lot::RwLock<Option<std::sync::Arc<[lent_meshes::LentMesh]>>>,
    placeholder: worldrunner_render_gpu::census::Tracked<Texture>,
    sampler: Sampler,
    material_uniforms: Vec<worldrunner_render_gpu::census::Tracked<Buffer>>,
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
    frame_buffer: worldrunner_render_gpu::census::Tracked<Buffer>,
    frame_group: BindGroup,
    local_lights: local_lights::PackedLights,
    light_capture: std::sync::Weak<local_light_diagnostics::Capture>,
    frame_slots: Vec<resources::FrameSlot>,
    /// The committed frame group and the frame slot whose uniform it binds.
    committed_frame_group: std::sync::Arc<parking_lot::RwLock<decals::FrameBinding>>,
    /// What the program runtime draws objects with: the resources each material lends, and the
    /// sets and pipelines prepared from them.
    objects: crate::object::prepared::PreparedObjects,
    /// Packs the levels of every mesh the scene uploads or replaces.
    arena: MeshArena,
    meshes: Vec<GpuMesh>,
    mesh_selection: Vec<MeshSelection>,
    pub(crate) instances: Instances,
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
    /// Whether cascades cull their casters on the GPU; only a test turns it off.
    #[cfg(test)]
    cascade_culling: crossbeam_utils::atomic::AtomicCell<bool>,
    pub(crate) overlay: Option<std::sync::Arc<overlay::OverlayGpu>>,
    // Scene replacements can share buffers until one of the two scenes is dropped.
    overlay_lineage: std::sync::Arc<parking_lot::RwLock<crate::dynamic::StreamResidency>>,
    dynamic: crate::dynamic::DynamicGpu,
    player: programs::PlayerWork,
    unlit: crate::dynamic::UnlitRuntime,
    retained: Retained,
    retired: retired::RetiredResources,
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

impl SceneGpu {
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

    /// How far the vertices of `material` may move from rest, which widens its caster bounds.
    #[cfg(test)]
    pub(crate) fn wind_extent(&self, material: usize) -> glam::Vec3 {
        self.instances.wind_extent(material)
    }

    /// Drops replaced storage after its last submitted use has completed.
    pub fn collect_completed_resources(&mut self, completed: u64) {
        self.retired.collect(completed);
    }

    /// Writes the per-frame uniform the next draw will read.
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
}

use resources::upload_textures;

mod environment;
mod prepared;
mod resources;
mod scene_upload;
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
    (materials, palette): (
        Vec<crate::object::prepared::LentMaterial>,
        Option<worldrunner_render_gpu::census::Tracked<Buffer>>,
    ),
    scene: &worldrunner_render_plan::RenderScene,
    pipelines: &ScenePipelines,
) -> crate::object::prepared::PreparedObjects {
    let objects =
        crate::object::prepared::PreparedObjects::new(authority.clone(), materials, palette)
            .declaring(scene.geometry().declared_formats(), unpack);
    objects.warm(pipelines.object_context());
    objects
}
