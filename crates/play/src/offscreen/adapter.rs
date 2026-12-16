//! The adapter a host calls each frame: it loads and uploads what a snapshot needs, maps the
//! snapshot onto an [`OffscreenFrame`](worldrunner_render_program::unity::offscreen::frame::OffscreenFrame) and builds the frame's operations.
//!
//! Shaders, meshes and stored textures are registered with the [`OffscreenState`] once and again
//! when they change. A shader is registered again when its world shader changes, and a
//! mesh or texture when the managed engine's generation of it rises.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Instant;

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::runtime::{BufferHandle, ProgramArena, ProgramRuntime};
use worldrunner_render_program::unity::offscreen::frame::{
    ChannelFormat, Mesh, MeshChannel, MeshIndices, OffscreenFrame, SubMesh,
};
use worldrunner_render_program::unity::offscreen::{
    BuildKind, BuildMetrics, BuildOffer, OffscreenError, OffscreenOperations, OffscreenState,
};
use worldrunner_world_simulation::graphics::{
    ComputeBufferId, OffscreenWork, PropertyValue, RendererView, ShaderId as WorldShaderId,
    TextureRef, WorldShader,
};

use self::list_plan::classify_play_draw_list;
use super::assets::Assets;
use super::bounds::Bounds;
use super::defaults::DefaultTexture;
use super::frame::FrameStorage;
use super::frame::{
    Adapted, Available, BLIT_MESH, MaterialCache, PASS_TAG, ProducerSelection, Report, Settings,
    ShaderInfo, adapt_retained,
};
use super::ids;
use super::script::temporary_ids;
use super::shaders::{ShaderLoader, ShaderSupply, load_world_shader};
use super::stand_ins::StandInReason;
use super::ui_snapshot::is_snapshot_copy;
use super::{FrameWork, UiFrame};
use worldrunner_world_simulation::graphics::GraphicsSnapshot;

mod isolation;
mod list_plan;
mod meshes;
mod offer_detail;
mod reclaim;
#[cfg(test)]
mod reclaim_targets_test;
mod terminal;
mod textures;

pub(super) struct Gpu<'a> {
    pub(super) state: &'a mut OffscreenState,
    pub(super) runtime: &'a mut ProgramRuntime,
}

#[derive(Clone, Copy)]
pub(super) struct AdaptInputs<'a> {
    pub(super) probe: bool,
    pub(super) settling: Settling,
    pub(super) producer: Option<ProducerSelection<'a>>,
    pub(super) buffers: &'a BTreeMap<ComputeBufferId, BufferHandle>,
}

pub(crate) use reclaim::Settling;
pub(crate) use terminal::{BuiltOperations, ProducerDiagnostic, build_terminal};

/// What the adapter keeps between frames.
pub struct OffscreenAdapter {
    supply: Box<dyn ShaderSupply>,
    pub(super) shader_decode: std::time::Duration,
    settings: Settings,
    shaders: BTreeMap<WorldShaderId, RegisteredShader>,
    materials: MaterialCache,
    meshes: BTreeMap<u64, Stored>,
    generated_ids: meshes::GeneratedIds,
    /// The box of each uploaded mesh's vertices.
    bounds: BTreeMap<u64, Bounds>,
    /// The index count of each sub-mesh of each uploaded mesh, by range number.
    sub_meshes: BTreeMap<u64, Vec<u32>>,
    textures: BTreeMap<u64, Stored>,
    /// The stored textures that could not be uploaded, by why.
    refused: BTreeMap<u64, StandInReason>,
    /// The default textures that were registered.
    defaults: BTreeSet<DefaultTexture>,
    /// The default textures to register: all of them, unless a test holds some back.
    wanted_defaults: BTreeSet<DefaultTexture>,
    blit_mesh: bool,
    /// Whether a block-compressed texture goes up as its blocks when the device samples them.
    block_sources: bool,
    /// Whether the changed test renders have been made once; they cost storage, so they are made
    /// for the first probed work only.
    variants_made: bool,
    /// Counts the snapshots adapted, so a stored mesh or texture knows how long ago it was named.
    epoch: u64,
    collections: u64,
    /// The epoch of the last snapshot or frame that named each render texture the state may hold.
    targets: BTreeMap<TextureId, u64>,
    frame_storage: FrameStorage,
}

struct RegisteredShader {
    source: WorldShader,
    info: ShaderInfo,
    revision: u64,
}

/// A stored mesh or texture the adapter has read: the generation, the generation of the sampler
/// it was uploaded with (0 for a mesh), and whether it can be drawn.
#[derive(Clone, Copy)]
struct Stored {
    generation: u64,
    sampler_generation: u64,
    usable: bool,
    /// Whether it was read and has nothing to draw, which is not a failure (a mesh only).
    empty: bool,
    /// The epoch of the last snapshot that named it.
    last_named: u64,
}

impl OffscreenAdapter {
    /// An adapter that loads shaders from the player's `data_directory`.
    #[must_use]
    pub fn new(data_directory: impl Into<PathBuf>, settings: Settings) -> Self {
        Self::with_supply(ShaderLoader::new(data_directory), settings)
    }

    /// An adapter that gets its shaders from `supply`.
    #[must_use]
    pub fn with_supply(supply: impl ShaderSupply + 'static, settings: Settings) -> Self {
        Self {
            supply: Box::new(supply),
            shader_decode: std::time::Duration::ZERO,
            settings,
            shaders: BTreeMap::new(),
            materials: MaterialCache::default(),
            meshes: BTreeMap::new(),
            generated_ids: meshes::GeneratedIds::default(),
            bounds: BTreeMap::new(),
            sub_meshes: BTreeMap::new(),
            textures: BTreeMap::new(),
            refused: BTreeMap::new(),
            defaults: BTreeSet::new(),
            wanted_defaults: DefaultTexture::ALL.into_iter().collect(),
            blit_mesh: false,
            block_sources: true,
            variants_made: false,
            epoch: 0,
            collections: 0,
            targets: BTreeMap::new(),
            frame_storage: FrameStorage::with_counts(
                std::env::var_os("DISUNITY_OFFSCREEN_ADAPTER_COUNTS")
                    .is_some_and(|value| value == "1"),
            ),
        }
    }

    /// Chooses whether block-compressed textures go up as blocks (the default, on a device that
    /// samples them) or decoded to RGBA8.
    #[must_use]
    pub fn with_block_sources(mut self, blocks: bool) -> Self {
        self.block_sources = blocks;
        self
    }

    /// Registers only `defaults` of the default textures, to test a host that has not got the
    /// others.
    #[cfg(test)]
    pub(super) fn with_default_textures(mut self, defaults: &[DefaultTexture]) -> Self {
        self.wanted_defaults = defaults.iter().copied().collect();
        self
    }

    /// Sets the size of the screen a `CameraTarget` with no camera texture draws into, or takes
    /// the screen away with `None`. The next snapshot makes its textures at the new size.
    pub fn set_screen(&mut self, size: Option<[u32; 2]>) {
        self.settings.screen = size;
    }

    /// The screen's texture when there is a screen.
    fn screen_targets(&self) -> Vec<TextureId> {
        self.settings
            .screen
            .map_or_else(Vec::new, |_| vec![ids::screen_color()])
    }

    #[cfg(test)]
    pub(super) fn mesh_metadata_counts(&self) -> (usize, usize, usize) {
        (self.meshes.len(), self.bounds.len(), self.sub_meshes.len())
    }

    #[cfg(test)]
    pub(super) fn adapt(
        &mut self,
        snapshot: &GraphicsSnapshot,
        assets: &dyn Assets,
        gpu: &mut Gpu<'_>,
        probe: bool,
        buffers: &BTreeMap<ComputeBufferId, BufferHandle>,
        settling: Settling,
    ) -> Adapted {
        self.adapt_frame(
            snapshot.into(),
            assets,
            gpu,
            AdaptInputs {
                probe,
                buffers,
                settling,
                producer: None,
            },
        )
    }

    /// Registers what the snapshot needs with `state`, then maps it. What cannot be loaded or
    /// uploaded is counted in the report's failures and left out of the frame.
    ///
    /// With `probe`, the camera renders into the render textures a dispatch binds are examined.
    /// `buffers` are the compute buffers the host uploaded for the materials that bind them,
    /// which the frame's materials name by handle. `settling` is the way the uploads that need
    /// room get the GPU to finish with the storage they give back.
    pub(super) fn adapt_frame(
        &mut self,
        work: FrameWork<'_>,
        assets: &dyn Assets,
        gpu: &mut Gpu<'_>,
        inputs: AdaptInputs<'_>,
    ) -> Adapted {
        let _phase = crate::update_timing::Profile::span("adapter_mapping");
        let _span = worldrunner_scene_viewer::cpu_profile::CpuProfile::span("adapt");
        let snapshot = work.snapshot;
        self.epoch += 1;
        let mut notes = Report::default();
        let mut available = Available::default();
        let prior_textures = self.retain_targets(&work, gpu);
        self.register_shaders(snapshot, gpu.state, &mut available, &mut notes);
        let mut meshes = self.named_meshes(snapshot, &mut available, &mut notes);
        meshes
            .ids
            .extend(work.ui.into_iter().flat_map(UiFrame::meshes));
        let mut wanted = stored_textures(&work);
        wanted.extend(
            prior_textures
                .into_iter()
                .filter_map(ids::stored_texture_of),
        );
        // What the snapshot names is stamped before anything is uploaded, so that making room for
        // one upload never gives back another the snapshot is about to use.
        self.stamp(&meshes.ids, &wanted);
        self.register_meshes(meshes, assets, gpu, &mut notes, inputs.settling);
        self.generated_ids.retain_uploaded(&self.meshes);
        self.register_defaults(gpu.state, gpu.runtime, &mut notes);
        self.register_textures(&wanted, assets, gpu, &mut notes, inputs.settling);
        self.available_assets(&mut available, &wanted);
        available.default_textures = self.defaults.clone();
        available.test_variants = inputs.probe && !self.variants_made;
        available.buffers.clone_from(inputs.buffers);
        available.float32_filterable = gpu
            .runtime
            .device()
            .features()
            .contains(wgpu::Features::FLOAT32_FILTERABLE);
        if !self.blit_mesh {
            let blit = gpu.state.set_mesh(gpu.runtime, BLIT_MESH, &blit_mesh());
            self.blit_mesh = blit.is_ok();
        }
        let mut adapted = adapt_retained(
            work,
            &available,
            &self.settings,
            (inputs.probe, inputs.producer),
            &mut self.frame_storage,
            Some(&mut self.materials),
        );
        self.variants_made |= !adapted.frame.probe.variants.is_empty();
        crate::update_timing::Profile::detail("mapper_counters", || {
            format!(
                concat!(
                    "globals_records={} globals_clones={} view_layers_built={} ",
                    "renderer_list_ns={} renderer_list_calls={} mesh_list_ns={} mesh_list_calls={}"
                ),
                adapted.report.globals_records,
                adapted.report.globals_clones,
                adapted.report.view_layers_built,
                adapted.report.renderer_list_ns,
                adapted.report.renderer_list_calls,
                adapted.report.mesh_list_ns,
                adapted.report.mesh_list_calls,
            )
        });
        for spec in &adapted.frame.render_textures {
            self.targets.insert(spec.id, self.epoch);
        }
        adapted.report.absorb_failures(notes);
        adapted
    }

    pub(super) fn recycle_frame(&mut self, adapted: Adapted) -> Report {
        self.frame_storage
            .recycle(adapted.frame, adapted.placements);
        adapted.report
    }

    fn retain_targets(&mut self, work: &FrameWork<'_>, gpu: &mut Gpu<'_>) -> BTreeSet<TextureId> {
        let snapshot = work.snapshot;
        // A render texture the script destroyed has nothing left to draw; its storage goes back
        // to the budget before this snapshot's textures are made.
        let mut live_targets: BTreeSet<_> = work
            .render_textures()
            .ids()
            .map(ids::render_texture)
            .collect();
        let temporaries = temporary_ids(&snapshot.work);
        live_targets.extend(temporaries.iter().copied());
        let prior_textures: BTreeSet<_> = work
            .batch
            .progress()
            .into_iter()
            .flat_map(super::UiProgress::textures)
            .collect();
        let frozen: Vec<_> = prior_textures
            .iter()
            .copied()
            .filter(|id| ids::is_ui_snapshot(*id))
            .collect();
        live_targets.extend(frozen.iter().copied());
        // The screen holds its contents between snapshots, so every snapshot names it and it is
        // never given back to make room.
        let screen = self.screen_targets();
        live_targets.extend(screen.iter().copied());
        gpu.state.retain_render_textures(gpu.runtime, &live_targets);
        self.stamp_targets(
            reclaim::named_targets(work)
                .into_iter()
                .chain(temporaries)
                .chain(screen)
                .chain(frozen)
                .chain(work.ui.map(|_| ids::render_texture(super::atlas_id()))),
            &live_targets,
        );
        prior_textures
    }

    fn available_assets(&self, available: &mut Available, wanted: &BTreeSet<u64>) {
        available.meshes = usable(&self.meshes);
        available.bounds = self
            .bounds
            .iter()
            .filter(|(identity, _)| available.meshes.contains(identity))
            .map(|(identity, bounds)| (*identity, *bounds))
            .collect();
        available.sub_meshes = self
            .sub_meshes
            .iter()
            .filter(|(identity, _)| available.meshes.contains(identity))
            .map(|(identity, counts)| (*identity, counts.clone()))
            .collect();
        available.empty_meshes = self
            .meshes
            .iter()
            .filter(|(_, held)| held.empty)
            .map(|(identity, _)| *identity)
            .collect();
        available.textures = usable(&self.textures);
        available
            .texture_revisions
            .extend(wanted.iter().filter_map(|id| {
                let texture = self.textures.get(id)?;
                Some((*id, (texture.generation, texture.sampler_generation)))
            }));
        available.refused_textures = self
            .refused
            .iter()
            .filter(|(identity, _)| wanted.contains(identity))
            .map(|(identity, reason)| (*identity, *reason))
            .collect();
    }

    fn register_shaders(
        &mut self,
        snapshot: &GraphicsSnapshot,
        state: &mut OffscreenState,
        available: &mut Available,
        notes: &mut Report,
    ) {
        for (id, shader) in &snapshot.shaders {
            if let Some(held) = self.shaders.get(id)
                && held.source == *shader
            {
                available.shaders.insert(*id, held.info.clone());
                available.shader_revisions.insert(*id, held.revision);
                continue;
            }
            let start = Instant::now();
            let loaded = load_world_shader(&mut *self.supply, shader);
            self.shader_decode += start.elapsed();
            let Some(loaded) = loaded else {
                notes.count("shader:NoSource");
                continue;
            };
            match loaded {
                Ok(loaded) => {
                    let (passes, light_modes) = loaded.program.pass_tags(PASS_TAG);
                    for mode in &light_modes {
                        *notes
                            .census
                            .entry(format!("shader pass tag {PASS_TAG}={mode}"))
                            .or_default() += 1;
                    }
                    let info = ShaderInfo {
                        passes: loaded.passes,
                        has_untagged: light_modes.len() < passes,
                        light_modes,
                        queue: loaded.queue,
                        texture_defaults: loaded.texture_defaults,
                        fill: loaded
                            .fill
                            .in_colour_space(self.settings.linear_colour_space),
                    };
                    state.add_shader(ids::shader(*id), loaded.program);
                    self.shaders.insert(
                        *id,
                        RegisteredShader {
                            source: shader.clone(),
                            info: info.clone(),
                            revision: self.epoch,
                        },
                    );
                    available.shader_revisions.insert(*id, self.epoch);
                    available.shaders.insert(*id, info);
                }
                Err(error) => notes.fail("shader", None, &error),
            }
        }
    }

    /// Registers each default texture once.
    fn register_defaults(
        &mut self,
        state: &mut OffscreenState,
        runtime: &mut ProgramRuntime,
        notes: &mut Report,
    ) {
        for texture in self.wanted_defaults.clone() {
            if self.defaults.contains(&texture) {
                continue;
            }
            let look = self.settings.stand_in_look;
            match state.set_texture(runtime, &texture.texture(look)) {
                Ok(()) => {
                    self.defaults.insert(texture);
                }
                Err(error) => notes.fail("defaulttexture", None, &error),
            }
        }
    }
}

fn usable(stored: &BTreeMap<u64, Stored>) -> BTreeSet<u64> {
    stored
        .iter()
        .filter(|(_, held)| held.usable)
        .map(|(identity, _)| *identity)
        .collect()
}

/// The identities of the stored textures the snapshot's properties and records name.
fn stored_textures(FrameWork { snapshot, ui, .. }: &FrameWork<'_>) -> BTreeSet<u64> {
    let mut found = BTreeSet::new();
    let mut note = |texture: &TextureRef| {
        if let TextureRef::Asset(identity) = texture {
            found.insert(*identity);
        }
    };
    let properties = snapshot
        .materials
        .values()
        .map(|material| &material.properties)
        .chain(snapshot.renderers.iter().flat_map(RendererView::blocks))
        .chain(snapshot.global.iter().map(|global| &global.properties));
    for properties in properties {
        for (_, slot) in &properties.textures {
            note(&slot.texture);
        }
    }
    // The cube the scene's reflection reads, which a draw binds as `unity_SpecCube0`.
    if let Some(reflection) = &snapshot.environment.reflection {
        note(reflection.source());
    }
    for work in snapshot
        .work
        .iter()
        .chain(ui.iter().flat_map(|frame| frame.work()))
    {
        match work {
            OffscreenWork::Blit { source, .. }
            | OffscreenWork::CopyTexture { source, .. }
            | OffscreenWork::CopyTextureRegion { source, .. } => {
                note(source);
            }
            OffscreenWork::Dispatch { bindings, .. } => {
                for (_, slot) in &bindings.properties.textures {
                    note(&slot.texture);
                }
            }
            OffscreenWork::DrawMesh {
                block: Some(block), ..
            } => {
                for (_, slot) in &block.textures {
                    note(&slot.texture);
                }
            }
            OffscreenWork::SetGlobal(PropertyValue::Texture(_, slot)) => note(&slot.texture),
            _ => {}
        }
    }
    found
}

/// The mesh a blit draws: a quad over clip space as two triangles with no indices. Its texture
/// coordinates are the image's own (row 0 at v 0), and its positions have Y negated: every compiled
/// player stage negates its clip Y again, whether it places the quad by the identity matrices of
/// `blit_layer` or takes the position as its clip position, so the source's first row lands in the
/// target's first row and a blit keeps its picture the right way up. A blit that turned it over
/// made a chain of blits alternate orientation. Each triangle is listed in the reverse order of the
/// unnegated quad, which keeps the face a pass that culls back faces draws.
pub(super) fn blit_mesh() -> Mesh {
    let corners: [(f32, f32); 6] = [
        (-1.0, -1.0),
        (-1.0, 1.0),
        (1.0, -1.0),
        (-1.0, 1.0),
        (1.0, 1.0),
        (1.0, -1.0),
    ];
    let bytes =
        |values: Vec<f32>| -> Vec<u8> { values.into_iter().flat_map(f32::to_le_bytes).collect() };
    let positions = bytes(corners.iter().flat_map(|&(x, y)| [x, -y, 0.0]).collect());
    let coordinates = bytes(
        corners
            .iter()
            .flat_map(|&(x, y)| [f32::midpoint(x, 1.0), f32::midpoint(y, 1.0)])
            .collect(),
    );
    Mesh {
        vertex_count: 6,
        channels: vec![
            MeshChannel {
                source: super::assets::POSITION,
                format: ChannelFormat::Float32x3,
                bytes: positions,
            },
            MeshChannel {
                source: super::assets::TEXTURE_COORDINATES,
                format: ChannelFormat::Float32x2,
                bytes: coordinates,
            },
        ],
        indices: MeshIndices::None,
        sub_meshes: vec![SubMesh {
            first: 0,
            count: 6,
            base_vertex: 0,
        }],
    }
}

/// Builds the frame's operations. When the frame as a whole is refused, the parts the state
/// refuses are left out and counted in the report by the name of their error (a record also by its
/// kind, and by the shader and pass it draws with when it has a material). A refusal that names a
/// record is settled by building that record alone. A refusal that names none builds first each
/// render texture (with the records that name it), then each record on its own. What is left is
/// built together.
///
/// # Errors
/// Fails with the error of the frame that is left, which holds only parts that build alone, when
/// they still do not build together.
pub fn build(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
) -> Result<OffscreenOperations, OffscreenError> {
    build_for(state, runtime, arena, adapted, BuildKind::Ordinary)
}

pub(super) fn build_for(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
    kind: BuildKind,
) -> Result<OffscreenOperations, OffscreenError> {
    let _span = crate::update_timing::Profile::span("build");
    let started = Instant::now();
    let mut metrics = crate::update_timing::Profile::enabled().then(BuildMetrics::default);
    if let Some(metrics) = &mut metrics {
        metrics.list_plan_classifier = Some(classify_play_draw_list);
    }
    let before = metrics.as_ref().map(|_| runtime.stats());
    let offer = BuildOffer {
        kind,
        replay: metrics.as_ref().map(|metrics| &metrics.replay),
    };
    let operations =
        match state.build_offer(runtime, arena, &adapted.frame, offer, metrics.as_ref()) {
            Ok(operations) => operations,
            Err(first) => {
                let copies = snapshot_copy_count(&adapted.frame);
                let rebuilt = isolation::rebuild_without_unusable_parts(
                    state,
                    runtime,
                    arena,
                    adapted,
                    first,
                    offer,
                    metrics.as_ref(),
                );
                adapted.report.phases.build += started.elapsed();
                let operations = rebuilt?;
                if snapshot_copy_count(&adapted.frame) != copies {
                    return Err(OffscreenError::Refused(
                        "a drained camera list's texture snapshot could not be recorded".into(),
                    ));
                }
                operations
            }
        };
    let phases = &mut adapted.report.phases;
    if phases.refusals == 0 {
        phases.build += started.elapsed();
    }
    note_build(&mut adapted.report, &operations);
    if let (Some(metrics), Some(before)) = (metrics, before) {
        let after = runtime.stats();
        crate::update_timing::Profile::detail("offscreen_build_metrics", || {
            let mut row = offer_detail::offer_detail(&metrics, before, after, kind);
            offer_detail::append_list_runs(&mut row, &adapted.frame.records);
            row
        });
    }
    Ok(operations)
}

fn snapshot_copy_count(frame: &OffscreenFrame) -> usize {
    frame
        .records
        .iter()
        .filter(|record| is_snapshot_copy(record))
        .count()
}

fn note_build(report: &mut Report, operations: &OffscreenOperations) {
    let phases = &mut report.phases;
    phases.programs += operations.program_time();
    phases.programs_built += operations.programs_built();
    phases.note_build(operations.planned_draws(), operations.view_counts());
    let used = operations.constants_use();
    phases.constants_bytes += used.bytes;
    phases.constants_buffers += used.buffers;
    phases.constants_largest = phases.constants_largest.max(used.largest);
    phases.constants_blocks += used.blocks;
    phases.constants_shared += used.shared;
    report.count_many("draw:NoPassForCamera", operations.unmatched_draws());
    report.note_many(
        "draw:SampledWrittenLevelsOnly",
        operations.partial_mip_reads(),
    );
    report.count_many(
        "draw:MissingTexture",
        operations
            .missing_texture_draws()
            .iter()
            .map(|entry| entry.draws)
            .sum(),
    );
    report.count_many(
        "draw:MissingChannel",
        operations
            .missing_channel_draws()
            .iter()
            .map(|entry| entry.draws)
            .sum(),
    );
    report.count_many(
        "draw:FeedbackLoop",
        operations
            .feedback_loop_draws()
            .iter()
            .map(|entry| entry.draws)
            .sum(),
    );
    report.absorb_draws(operations);
}
