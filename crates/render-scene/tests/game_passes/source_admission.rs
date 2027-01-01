//! A preparation-only source follows the same producer rules as a prepared feature.
use super::fixture::{Rig, SIZE, quad_scene};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    FrameConfig, FrameError, FrameFeature, FrameState, GameFeatureId, GamePassId, PrepareContext,
    ResourceRef,
};
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameFeatureFactory, GameFramePlan, GamePassSource, GamePassSpec,
    GamePasses, GamePlanView, GamePlannedPass, ReadyDraw, RecordedPass, TargetDeclaration,
    TargetExtent,
};
use worldrunner_render_scene::test_support::SceneTestSession;
use worldrunner_render_scene::wgpu;

const FEATURE: GameFeatureId = GameFeatureId::new("source-admission");

const fn game_id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: FEATURE,
        pass,
        index,
    }
}

const NAME: &str = "source.admission";
const IMAGE: ResourceRef = ResourceRef::new(NAME);

#[derive(Default)]
struct State {
    plan: GameFramePlan,
    prepares: usize,
    finished: Vec<Vec<RecordedPass>>,
}

#[derive(Clone)]
struct Source(Arc<Mutex<State>>);

impl GameFeatureFactory for Source {
    fn name(&self) -> &'static str {
        NAME
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            NAME,
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Fixed(SIZE),
        )]
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(build.game_pass_source(self.clone()))
    }
}

impl GamePassSource for Source {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        Ok(self.0.lock().unwrap().plan.clone())
    }

    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        self.0.lock().unwrap().prepares += 1;
        Ok(Vec::new())
    }

    fn finish(&mut self, _: &mut PrepareContext<'_>, records: &[RecordedPass]) {
        self.0.lock().unwrap().finished.push(records.to_vec());
    }
}

fn rig() -> (Rig, Arc<Mutex<State>>) {
    let state = Arc::new(Mutex::new(State::default()));
    let game = Arc::new(Source(state.clone()));
    let rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(game);
    });
    (rig, state)
}

fn refused_before_prepare(plan: GameFramePlan, expected: &FrameError) {
    let _session = SceneTestSession::acquire();
    let (mut rig, state) = rig();
    state.lock().unwrap().plan = plan;
    assert_eq!(&rig.render().unwrap_err(), expected);
    {
        let mut state = state.lock().unwrap();
        assert_eq!(state.prepares, 0);
        assert!(state.finished.is_empty());
        state.plan = GameFramePlan::default();
    }
    rig.render().unwrap();
    let state = state.lock().unwrap();
    assert_eq!(state.prepares, 1);
    assert_eq!(state.finished, [Vec::<RecordedPass>::new()]);
}

#[test]
fn prepared_source_cannot_read_an_unproduced_target() {
    let plan = GameFramePlan {
        prepared_reads: vec![IMAGE],
        ..GameFramePlan::default()
    };
    refused_before_prepare(plan, &FrameError::MissingProducer(IMAGE));
}

#[test]
fn prepared_source_reports_the_repeated_write_by_resource() {
    let plan = GameFramePlan {
        prepared_writes: vec![IMAGE, IMAGE],
        ..GameFramePlan::default()
    };
    refused_before_prepare(plan, &FrameError::RepeatedPreparedWrite(IMAGE));
}

#[test]
fn an_empty_plan_and_an_empty_raster_pass_have_different_records() {
    let _session = SceneTestSession::acquire();
    let (mut rig, state) = rig();
    rig.render().unwrap();
    let spec = GamePassSpec::new(game_id("source-admission-final-composite", 0))
        .at(FrameState::Final)
        .writing([ColorOutput::Frame]);
    let entry = spec.entry();
    state
        .lock()
        .unwrap()
        .plan
        .passes
        .push(GamePlannedPass::Draw {
            spec,
            allow_empty: true,
        });
    rig.render().unwrap();
    state.lock().unwrap().plan.passes.clear();
    rig.render().unwrap();
    let state = state.lock().unwrap();
    assert_eq!(state.prepares, 3);
    assert_eq!(
        state.finished,
        [vec![], vec![RecordedPass { entry, draws: 0 }], vec![]]
    );
}
