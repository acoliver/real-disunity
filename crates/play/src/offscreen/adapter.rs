//! The adapter a host calls each frame: it loads and uploads what a snapshot needs, maps the
//! snapshot onto an [`OffscreenFrame`](worldrunner_render_program::unity::offscreen::frame::OffscreenFrame) and builds the frame's operations.
//!
//! Shaders, meshes and stored textures are registered with the [`OffscreenState`] once and again
//! when they change. A shader is registered again when its world shader changes, and a
//! mesh or texture when the managed engine's generation of it rises.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::runtime::{BufferHandle, ProgramArena, ProgramRuntime};
use worldrunner_render_program::unity::offscreen::frame::{
    ChannelFormat, Mesh, MeshChannel, MeshIndices, OffscreenFrame, SubMesh,
};
use worldrunner_render_program::unity::offscreen::{
    BuildMetrics, BuildOffer, OffscreenError, OffscreenOperations, OffscreenState,
};
use worldrunner_world_simulation::graphics::{
    ComputeBufferId, ShaderId as WorldShaderId, WorldShader,
};

use self::list_plan::classify_play_draw_list;
use super::assets::Assets;
use super::defaults::DefaultTexture;
use super::frame::FrameStorage;
use super::frame::{
    Adapted, Available, BLIT_MESH, MaterialCache, PASS_TAG, ProducerSelection, Report, Settings,
    ShaderInfo, adapt_retained,
};
use super::ids;
use super::residency::{FrameAssets, Residency, Stored};
use super::shaders::{ShaderLoader, ShaderSupply, load_world_shader};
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
#[cfg(test)]
mod residency_tests;
#[cfg(test)]
mod shader_sharing_tests;
mod terminal;
mod texture_refs;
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
    residency: Residency,
    generated_ids: meshes::GeneratedIds,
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
    /// What the shared sections of the last snapshot named, while the sections stay the same.
    texture_sections: texture_refs::SectionReferences,
}

struct RegisteredShader {
    source: WorldShader,
    info: Arc<ShaderInfo>,
    revision: u64,
}

fn mapper_counters(report: &Report) -> String {
    format!(
        concat!(
            "globals_records={} globals_clones={} view_layers_built={} ",
            "renderer_list_ns={} renderer_list_calls={} mesh_list_ns={} mesh_list_calls={} ",
            "renderers_reused={} renderers_remapped={} remap_view={} remap_mesh={} ",
            "remap_slots={} remap_readings={} remap_new={} renderer_cache_dropped={} ",
            "renderer_cache_prev={} renderer_cache_now={} per_draw_builds={} ",
            "main_light_picks={} renderer_mappings={} light_agreements={} ",
            "retained_lists={} retained_candidates={} retained_culls={} retained_drop_ns={} ",
            "adapt_register_ns={} adapt_setup_ns={} adapt_records_ns={} adapt_cull_ns={} ",
            "adapt_cull_calls={} adapt_renderers_ns={} adapt_finish_ns={} {}"
        ),
        report.globals_records,
        report.globals_clones,
        report.view_layers_built,
        report.renderer_list_ns,
        report.renderer_list_calls,
        report.mesh_list_ns,
        report.mesh_list_calls,
        report.renderers_reused,
        report.renderer_remaps,
        report.remap_view,
        report.remap_mesh,
        report.remap_slots,
        report.remap_readings,
        report.remap_new,
        report.renderer_cache_dropped,
        report.renderer_cache_prev,
        report.renderer_cache_now,
        report.per_draw_builds,
        report.main_light_picks,
        report.renderer_mappings,
        report.agreements,
        report.retained_lists,
        report.retained_candidates,
        report.retained_culls,
        report.retained_drop_ns,
        report.adapt_register_ns,
        report.adapt_setup_ns,
        report.adapt_records_ns,
        report.adapt_cull_ns,
        report.adapt_cull_calls,
        report.adapt_renderers_ns,
        report.adapt_finish_ns,
        report
            .lists
            .retained_misses
            .counters(report.lists.retained_hits),
    )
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
            residency: Residency::default(),
            generated_ids: meshes::GeneratedIds::default(),
            defaults: BTreeSet::new(),
            wanted_defaults: DefaultTexture::ALL.into_iter().collect(),
            blit_mesh: false,
            block_sources: true,
            variants_made: false,
            epoch: 0,
            collections: 0,
            targets: BTreeMap::new(),
            texture_sections: texture_refs::SectionReferences::default(),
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
        let meshes = self.residency.meshes.values();
        (
            meshes.clone().count(),
            meshes.clone().filter(|held| held.bounds.is_some()).count(),
            meshes.filter(|held| !held.sub_meshes.is_empty()).count(),
        )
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
        self.epoch += 1;
        let mut notes = Report::default();
        let register_started = crate::update_timing::Profile::enabled().then(Instant::now);
        let (mut available, wanted) =
            self.register_frame_assets(&work, assets, gpu, &mut notes, inputs.settling);
        self.configure_available(&mut available, gpu, inputs);
        notes.adapt_register_ns = crate::update_timing::elapsed_ns(register_started);
        let mut adapted = adapt_retained(
            work,
            FrameAssets::resident(&available, &self.residency, &wanted),
            &self.settings,
            (inputs.probe, inputs.producer),
            &mut self.frame_storage,
            Some(&mut self.materials),
        );
        adapted.report.adapt_register_ns = notes.adapt_register_ns;
        self.variants_made |= !adapted.frame.probe.variants.is_empty();
        crate::update_timing::Profile::detail("mapper_counters", || {
            mapper_counters(&adapted.report)
        });
        self.finish_frame(adapted, notes)
    }

    fn finish_frame(&mut self, mut adapted: Adapted, notes: Report) -> Adapted {
        for spec in &adapted.frame.render_textures {
            self.targets.insert(spec.id, self.epoch);
        }
        adapted.report.absorb_failures(notes);
        adapted
    }

    fn configure_available(
        &mut self,
        available: &mut Available,
        gpu: &mut Gpu<'_>,
        inputs: AdaptInputs<'_>,
    ) {
        available.default_textures.clone_from(&self.defaults);
        available.test_variants = inputs.probe && !self.variants_made;
        available.buffers.clone_from(inputs.buffers);
        available.float32_filterable = gpu
            .runtime
            .device()
            .features()
            .contains(wgpu::Features::FLOAT32_FILTERABLE);
        available.indirect_draws = gpu.runtime.supports_indirect_draws();
        if !self.blit_mesh {
            let blit = gpu.state.set_mesh(gpu.runtime, BLIT_MESH, &blit_mesh());
            self.blit_mesh = blit.is_ok();
        }
    }

    fn register_frame_assets(
        &mut self,
        work: &FrameWork<'_>,
        assets: &dyn Assets,
        gpu: &mut Gpu<'_>,
        notes: &mut Report,
        settling: Settling,
    ) -> (Available, Arc<BTreeSet<u64>>) {
        let snapshot = work.snapshot;
        let mut available = Available::default();
        let texture_references = reclaim::texture_references(&mut self.texture_sections, work);
        let prior_textures = self.retain_targets(
            work,
            gpu,
            texture_references.targets,
            &texture_references.temporaries,
        );
        self.register_shaders(snapshot, gpu.state, &mut available, notes);
        let mut meshes = self.named_meshes(
            snapshot,
            &texture_references.draw_meshes,
            &mut available,
            notes,
        );
        meshes
            .ids
            .extend(work.ui.into_iter().flat_map(UiFrame::meshes));
        let mut wanted = texture_references.stored;
        for identity in prior_textures
            .into_iter()
            .filter_map(ids::stored_texture_of)
        {
            texture_refs::add_name(&mut wanted, identity);
        }
        // What the snapshot names is stamped before anything is uploaded, so that making room for
        // one upload never gives back another the snapshot is about to use.
        self.stamp(&meshes.ids, &wanted);
        self.release_unnamed_mesh_versions(gpu);
        self.register_meshes(meshes, assets, gpu, notes, settling);
        self.register_defaults(gpu.state, gpu.runtime, notes);
        self.register_textures(&wanted, assets, gpu, notes, settling);
        (available, wanted)
    }

    pub(super) fn recycle_frame(&mut self, adapted: Adapted) -> Report {
        self.frame_storage
            .recycle(adapted.frame, adapted.placements);
        adapted.report
    }

    fn retain_targets(
        &mut self,
        work: &FrameWork<'_>,
        gpu: &mut Gpu<'_>,
        named_targets: BTreeSet<TextureId>,
        temporaries: &BTreeSet<TextureId>,
    ) -> BTreeSet<TextureId> {
        // A render texture the script destroyed has nothing left to draw; its storage goes back
        // to the budget before this snapshot's textures are made.
        let mut live_targets: BTreeSet<_> = work
            .render_textures()
            .ids()
            .map(ids::render_texture)
            .collect();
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
            named_targets
                .into_iter()
                .chain(temporaries.iter().copied())
                .chain(screen)
                .chain(frozen)
                .chain(work.ui.map(|_| ids::render_texture(super::atlas_id()))),
            &live_targets,
        );
        prior_textures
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
                available.shaders.insert(*id, Arc::clone(&held.info));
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
                    let info = Arc::new(ShaderInfo {
                        passes: loaded.passes,
                        has_untagged: light_modes.len() < passes,
                        light_modes,
                        queue: loaded.queue,
                        texture_defaults: loaded.texture_defaults,
                        fill: loaded
                            .fill
                            .in_colour_space(self.settings.linear_colour_space),
                    });
                    state.add_shader(ids::shader(*id), loaded.program);
                    self.shaders.insert(
                        *id,
                        RegisteredShader {
                            source: shader.clone(),
                            info: Arc::clone(&info),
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
        let wanted_defaults = &self.wanted_defaults;
        let defaults = &mut self.defaults;
        let look = self.settings.stand_in_look;
        for texture in wanted_defaults {
            if defaults.contains(texture) {
                continue;
            }
            match state.set_texture(runtime, &texture.texture(look)) {
                Ok(()) => {
                    defaults.insert(*texture);
                }
                Err(error) => notes.fail("defaulttexture", None, &error),
            }
        }
    }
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
    build_for(state, runtime, arena, adapted, BuildOffer::default(), None)
}

/// What a build may use to give storage back when the budget refuses the frame: the adapter that
/// mapped the frame, which knows what its snapshot names, and how the GPU is got to finish with
/// what is given back.
pub(crate) struct Reclaiming<'a> {
    pub(crate) adapter: &'a mut OffscreenAdapter,
    pub(crate) settling: Settling,
}

pub(super) fn build_for(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
    offer: BuildOffer<'_>,
    reclaiming: Option<Reclaiming<'_>>,
) -> Result<OffscreenOperations, OffscreenError> {
    let _span = crate::update_timing::Profile::span("build");
    let started = Instant::now();
    let metrics = crate::update_timing::Profile::enabled().then(|| BuildMetrics {
        list_plan_classifier: Some(classify_play_draw_list),
        ..Default::default()
    });
    let before = metrics.as_ref().map(|_| runtime.stats());
    let offer = BuildOffer {
        replay: metrics.as_ref().map(|metrics| &metrics.replay),
        ..offer
    };
    let kind = offer.kind;
    let mut built = state.build_offer(runtime, arena, &adapted.frame, offer, metrics.as_ref());
    let mut cause = None;
    if let (Err(first), Some(room)) = (&built, reclaiming)
        && room.adapter.make_room_after(
            state,
            runtime,
            &first.error,
            room.settling,
            &mut adapted.report.reclaimed,
        )
    {
        cause = Some(first.error.to_string());
        built = isolation::retry_build(state, runtime, arena, adapted, offer, metrics.as_ref());
    }
    let operations = match built {
        Ok(operations) => operations,
        Err(first) => {
            let refused = Refused {
                cause: cause.unwrap_or_else(|| first.error.to_string()),
                build: isolation::RefusedBuild {
                    first,
                    offer,
                    metrics: metrics.as_ref(),
                },
            };
            let rebuilt = rebuild_keeping_snapshot_copies(state, runtime, arena, adapted, refused);
            adapted.report.phases.build += started.elapsed();
            rebuilt?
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

/// A build of the whole frame that the state refused, with what builds the frame again.
struct Refused<'a> {
    build: isolation::RefusedBuild<'a>,
    /// The error that refused the frame first, which `build.first` is when the frame was built
    /// once.
    cause: String,
}

/// Builds the frame again without the parts the state refuses. A frame that loses a texture
/// snapshot copy is refused whole, since the camera list drained after it would draw a stale
/// snapshot, and the refusal names the error that refused the frame at first.
fn rebuild_keeping_snapshot_copies(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
    refused: Refused<'_>,
) -> Result<OffscreenOperations, OffscreenError> {
    let copies = snapshot_copy_count(&adapted.frame);
    let operations =
        isolation::rebuild_without_unusable_parts(state, runtime, arena, adapted, refused.build)?;
    if snapshot_copy_count(&adapted.frame) != copies {
        return Err(OffscreenError::Refused(format!(
            "a drained camera list's texture snapshot could not be recorded after {}",
            refused.cause
        )));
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
