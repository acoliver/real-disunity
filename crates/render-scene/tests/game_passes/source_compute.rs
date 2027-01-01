//! A source stages the dispatch of its planned compute pass, and a later draw samples the result.
use super::draw_admission as shared;
use super::fixture::{Rig, SIZE, quad_scene};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    FrameConfig, FrameError, FrameFeature, PrepareContext, PreparedAccess,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{ComputeProgram, ImportedDispatch};
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameComputeSpec, GameDraw, GameFeatureFactory, GameFramePlan,
    GameLevel, GamePassSource, GamePassSpec, GamePasses, GamePlanView, GamePlannedPass,
    GameResources, GameTargets, LevelAccess, ReadyDraw, RecordedPass, TargetDeclaration,
    TargetExtent,
};
use worldrunner_render_scene::test_support::SceneTestSession;
use worldrunner_render_scene::wgpu;

const NAME: &str = "source.compute";
const IMAGE: &str = "source.compute.image";
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Fills the image with green, which neither the scene nor an unwritten target holds.
const KERNEL: &str = "
@group(0) @binding(0) var image: texture_storage_2d<rgba8unorm, write>;
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    textureStore(image, vec2<i32>(id.xy), vec4<f32>(0.0, 1.0, 0.0, 1.0));
}";

type Finishes = Arc<Mutex<Vec<Vec<RecordedPass>>>>;

fn image() -> TargetDeclaration {
    TargetDeclaration::new(IMAGE, FORMAT, TargetExtent::Fixed([8, 8]))
        .with_usage(wgpu::TextureUsages::STORAGE_BINDING)
}

fn fill() -> GameComputeSpec {
    GameComputeSpec::new(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("source-compute"),
        pass: "storage",
        index: 0,
    })
    .at(worldrunner_render_post::FrameState::OverOpaque)
    .writing_mips([image().mip(0, 0)])
}

fn show() -> GamePassSpec {
    GamePassSpec::new(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("source-compute"),
        pass: "draw",
        index: 0,
    })
    .at(worldrunner_render_post::FrameState::Final)
    .writing([ColorOutput::Frame])
    .reading([image().layer(0)])
}

fn refused(error: impl std::fmt::Display) -> FrameError {
    FrameError::FeaturePreparation {
        feature: NAME,
        reason: error.to_string(),
    }
}

fn kernel(build: &GameBuild<'_>) -> Result<ComputeProgram, FrameError> {
    let binding = ResourceBinding {
        at: BindingAddress { set: 0, binding: 0 },
        source: BindingSource::Engine(EngineSemantic::named(IMAGE)),
        visibility: wgpu::ShaderStages::COMPUTE,
        kind: ResourceKind::StorageImage {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: FORMAT,
            dimension: wgpu::TextureViewDimension::D2,
        },
    };
    let stage = StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(KERNEL)),
            entry_point: "main".to_owned(),
            kind: StageKind::Compute,
        },
        StageDeclarations {
            resources: ResourceLayout::new(vec![binding]),
            constants: Vec::new(),
        },
    )
    .map_err(refused)?;
    build
        .resources
        .runtime()
        .compute_program(&stage)
        .map_err(refused)
}

struct Factory(Finishes);

impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        NAME
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        vec![image()]
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let draw =
            shared::fullscreen_draw(build, shared::float_binding(), shared::WGSL, Vec::new())?
                .reading(vec![(
                    EngineSemantic::named(shared::SEMANTIC),
                    image().layer(0),
                )])?;
        Ok(build.game_pass_source(ComputeSource {
            targets: build.targets.clone(),
            resources: build.resources.clone(),
            kernel: kernel(build)?,
            draw,
            finishes: self.0.clone(),
        }))
    }
}

struct ComputeSource {
    targets: GameTargets,
    resources: GameResources,
    kernel: ComputeProgram,
    draw: GameDraw,
    finishes: Finishes,
}

impl ComputeSource {
    fn stage_fill(&self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let import = self.targets.import_level(
            IMAGE,
            EngineSemantic::named(IMAGE),
            GameLevel { layer: 0, mip: 0 },
            LevelAccess::Storage,
        )?;
        let dispatch = self
            .resources
            .runtime()
            .prepare_imported_dispatch(&ImportedDispatch {
                program: &self.kernel,
                bindings: &[],
                imports: &[import],
                groups: [1, 1, 1],
                owners: &[],
            })
            .map_err(refused)?;
        let access = PreparedAccess {
            reads: &[],
            writes: &[image().mip(0, 0)],
        };
        context.record_in_compute_pass(fill().entry(), "fill image", access, Box::new(dispatch))
    }
}

impl GamePassSource for ComputeSource {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        Ok(GameFramePlan {
            passes: vec![
                GamePlannedPass::Compute(fill()),
                GamePlannedPass::Draw {
                    spec: show(),
                    allow_empty: false,
                },
            ],
            ..GameFramePlan::default()
        })
    }

    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        self.stage_fill(context)?;
        let import = self
            .targets
            .import(IMAGE, EngineSemantic::named(shared::SEMANTIC))?;
        let ready = shared::prepare_at(context, &mut self.draw, show().entry(), &[import])?;
        Ok(vec![ready])
    }

    fn finish(&mut self, _: &mut PrepareContext<'_>, recorded: &[RecordedPass]) {
        self.finishes.lock().unwrap().push(recorded.to_vec());
    }
}

#[test]
fn a_draw_samples_what_the_sources_compute_pass_wrote_and_finish_lists_only_the_draw() {
    let _session = SceneTestSession::acquire();
    let finishes = Finishes::default();
    let factory = Arc::new(Factory(finishes.clone()));
    let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    });
    let pixels = rig.render().unwrap();
    let shown = Rig::pixel(&pixels, 20, 20);
    assert!(
        shown[1] > 200 && shown[0] < 50 && shown[2] < 50,
        "the draw shows the green the dispatch wrote: {shown:?}"
    );
    assert_eq!(
        *finishes.lock().unwrap(),
        [vec![RecordedPass {
            entry: show().entry(),
            draws: 1
        }]]
    );
}
