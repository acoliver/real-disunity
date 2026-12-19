//! A scene replacement counts, beside its scene, the renderer generation built while the live
//! one still holds its storage, and what the incoming game passes may hold.
use super::replacement_beside;
use std::sync::Arc;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{FrameError, FrameFeature};
use worldrunner_render_scene::compositor::{
    GameBuild, GameFeatureFactory, GamePasses, RendererConfiguration,
};

struct Budgeted;

impl GameFeatureFactory for Budgeted {
    fn name(&self) -> &'static str {
        "budgeted"
    }

    fn resource_budget(&self) -> AllocationBudget {
        AllocationBudget(1 << 28)
    }

    fn build(&self, _context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        unreachable!("never built")
    }
}

#[test]
fn a_replacement_counts_the_generation_it_builds_and_its_game_budgets() {
    let limits = wgpu::Limits::default();
    let mut settings = RendererConfiguration::new(
        [1920, 1080],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    let generation = settings.allocations().validate(&limits).unwrap();
    assert!(
        generation >= 1920 * 1080 * 4,
        "the frame targets are counted"
    );
    assert_eq!(replacement_beside(&settings, &limits), generation);
    settings.game_passes = GamePasses::new().with(Arc::new(Budgeted));
    assert_eq!(
        replacement_beside(&settings, &limits),
        generation + (1 << 28)
    );
}
