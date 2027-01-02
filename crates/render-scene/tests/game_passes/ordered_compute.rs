//! Ordered compute sequence acceptance tests.
use super::common;
use super::fixture::{self, Rig, SIZE};
use super::pyramid_model::read_mip;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, FrameState,
    GameFeatureId, GamePassId, PassDeclaration, PassSlot, PlanningViews, PrepareContext,
    PreparedFeature,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{
    ComputeProgram, GraphicsProgram, Import, ImportedDraw, ImportedGeometry, PreparedProgramDraw,
};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::{
    compositor::{
        ColorOutput, ComputeDispatch, DispatchFrameImport, FrameSnapshotHandle, GameBuild,
        GameComputeSequence, GameComputeSpec, GameFeatureFactory, GameLevel, GamePassSpec,
        GamePasses, GameResources, GameTargets, LevelAccess, PassTarget, SnapshotReads,
        TargetDeclaration, TargetExtent,
    },
    wgpu,
};

const FEATURE: GameFeatureId = GameFeatureId::new("ordered");
const FILL: GamePassId = GamePassId {
    feature: FEATURE,
    pass: "fill",
    index: 0,
};
const COMPUTE: GamePassId = GamePassId {
    feature: FEATURE,
    pass: "compute",
    index: 0,
};
const SCRATCH: &str = "ordered.scratch";
const FIRST: &str = "ordered.first";
const SECOND: &str = "ordered.second";
const FAIL_A: &str = "ordered.fail.a";
const FAIL_B: &str = "ordered.fail.b";
const FAIL_C: &str = "ordered.fail.c";
const SIDE: u32 = 8;
const FLOAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const SCENE_RED: f32 = 0.25;
const ADD_A: f32 = 0.125;
const ADD_C: f32 = 0.75;
const SCENE_SEMANTIC: &str = "ordered.scene";

const COMPUTE_A: &str = "
@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;
@group(0) @binding(2) var<uniform> value: vec4<f32>;
@group(0) @binding(3) var output: texture_storage_2d<r32float, write>;
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
 let uv = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / vec2<f32>(8.0);
 let color = textureSampleLevel(scene, scene_sampler, uv, 0.0).r;
 textureStore(output, vec2<i32>(id.xy), vec4<f32>(color + value.x, 0.0, 0.0, 0.0));
}";
const COMPUTE_B: &str = "
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var output: texture_storage_2d<r32float, write>;
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
 let p = vec2<i32>(id.xy); let v = textureLoad(source, p, 0).r;
 textureStore(output, p, vec4<f32>(v * 2.0, 0.0, 0.0, 0.0));
}";
const COMPUTE_C: &str = "
@group(0) @binding(0) var<uniform> value: vec4<f32>;
@group(0) @binding(1) var output: texture_storage_2d<r32float, write>;
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
 textureStore(output, vec2<i32>(id.xy), vec4<f32>(value.x, 0.0, 0.0, 0.0));
}";
const VERTEX: &str = "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)); return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0); }";
const FILL_SHADER: &str =
    "@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.25, 0.5, 0.75, 1.0); }";

fn target(name: &'static str) -> TargetDeclaration {
    TargetDeclaration::new(name, FLOAT, TargetExtent::Fixed([SIDE; 2]))
        .with_usage(wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC)
}

fn binding(at: u32, semantic: &str, kind: ResourceKind) -> ResourceBinding {
    ResourceBinding {
        at: BindingAddress {
            set: 0,
            binding: at,
        },
        source: BindingSource::Engine(EngineSemantic::named(semantic)),
        visibility: wgpu::ShaderStages::COMPUTE,
        kind,
    }
}

fn compute_program(
    context: &GameBuild<'_>,
    source: &str,
    resources: Vec<ResourceBinding>,
) -> ComputeProgram {
    let stage = StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(source)),
            entry_point: "main".to_owned(),
            kind: StageKind::Compute,
        },
        StageDeclarations {
            resources: ResourceLayout::new(resources),
            constants: Vec::new(),
        },
    )
    .unwrap();
    context.resources.runtime().compute_program(&stage).unwrap()
}

fn sampled(at: u32, semantic: &str, filterable: bool) -> ResourceBinding {
    binding(
        at,
        semantic,
        ResourceKind::Texture {
            dimension: wgpu::TextureViewDimension::D2,
            sample: wgpu::TextureSampleType::Float { filterable },
            multisampled: false,
        },
    )
}

fn storage(at: u32, semantic: &str) -> ResourceBinding {
    binding(
        at,
        semantic,
        ResourceKind::StorageImage {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: FLOAT,
            dimension: wgpu::TextureViewDimension::D2,
        },
    )
}

fn uniform(at: u32, semantic: &str) -> ResourceBinding {
    binding(at, semantic, ResourceKind::Uniform { min_size: 16 })
}

fn uniform_import(build: &GameBuild<'_>, value: f32) -> Import {
    use wgpu::util::DeviceExt;
    let contents = [
        value.to_le_bytes(),
        0.0f32.to_le_bytes(),
        0.0f32.to_le_bytes(),
        0.0f32.to_le_bytes(),
    ]
    .concat();
    let buffer = build
        .context
        .device()
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ordered compute value"),
            contents: &contents,
            usage: wgpu::BufferUsages::UNIFORM,
        });
    Import::buffer(EngineSemantic::named("ordered.value"), buffer)
}

fn level(
    build: &GameBuild<'_>,
    name: &'static str,
    semantic: &str,
    access: LevelAccess,
) -> Result<Import, FrameError> {
    Ok(build.targets.import_level(
        name,
        EngineSemantic::named(semantic),
        GameLevel { layer: 0, mip: 0 },
        access,
    )?)
}

struct Programs {
    seed: GraphicsProgram,
}

struct Parts {
    targets: GameTargets,
    resources: GameResources,
    snapshots: FrameSnapshotHandle,
    sequence: GameComputeSequence,
    failure: Arc<Mutex<Option<FrameError>>>,
    missing: Arc<AtomicBool>,
    programs: Programs,
    draws: parking_lot::RwLock<Vec<PreparedProgramDraw>>,
}

#[derive(Clone)]
struct Game(Arc<Parts>);

fn fill_spec() -> GamePassSpec {
    GamePassSpec::new(FILL)
        .at(FrameState::OverOpaque)
        .writing([ColorOutput::Frame])
}

impl FrameFeature for Game {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let fill = self.0.targets.plan_pass(&fill_spec(), passes, views)?;
        let compute = self
            .0
            .targets
            .plan_compute_pass(self.0.sequence.spec(), passes, views)?;
        Ok(FeatureDeclaration {
            passes: vec![fill, compute],
            effects: Vec::new(),
        })
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(self.clone()))
    }
}

impl Game {
    fn prepare_fill(&self, context: &PrepareContext<'_>) -> Result<(), FrameError> {
        let target = PassTarget::of(context, fill_spec().entry())?;
        let state = target.render_state(RasterState {
            cull: None,
            front_face: wgpu::FrontFace::Ccw,
            alpha_to_coverage: false,
        });
        let draw = self
            .0
            .resources
            .runtime()
            .prepare_imported_draw(
                &ImportedDraw {
                    program: &self.0.programs.seed,
                    state: &state,
                    vertex_inputs: &[],
                    bindings: &[],
                    imports: &[],
                    sets: &[],
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    geometry: &ImportedGeometry::Vertices { first: 0, count: 3 },
                    instances: 0..1,
                    owners: &[],
                },
                target
                    .signature()
                    .map_err(|error| common::program_error("ordered", &error))?,
            )
            .map_err(|error| common::program_error("ordered", &error))?;
        target.admit("ordered", &draw)?;
        self.0.draws.write().push(draw);
        Ok(())
    }

    fn frame_imports(&self) -> Result<Vec<Import>, FrameError> {
        let lent = self.0.snapshots.current()?;
        let image = lent.color.ok_or_else(|| FrameError::FeaturePreparation {
            feature: "ordered",
            reason: "the frame lent no color snapshot".to_owned(),
        })?;
        Ok(vec![Import::texture(
            EngineSemantic::named(SCENE_SEMANTIC),
            image.texture,
            image.view,
        )])
    }
}

impl PreparedFeature for Game {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        self.0.draws.write().clear();
        self.prepare_fill(context)?;
        if self.0.missing.load(Ordering::Relaxed) {
            *self.0.failure.lock().unwrap() = self.0.sequence.prepare(context, &[]).err();
        } else {
            let imports = self.frame_imports()?;
            self.0.sequence.prepare(context, &imports)?;
        }
        Ok(())
    }

    fn draw(
        &self,
        context: &DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        if context.slot == PassSlot::Game(FILL) {
            for draw in self.0.draws.read().iter() {
                worldrunner_render_program::record::ProgramPass::new(pass)
                    .record(draw, &worldrunner_render_program::record::DrawOffsets::NONE);
            }
        }
        worldrunner_render_post::DrawRecord::none()
    }
}

struct Factory {
    failure: Arc<Mutex<Option<FrameError>>>,
    missing: Arc<AtomicBool>,
}

fn scene_sampler(build: &GameBuild<'_>) -> Import {
    Import::sampler(
        EngineSemantic::named("ordered.sampler"),
        build
            .context
            .device()
            .create_sampler(&wgpu::SamplerDescriptor::default()),
    )
}

/// Only the last dispatch needs the frame's import.
fn late_import_dispatches(build: &GameBuild<'_>) -> Result<Vec<ComputeDispatch>, FrameError> {
    let (fail_a, fail_b, fail_c) = (target(FAIL_A), target(FAIL_B), target(FAIL_C));
    Ok(vec![
        ComputeDispatch::new(2, "FAIL_A producer", [1, 1, 1])
            .writing([fail_a.mip(0, 0)])
            .importing([
                level(build, FAIL_A, "ordered.out", LevelAccess::Storage)?,
                uniform_import(build, ADD_C),
            ]),
        ComputeDispatch::new(1, "FAIL_B producer", [1, 1, 1])
            .reading([fail_a.mip(0, 0)])
            .writing([fail_b.mip(0, 0)])
            .importing([
                level(build, FAIL_A, "ordered.input", LevelAccess::Sampled)?,
                level(build, FAIL_B, "ordered.out", LevelAccess::Storage)?,
            ]),
        ComputeDispatch::new(0, "FAIL_C final frame import", [1, 1, 1])
            .writing([fail_c.mip(0, 0)])
            .importing([
                level(build, FAIL_C, "ordered.out", LevelAccess::Storage)?,
                scene_sampler(build),
                uniform_import(build, ADD_A),
            ])
            .importing_each_frame([DispatchFrameImport::new(SCENE_SEMANTIC)]),
    ])
}

/// `C` rewrites the target `B` has already read, so the results depend on the order.
fn ordered_dispatches(build: &GameBuild<'_>) -> Result<Vec<ComputeDispatch>, FrameError> {
    let (scratch, first, second) = (target(SCRATCH), target(FIRST), target(SECOND));
    Ok(vec![
        ComputeDispatch::new(0, "A snapshot seed", [1, 1, 1])
            .writing([scratch.mip(0, 0)])
            .importing([
                level(build, SCRATCH, "ordered.out", LevelAccess::Storage)?,
                scene_sampler(build),
                uniform_import(build, ADD_A),
            ])
            .importing_each_frame([DispatchFrameImport::new(SCENE_SEMANTIC)]),
        ComputeDispatch::new(1, "B first result", [1, 1, 1])
            .reading([scratch.mip(0, 0)])
            .writing([first.mip(0, 0)])
            .importing([
                level(build, SCRATCH, "ordered.input", LevelAccess::Sampled)?,
                level(build, FIRST, "ordered.out", LevelAccess::Storage)?,
            ]),
        ComputeDispatch::new(2, "C overwrite", [1, 1, 1])
            .writing([scratch.mip(0, 0)])
            .importing([
                level(build, SCRATCH, "ordered.out", LevelAccess::Storage)?,
                uniform_import(build, ADD_C),
            ]),
        ComputeDispatch::new(1, "D second result", [1, 1, 1])
            .reading([scratch.mip(0, 0)])
            .writing([second.mip(0, 0)])
            .importing([
                level(build, SCRATCH, "ordered.input", LevelAccess::Sampled)?,
                level(build, SECOND, "ordered.out", LevelAccess::Storage)?,
            ]),
    ])
}

fn sequence(
    build: &GameBuild<'_>,
    programs: Vec<ComputeProgram>,
    missing_case: bool,
) -> Result<GameComputeSequence, FrameError> {
    let dispatches = if missing_case {
        late_import_dispatches(build)?
    } else {
        ordered_dispatches(build)?
    };
    let spec = GameComputeSpec::new(COMPUTE)
        .at(FrameState::OverSnapshots)
        .reading_snapshots(SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        });
    GameComputeSequence::new(build, spec, programs, dispatches)
}

impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        "ordered"
    }
    fn snapshot_reads(&self) -> SnapshotReads {
        SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        }
    }
    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![
            target(SCRATCH),
            target(FIRST),
            target(SECOND),
            target(FAIL_A),
            target(FAIL_B),
            target(FAIL_C),
        ]
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let programs = vec![
            compute_program(
                build,
                COMPUTE_A,
                vec![
                    sampled(0, SCENE_SEMANTIC, true),
                    binding(
                        1,
                        "ordered.sampler",
                        ResourceKind::Sampler(wgpu::SamplerBindingType::Filtering),
                    ),
                    uniform(2, "ordered.value"),
                    storage(3, "ordered.out"),
                ],
            ),
            compute_program(
                build,
                COMPUTE_B,
                vec![
                    sampled(0, "ordered.input", false),
                    storage(1, "ordered.out"),
                ],
            ),
            compute_program(
                build,
                COMPUTE_C,
                vec![uniform(0, "ordered.value"), storage(1, "ordered.out")],
            ),
        ];
        let seed = common::graphics(
            &build.resources.runtime(),
            &format!("{VERTEX}{FILL_SHADER}"),
            "vs",
            "fs",
            StageDeclarations::default(),
            StageDeclarations::default(),
        );
        let sequence = sequence(build, programs, self.missing.load(Ordering::Relaxed))?;
        let parts = Parts {
            targets: build.targets.clone(),
            resources: build.resources.clone(),
            snapshots: build.snapshots.clone(),
            sequence,
            failure: self.failure.clone(),
            missing: self.missing.clone(),
            programs: Programs { seed },
            draws: parking_lot::RwLock::new(Vec::new()),
        };
        Ok(Box::new(Game(Arc::new(parts))))
    }
}

fn rig(failure: Arc<Mutex<Option<FrameError>>>, missing: Arc<AtomicBool>) -> Rig {
    let inventory = GamePasses::new().with(Arc::new(Factory { failure, missing }));
    Rig::new(&fixture::quad_scene(), SIZE, |settings| {
        settings.game_passes = inventory;
    })
}

fn pixels(rig: &Rig, name: &'static str) -> Vec<f32> {
    let texture = rig.renderer.game_targets().texture(name).unwrap();
    read_mip(rig, &texture, (0, 0))
}

#[test]
fn a_sequence_records_its_dispatches_in_order() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut rig = rig(Arc::new(Mutex::new(None)), Arc::new(AtomicBool::new(false)));
    let first_expected = (SCENE_RED + ADD_A) * 2.0;
    let second_expected = ADD_C * 2.0;
    for frame in 0..2 {
        rig.render().unwrap();
        assert_eq!(
            pixels(&rig, FIRST),
            vec![first_expected; (SIDE * SIDE) as usize],
            "frame {frame}"
        );
        assert_eq!(
            pixels(&rig, SECOND),
            vec![second_expected; (SIDE * SIDE) as usize],
            "frame {frame}"
        );
    }
}

#[test]
fn a_missing_frame_import_stages_nothing() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let failure = Arc::new(Mutex::new(None));
    let missing = Arc::new(AtomicBool::new(true));
    let mut rig = rig(failure.clone(), missing.clone());
    let error = rig.render().unwrap_err();
    let prepared = failure.lock().unwrap().clone().unwrap();
    assert!(
        matches!(prepared, FrameError::FeaturePreparation { ref reason, .. } if reason.contains("FAIL_C final frame import") && reason.contains(SCENE_SEMANTIC))
    );
    assert!(matches!(error, FrameError::UnstagedWrite(resource) if resource.name == FAIL_A));
    missing.store(false, Ordering::Relaxed);
    rig.render().unwrap();
    assert_eq!(
        pixels(&rig, FAIL_C),
        vec![SCENE_RED + ADD_A; (SIDE * SIDE) as usize]
    );
}
