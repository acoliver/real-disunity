use super::assembly::configured_presentation;
use crate::presentation::PresentationPolicy;
use crate::{
    GameRendering, PresentationBudget, PresentationCapture, PresentationPlanning, ViewerError,
    plan_presentation,
};
use std::sync::Arc;
use worldrunner_render_post::{FrameError, FrameFeature};
use worldrunner_render_scene::Viewport;
use worldrunner_render_scene::compositor::{
    GameBuild, GameFeatureFactory, GamePasses, TargetDeclaration, TargetExtent,
};
use worldrunner_render_scene::draw::DeferredRoute;

const BORROWED: &str = "route budget target";
const SIZE: Viewport = Viewport {
    width: 65,
    height: 49,
};

struct FrameTarget(&'static str);

impl GameFeatureFactory for FrameTarget {
    fn name(&self) -> &'static str {
        "route budget target factory"
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            self.0,
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Frame,
        )]
    }

    fn build(&self, _: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(crate::presentation::game_tests::Nothing))
    }
}

fn game(target: &'static str) -> GameRendering {
    GameRendering {
        passes: GamePasses::new().with(Arc::new(FrameTarget(target))),
        declared: None,
    }
}

fn budget(target: &'static str) -> u64 {
    let mut options = crate::tests::options();
    options.game = game(target);
    let limits = wgpu::Limits::default();
    let counted = plan_presentation(
        [SIZE.width, SIZE.height],
        &options,
        None,
        &limits,
        wgpu::Features::empty(),
        PresentationPlanning {
            capture: PresentationCapture::Ordinary,
            retained_effect_history: false,
        },
    )
    .unwrap()
    .validate(&limits)
    .unwrap();
    counted - u64::from(SIZE.width) * u64::from(SIZE.height) * 4
}

fn policy(target: &'static str, budget: u64) -> PresentationPolicy {
    PresentationPolicy {
        receiver_gradients: crate::presentation::receiver_reservation(None),
        budget: PresentationBudget(budget).into(),
        capture_pool: crate::CapturePoolPolicy::default(),
        recipes: false,
        game: game(target),
    }
}

#[test]
fn a_borrowed_route_target_does_not_count_against_the_startup_budget() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let budget = budget(BORROWED);
    let (slot, route) =
        DeferredRoute::new(vec![(BORROWED, wgpu::TextureFormat::Rgba8Unorm)]).shared_slot();
    let _slot = slot;
    let result = configured_presentation(
        &context,
        crate::presentation::COLOR,
        [SIZE, SIZE],
        crate::tests::CLAMP,
        None,
        (&policy(BORROWED, budget), Some(route)),
    );
    assert!(
        result.is_ok(),
        "borrowed route target should fit the budget"
    );
}

#[test]
fn a_game_target_outside_the_route_still_counts_against_the_startup_budget() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let budget = budget(BORROWED);
    let (slot, route) =
        DeferredRoute::new(vec![(BORROWED, wgpu::TextureFormat::Rgba8Unorm)]).shared_slot();
    let _slot = slot;
    let result = configured_presentation(
        &context,
        crate::presentation::COLOR,
        [SIZE, SIZE],
        crate::tests::CLAMP,
        None,
        (&policy("unborrowed game target", budget), Some(route)),
    );
    assert!(matches!(
        result,
        Err(ViewerError::Configuration(
            worldrunner_render_gpu::configuration::ConfigurationError::Budget { .. }
        ))
    ));
}
