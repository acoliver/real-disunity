//! Streamed chunk draws keep geometry and external groups on independent cache keys.
use super::fixture::{Rig, SIZE, streamed_terrain_scene};
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};
use worldrunner_render_post::{FrameConfig, FrameError, FrameFeature, GamePlace, PrepareContext};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{ExternalSet, GraphicsProgram};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::compositor::{
    ColorOutput, FrameTerrainHandle, GameBuffer, GameBuild, GameChunkDraws, GameFeatureFactory,
    GameFramePlan, GamePassSource, GamePassSpec, GamePasses, GamePlanView, GamePlannedPass,
    GameResources, ReadyDraw, RecordedPass, StockReplacement, TargetDeclaration,
};
use worldrunner_render_scene::wgpu;

pub(super) const NAME: &str = "source.chunk-draws";
pub(super) const SEMANTIC: &str = "chunk colour";
pub(super) const ENTRY: worldrunner_render_post::PassEntry =
    worldrunner_render_post::PassEntry::nth(
        worldrunner_render_post::PassSlot::Game(GamePlace::BeforeOpaque),
        0,
    );
const WGSL: &str = "\n@group(0) @binding(0) var<uniform> colour: vec4<f32>;\nstruct In { @location(0) position: vec2<f32> };\n@vertex fn vs(v: In) -> @builtin(position) vec4<f32> { return vec4<f32>(v.position, 0.0, 1.0); }\n@fragment fn fs() -> @location(0) vec4<f32> { return colour; }";

#[derive(Default)]
pub(super) struct Calls {
    pub(super) counts: Vec<(u64, u64)>,
    pub(super) lent: Vec<usize>,
    pub(super) recorded: Vec<Vec<RecordedPass>>,
    pub(super) transactions: Vec<Publications>,
}
pub(super) type Shared = Arc<Mutex<Calls>>;

#[derive(Clone, Copy)]
pub(super) enum ChunkSelection {
    Full,
    One,
    Empty,
}

#[derive(Clone, Copy)]
pub(super) struct Step {
    pub(super) blue: bool,
    pub(super) chunks: ChunkSelection,
    pub(super) wrong_import: bool,
    pub(super) front_face: wgpu::FrontFace,
}

pub(super) const CCW: wgpu::FrontFace = wgpu::FrontFace::Ccw;

struct Factory {
    calls: Shared,
    steps: Vec<Step>,
}

impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        NAME
    }
    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        Vec::new()
    }
    fn replaces_stock(&self) -> StockReplacement {
        StockReplacement::TERRAIN_SURFACE
    }
    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let (program, layout) = test_program_and_layout(&build.resources);
        let green = uniform(&build.resources, [0.0, 1.0, 0.0, 1.0])?;
        let blue = uniform(&build.resources, [0.0, 0.0, 1.0, 1.0])?;
        let source = ChunkSource {
            terrain: build.terrain.clone(),
            resources: build.resources.clone(),
            calls: self.calls.clone(),
            steps: self.steps.clone(),
            step_index: 0,
            buffers: [green, blue],
            draw: GameChunkDraws::new(
                NAME,
                build.resources.clone(),
                program,
                vec![position_attribute()],
                layout,
                Vec::new(),
            )?,
        };
        Ok(build.game_pass_source(source))
    }
}

pub(super) fn position_attribute() -> wgpu::VertexAttribute {
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 0,
        shader_location: 0,
    }
}

fn program_and_layout(
    runtime: &worldrunner_render_program::runtime::ProgramRuntime,
) -> (GraphicsProgram, ExternalSet) {
    let binding = ResourceBinding {
        at: BindingAddress { set: 0, binding: 0 },
        source: BindingSource::Engine(EngineSemantic::named(SEMANTIC)),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Uniform { min_size: 16 },
    };
    let layout = runtime
        .external_set(ResourceLayout::new(vec![binding]))
        .unwrap();
    let stage = |entry: &str, kind| {
        StageProgram::new(
            StageModule {
                source: StageSource::Wgsl(Arc::from(WGSL)),
                entry_point: entry.to_owned(),
                kind,
            },
            StageDeclarations::default(),
        )
        .unwrap()
    };
    let program = runtime
        .graphics_program_in(
            &stage("vs", StageKind::Vertex),
            &stage("fs", StageKind::Fragment),
            std::slice::from_ref(&layout),
        )
        .unwrap();
    (program, layout)
}

fn uniform(resources: &GameResources, colour: [f32; 4]) -> Result<GameBuffer, FrameError> {
    let bytes = colour
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    Ok(resources.declare_uniforms("chunk test colour", &[16], Some(&[&bytes]))?[0])
}

struct ChunkSource {
    terrain: FrameTerrainHandle,
    resources: GameResources,
    calls: Shared,
    steps: Vec<Step>,
    step_index: usize,
    buffers: [GameBuffer; 2],
    draw: GameChunkDraws,
}

impl GamePassSource for ChunkSource {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        Ok(GameFramePlan {
            passes: vec![GamePlannedPass::Draw {
                spec: GamePassSpec::new(GamePlace::BeforeOpaque, 0).writing([ColorOutput::Frame]),
                allow_empty: true,
            }],
            ..GameFramePlan::default()
        })
    }
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        let step =
            *self
                .steps
                .get(self.step_index)
                .ok_or_else(|| FrameError::FeaturePreparation {
                    feature: NAME,
                    reason: "test supplied fewer steps than rendered frames".into(),
                })?;
        self.step_index += 1;
        let lent = self.terrain.current()?.map_or(0, |chunks| chunks.len());
        let chunks = self
            .terrain
            .current()?
            .map_or_else(Vec::new, |chunks| chunks.to_vec());
        let keep = match step.chunks {
            ChunkSelection::Full => chunks.len(),
            ChunkSelection::One => 1.min(chunks.len()),
            ChunkSelection::Empty => 0,
        };
        let selected = chunks.into_iter().take(keep).collect::<Vec<_>>();
        let semantic = EngineSemantic::named(if step.wrong_import {
            "wrong import"
        } else {
            SEMANTIC
        });
        let import = self
            .resources
            .import_buffer(semantic, self.buffers[usize::from(step.blue)])?;
        let target = worldrunner_render_scene::compositor::PassTarget::of(context, ENTRY)?;
        let state = target.render_state(RasterState {
            cull: None,
            front_face: step.front_face,
            alpha_to_coverage: false,
        });
        let before = self.resources.runtime().stats();
        let prepared = self
            .draw
            .prepare(context, ENTRY, &state, &[import], &selected)?;
        let after = self.resources.runtime().stats();
        let mut calls = self.calls.lock().unwrap();
        calls.transactions.push(context.publications());
        calls.lent.push(lent);
        calls.counts.push((
            after.draws_prepared - before.draws_prepared,
            after.bind_groups_built - before.bind_groups_built,
        ));
        Ok(prepared)
    }
    fn finish(&mut self, context: &mut PrepareContext<'_>, recorded: &[RecordedPass]) {
        let mut calls = self.calls.lock().unwrap();
        let prepared = calls.transactions.last().expect("finish follows prepare");
        assert!(prepared.same_transaction(&context.publications()));
        assert_eq!(prepared.status(), TransactionStatus::Preparing);
        calls.recorded.push(recorded.to_vec());
    }
}

fn steps() -> Vec<Step> {
    [
        Step {
            blue: false,
            chunks: ChunkSelection::Full,
            wrong_import: false,
            front_face: CCW,
        },
        Step {
            blue: false,
            chunks: ChunkSelection::Full,
            wrong_import: false,
            front_face: CCW,
        },
        Step {
            blue: true,
            chunks: ChunkSelection::Full,
            wrong_import: false,
            front_face: CCW,
        },
        Step {
            blue: false,
            chunks: ChunkSelection::Full,
            wrong_import: false,
            front_face: CCW,
        },
        Step {
            blue: false,
            chunks: ChunkSelection::One,
            wrong_import: false,
            front_face: CCW,
        },
        Step {
            blue: false,
            chunks: ChunkSelection::Full,
            wrong_import: false,
            front_face: CCW,
        },
        Step {
            blue: false,
            chunks: ChunkSelection::Empty,
            wrong_import: true,
            front_face: CCW,
        },
        Step {
            blue: false,
            chunks: ChunkSelection::Full,
            wrong_import: false,
            front_face: CCW,
        },
    ]
    .to_vec()
}

pub(super) fn rig_for_steps(frame_steps: Vec<Step>) -> (Rig, Shared) {
    let calls = Shared::default();
    let rig = Rig::new(&streamed_terrain_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(Factory {
            calls: calls.clone(),
            steps: frame_steps,
        }));
    });
    (rig, calls)
}

fn render_steps(frame_steps: Vec<Step>) -> (Vec<Vec<[u8; 4]>>, Shared) {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let frame_count = frame_steps.len();
    let (mut rig, calls) = rig_for_steps(frame_steps);
    let images = (0..frame_count).map(|_| rig.render().unwrap()).collect();
    (images, calls)
}

#[test]
fn streamed_draws_render_expected_pixels_and_reuse_external_groups() {
    let (images, _) = render_steps(steps());
    let green = Rig::pixel(&images[0], 32, 24);
    assert!(green[1] > 200, "first chunk draw is green: {green:?}");
    assert_eq!(Rig::pixel(&images[1], 32, 24), green);
    let blue = Rig::pixel(&images[2], 32, 24);
    assert!(blue[2] > 200, "switched external group is blue: {blue:?}");
    assert!(
        Rig::pixel(&images[3], 32, 24)[1] > 200,
        "switching back is green"
    );
    assert!(
        Rig::pixel(&images[5], 32, 24)[1] > 200,
        "full chunk list draws"
    );
    assert!(
        Rig::pixel(&images[7], 32, 24)[1] > 200,
        "draws recover after empty input"
    );
}

#[test]
fn streamed_draws_report_geometry_and_group_cache_deltas() {
    let (images, calls) = render_steps(steps());
    let observed = calls.lock().unwrap();
    let first_count = observed.counts[0].0;
    assert!(
        observed.lent[0] >= 2,
        "streamed scene must lend multiple chunks"
    );
    assert_eq!(
        first_count, observed.lent[0] as u64,
        "first call prepares every lent chunk"
    );
    assert!(
        observed.counts[0].1 > 0,
        "first call builds an external group"
    );
    assert_eq!(
        observed.counts[1],
        (0, 0),
        "unchanged state reuses both caches"
    );
    assert_eq!(
        observed.counts[2],
        (0, 1),
        "an import switch reuses geometry only"
    );
    assert_eq!(
        observed.counts[3],
        (0, 0),
        "switching back reuses the cached group"
    );
    assert_eq!(
        observed.counts[4].0, 0,
        "the retained one-chunk list is cached"
    );
    assert_eq!(
        observed.counts[5].0,
        first_count - 1,
        "full list prepares only excluded chunks"
    );
    assert_eq!(
        observed.counts[6],
        (0, 0),
        "empty input clears draws before import validation"
    );
    assert_eq!(
        observed.counts[7].0, first_count,
        "full list after empty prepares all chunks"
    );
    assert_ne!(
        Rig::pixel(&images[5], 32, 24),
        Rig::pixel(&images[6], 32, 24)
    );
}

#[test]
fn a_changed_front_face_reprepares_every_chunk() {
    let mut frame_steps = vec![Step {
        blue: false,
        chunks: ChunkSelection::Full,
        wrong_import: false,
        front_face: CCW,
    }];
    frame_steps.push(frame_steps[0]);
    frame_steps.push(Step {
        front_face: wgpu::FrontFace::Cw,
        ..frame_steps[0]
    });
    let (_, calls) = render_steps(frame_steps);
    let observed = calls.lock().unwrap();
    assert_eq!(
        observed.counts[1].0, 0,
        "unchanged front face reuses every draw"
    );
    assert_eq!(
        observed.counts[2].0, observed.lent[2] as u64,
        "changed front face prepares all chunks"
    );
}

pub(super) fn test_program_and_layout(resources: &GameResources) -> (GraphicsProgram, ExternalSet) {
    let runtime = resources.runtime();
    program_and_layout(&runtime)
}

pub(super) fn chunk_draw(
    resources: &GameResources,
    attributes: Vec<wgpu::VertexAttribute>,
) -> Result<GameChunkDraws, FrameError> {
    let (program, layout) = test_program_and_layout(resources);
    GameChunkDraws::new(
        NAME,
        resources.clone(),
        program,
        attributes,
        layout,
        Vec::new(),
    )
}
