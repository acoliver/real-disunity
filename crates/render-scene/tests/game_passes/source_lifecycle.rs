//! Real-frame lifecycle, refusal and changing-plan coverage for a game pass source.
use super::fixture::{Rig, SIZE, quad_scene};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    FrameConfig, FrameError, FrameFeature, FrameState, GameFeatureId, GamePassId, PrepareContext,
};
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameFeatureFactory, GameFramePlan, GamePassSource, GamePassSpec,
    GamePasses, GamePlanView, GamePlannedPass, ReadyDraw, RecordedPass, TargetDeclaration,
    TargetExtent,
};
use worldrunner_render_scene::test_support::SceneTestSession;
use worldrunner_render_scene::wgpu;

const FEATURE: GameFeatureId = GameFeatureId::new("source-lifecycle");

const fn game_id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: FEATURE,
        pass,
        index,
    }
}

const NAME: &str = "source.lifecycle";
const TARGET: &str = "source.lifecycle.target";

#[derive(Default)]
struct State {
    plan: GameFramePlan,
    refuse_plan: bool,
    refuse_prepare: bool,
    prepares: usize,
    finishes: Vec<Vec<RecordedPass>>,
    published: usize,
}

#[derive(Clone)]
struct Source(Arc<Mutex<State>>);

impl GameFeatureFactory for Source {
    fn name(&self) -> &'static str {
        NAME
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            TARGET,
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
        let state = self.0.lock().unwrap();
        if state.refuse_plan {
            return Err(FrameError::FeaturePreparation {
                feature: NAME,
                reason: "plan refused".into(),
            });
        }
        Ok(state.plan.clone())
    }

    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        let mut state = self.0.lock().unwrap();
        state.prepares += 1;
        if state.refuse_prepare {
            return Err(FrameError::FeaturePreparation {
                feature: NAME,
                reason: "prepare refused".into(),
            });
        }
        Ok(Vec::new())
    }

    fn finish(&mut self, context: &mut PrepareContext<'_>, records: &[RecordedPass]) {
        let shared = self.0.clone();
        self.0.lock().unwrap().finishes.push(records.to_vec());
        context.publish(move || shared.lock().unwrap().published += 1);
    }
}

fn spec(index: u32) -> GamePassSpec {
    GamePassSpec::new(game_id("source-lifecycle-target-write", index))
        .at(FrameState::Final)
        .writing([ColorOutput::Target(
            TargetDeclaration::new(
                TARGET,
                wgpu::TextureFormat::Rgba8Unorm,
                TargetExtent::Fixed(SIZE),
            )
            .layer(0),
        )])
}

fn planned(spec: GamePassSpec, allow_empty: bool) -> GamePlannedPass {
    GamePlannedPass::Draw { spec, allow_empty }
}

fn rig() -> (Rig, Arc<Mutex<State>>) {
    let state = Arc::new(Mutex::new(State::default()));
    let game = Arc::new(Source(state.clone()));
    let rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(game);
    });
    (rig, state)
}

#[test]
fn changing_plans_are_used_each_frame_and_finish_counts_follow_the_current_plan() {
    let _session = SceneTestSession::acquire();
    let (mut rig, state) = rig();
    rig.render().unwrap();
    state.lock().unwrap().plan.passes = vec![planned(spec(0), true)];
    rig.render().unwrap();
    state.lock().unwrap().plan.passes.clear();
    rig.render().unwrap();
    state.lock().unwrap().plan.passes = vec![planned(spec(1), true), planned(spec(0), true)];
    rig.render().unwrap();
    let state = state.lock().unwrap();
    assert_eq!(state.prepares, 4);
    assert_eq!(state.finishes.len(), 4);
    assert!(state.finishes[0].is_empty());
    assert_eq!(state.finishes[1].len(), 1);
    assert!(state.finishes[2].is_empty());
    assert_eq!(
        state.finishes[3]
            .iter()
            .map(|pass| pass.entry)
            .collect::<Vec<_>>(),
        vec![spec(1).entry(), spec(0).entry()]
    );
}

#[test]
fn empty_pass_refuses_by_default_and_allowed_empty_pass_records_zero() {
    let _session = SceneTestSession::acquire();
    let (mut rig, state) = rig();
    state.lock().unwrap().plan.passes = vec![planned(spec(0), false)];
    assert_eq!(
        rig.render().unwrap_err(),
        FrameError::FeaturePreparation {
            feature: "game pass source",
            reason: format!(
                "pass {}: a planned draw pass returned no draws",
                spec(0).entry()
            ),
        }
    );
    state.lock().unwrap().plan.passes[0] = planned(spec(0), true);
    rig.render().unwrap();
    let state = state.lock().unwrap();
    assert_eq!(
        state.finishes,
        [vec![RecordedPass {
            entry: spec(0).entry(),
            draws: 0
        }]]
    );
}

#[test]
fn plan_and_prepare_refusals_do_not_finish_and_the_next_frame_can_succeed() {
    let _session = SceneTestSession::acquire();
    let (mut rig, state) = rig();
    state.lock().unwrap().refuse_plan = true;
    assert_eq!(
        rig.render().unwrap_err(),
        FrameError::FeaturePreparation {
            feature: NAME,
            reason: "plan refused".into()
        }
    );
    {
        let mut state = state.lock().unwrap();
        assert!(state.finishes.is_empty());
        state.refuse_plan = false;
        state.refuse_prepare = true;
    }
    assert_eq!(
        rig.render().unwrap_err(),
        FrameError::FeaturePreparation {
            feature: NAME,
            reason: "prepare refused".into()
        }
    );
    {
        let mut state = state.lock().unwrap();
        assert!(state.finishes.is_empty());
        state.refuse_prepare = false;
    }
    rig.render().unwrap();
    assert_eq!(state.lock().unwrap().finishes, [Vec::<RecordedPass>::new()]);
}

#[test]
fn cancelled_frame_discards_staged_publication() {
    let _session = SceneTestSession::acquire();
    let (mut rig, state) = rig();
    rig.render_cancelled().unwrap();
    assert_eq!(state.lock().unwrap().published, 0);
    rig.render().unwrap();
    assert_eq!(state.lock().unwrap().published, 1);
}
