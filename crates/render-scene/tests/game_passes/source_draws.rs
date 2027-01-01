//! Each ready draw keeps its own group, even when the same `GameDraw` prepares both.
use super::draw_admission as shared;
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    FrameConfig, FrameError, FrameFeature, PassEntry, PassSlot, PrepareContext,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind,
};
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameDraw, GameFeatureFactory, GameFramePlan, GamePassSource,
    GamePassSpec, GamePasses, GamePlanView, GamePlannedPass, ReadyDraw, RecordedPass,
    TargetDeclaration,
};
use worldrunner_render_scene::test_support::SceneTestSession;
use worldrunner_render_scene::wgpu;

const NAME: &str = "source.draws";
const ENTRY: PassEntry = PassEntry::new(PassSlot::Game(worldrunner_render_post::GamePassId {
    feature: worldrunner_render_post::GameFeatureId::new("source-draws"),
    pass: "draw",
    index: 0,
}));
const WGSL: &str = "
@group(0) @binding(0) var<uniform> params: vec4<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    return vec4<f32>(p[i], 0.0, 1.0);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    if (p.x < params.x || p.x >= params.y) { discard; }
    return vec4<f32>(params.z, params.w, 0.0, 1.0);
}";

struct DrawFactory {
    draw_count: usize,
    finishes: Arc<Mutex<Vec<Vec<RecordedPass>>>>,
}

impl GameFeatureFactory for DrawFactory {
    fn name(&self) -> &'static str {
        NAME
    }
    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        Vec::new()
    }
    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let binding = ResourceBinding {
            at: BindingAddress { set: 0, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named("params")),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Uniform { min_size: 16 },
        };
        let first = [0.0_f32, 40.0, 1.0, 0.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let second = [16.0_f32, 64.0, 0.0, 1.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let buffers = build
            .resources
            .declare_uniforms(
                "source draw rectangles and colours",
                &[16, 16],
                Some(&[&first, &second]),
            )
            .map_err(|error| FrameError::FeaturePreparation {
                feature: NAME,
                reason: error.to_string(),
            })?;
        let draw = shared::fullscreen_draw(build, binding, WGSL, Vec::new())?;
        Ok(build.game_pass_source(DrawSource {
            resources: build.resources.clone(),
            buffers: buffers.into_iter().take(self.draw_count).collect(),
            draw,
            finishes: self.finishes.clone(),
        }))
    }
}

struct DrawSource {
    resources: worldrunner_render_scene::compositor::GameResources,
    buffers: Vec<worldrunner_render_scene::compositor::GameBuffer>,
    draw: GameDraw,
    finishes: Arc<Mutex<Vec<Vec<RecordedPass>>>>,
}

impl GamePassSource for DrawSource {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        Ok(GameFramePlan {
            passes: vec![GamePlannedPass::Draw {
                spec: GamePassSpec::new(worldrunner_render_post::GamePassId {
                    feature: worldrunner_render_post::GameFeatureId::new("source-draws"),
                    pass: "draw",
                    index: 0,
                })
                .at(worldrunner_render_post::FrameState::Final)
                .writing([ColorOutput::Frame]),
                allow_empty: false,
            }],
            ..GameFramePlan::default()
        })
    }
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        let mut ready = Vec::new();
        for &buffer in &self.buffers {
            let import = self
                .resources
                .import_buffer(EngineSemantic::named("params"), buffer)?;
            ready.push(shared::prepare_at(
                context,
                &mut self.draw,
                ENTRY,
                &[import],
            )?);
        }
        Ok(ready)
    }
    fn finish(&mut self, _: &mut PrepareContext<'_>, records: &[RecordedPass]) {
        self.finishes.lock().unwrap().push(records.to_vec());
    }
}

#[test]
fn two_draws_with_separate_external_groups_render_in_order_and_finish_counts_both() {
    let _session = SceneTestSession::acquire();
    let finishes = Arc::new(Mutex::new(Vec::new()));
    let mut rig = super::fixture::Rig::new(
        &super::fixture::quad_scene(),
        super::fixture::SIZE,
        |settings| {
            settings.game_passes = GamePasses::new().with(Arc::new(DrawFactory {
                draw_count: 2,
                finishes: finishes.clone(),
            }));
        },
    );
    let pixels = rig.render().unwrap();
    let left = super::fixture::Rig::pixel(&pixels, 8, 20);
    let overlap = super::fixture::Rig::pixel(&pixels, 36, 20);
    let right = super::fixture::Rig::pixel(&pixels, 52, 20);
    assert!(left[0] > left[1], "first group's left area: {left:?}");
    assert!(
        overlap[1] > overlap[0],
        "second draw wins the overlap: {overlap:?}"
    );
    assert!(right[1] > right[0], "second group's right area: {right:?}");
    assert_eq!(
        finishes.lock().unwrap()[0],
        [RecordedPass {
            entry: ENTRY,
            draws: 2
        }]
    );
}

#[test]
fn a_kept_game_draw_is_prepared_again_and_renders_in_a_later_frame() {
    let _session = SceneTestSession::acquire();
    let finishes = Arc::new(Mutex::new(Vec::new()));
    let mut rig = super::fixture::Rig::new(
        &super::fixture::quad_scene(),
        super::fixture::SIZE,
        |settings| {
            settings.game_passes = GamePasses::new().with(Arc::new(DrawFactory {
                draw_count: 1,
                finishes: finishes.clone(),
            }));
        },
    );
    let first = rig.render().unwrap();
    let later = rig.render().unwrap();
    assert_eq!(first, later);
    assert_eq!(finishes.lock().unwrap().len(), 2);
    let covered = super::fixture::Rig::pixel(&later, 36, 20);
    let outside = super::fixture::Rig::pixel(&later, 52, 20);
    assert!(covered[0] > covered[1], "first draw is red: {covered:?}");
    assert_ne!(covered, outside, "the later frame rendered the draw");
}
