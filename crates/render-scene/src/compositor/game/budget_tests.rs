//! The device memory a game's passes may hold, which the renderer counts before it uploads a
//! scene.
use super::{GameBuild, GameFeatureFactory, GamePasses};
use std::sync::Arc;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{FrameError, FrameFeature};

struct Budgeted(u64);

impl GameFeatureFactory for Budgeted {
    fn name(&self) -> &'static str {
        "budgeted"
    }

    fn resource_budget(&self) -> AllocationBudget {
        AllocationBudget(self.0)
    }

    fn build(&self, _context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        unreachable!("never built")
    }
}

#[test]
fn the_passes_may_hold_every_factory_budget() {
    assert_eq!(GamePasses::new().resource_budget_bytes(), 0);
    let passes = GamePasses::new()
        .with(Arc::new(Budgeted(1 << 28)))
        .with(Arc::new(Budgeted(1 << 24)))
        .with(Arc::new(Budgeted(0)));
    assert_eq!(passes.resource_budget_bytes(), (1 << 28) + (1 << 24));
    let huge = GamePasses::new()
        .with(Arc::new(Budgeted(u64::MAX)))
        .with(Arc::new(Budgeted(1)));
    assert_eq!(huge.resource_budget_bytes(), u64::MAX);
}
