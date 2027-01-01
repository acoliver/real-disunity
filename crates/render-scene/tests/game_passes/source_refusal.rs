//! A later feature refusal cancels the source's staged publication and permits a fresh frame.
use super::fixture::{Rig, SIZE, quad_scene};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameConfig, FrameError, FrameFeature,
    PassDeclaration, PlanningViews, PrepareContext, PreparedFeature,
};
use worldrunner_render_scene::compositor::{
    GameBuild, GameFeatureFactory, GameFramePlan, GamePassSource, GamePasses, GamePlanView,
    ReadyDraw, RecordedPass, TargetDeclaration, TargetExtent,
};
use worldrunner_render_scene::test_support::SceneTestSession;
use worldrunner_render_scene::wgpu;

#[derive(Default)]
struct Seen {
    plans: usize,
    prepares: usize,
    finishes: usize,
    published: usize,
    staged: usize,
    refuse: bool,
}
struct Factory(Arc<Mutex<Seen>>);
impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        "source.refusal"
    }
    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            "source.refusal",
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Fixed(SIZE),
        )]
    }
    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(build.game_pass_source(Source(self.0.clone())))
    }
}
struct Source(Arc<Mutex<Seen>>);
impl GamePassSource for Source {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        self.0.lock().unwrap().plans += 1;
        Ok(GameFramePlan::default())
    }
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        {
            let mut state = self.0.lock().unwrap();
            state.prepares += 1;
            state.staged += 1;
        }
        let shared = self.0.clone();
        context.publish(move || shared.lock().unwrap().published += 1);
        Ok(Vec::new())
    }
    fn finish(&mut self, context: &mut PrepareContext<'_>, _: &[RecordedPass]) {
        {
            let mut state = self.0.lock().unwrap();
            state.finishes += 1;
            state.staged += 1;
        }
        let shared = self.0.clone();
        context.publish(move || shared.lock().unwrap().published += 1);
    }
}
struct Later(Arc<Mutex<Seen>>);
impl GameFeatureFactory for Later {
    fn name(&self) -> &'static str {
        "later refusal"
    }
    fn build(&self, _: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(LaterFeature(self.0.clone())))
    }
}
#[derive(Clone)]
struct LaterFeature(Arc<Mutex<Seen>>);
impl FrameFeature for LaterFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }
    fn plan(
        &self,
        _: &mut Vec<PassDeclaration>,
        _: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        Ok(self.declare())
    }
    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(self.clone()))
    }
}
impl PreparedFeature for LaterFeature {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        if self.0.lock().unwrap().refuse {
            return Err(FrameError::FeaturePreparation {
                feature: "later refusal",
                reason: "stop after source prepare".into(),
            });
        }
        Ok(())
    }
    fn draw(
        &self,
        _: &DrawContext,
        _: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}

#[test]
fn later_refusal_discards_source_publication_and_next_frame_plans_again() {
    let _session = SceneTestSession::acquire();
    let seen = Arc::new(Mutex::new(Seen {
        refuse: true,
        ..Seen::default()
    }));
    let source = Arc::new(Factory(seen.clone()));
    let later = Arc::new(Later(seen.clone()));
    let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(source).with(later);
    });
    assert_eq!(
        rig.render().unwrap_err(),
        FrameError::FeaturePreparation {
            feature: "later refusal",
            reason: "stop after source prepare".into()
        }
    );
    {
        let mut state = seen.lock().unwrap();
        assert_eq!(
            (
                state.plans,
                state.prepares,
                state.finishes,
                state.staged,
                state.published
            ),
            (1, 1, 0, 1, 0)
        );
        state.refuse = false;
    }
    rig.render().unwrap();
    let state = seen.lock().unwrap();
    assert_eq!(
        (
            state.plans,
            state.prepares,
            state.finishes,
            state.staged,
            state.published
        ),
        (2, 2, 1, 3, 2)
    );
}
