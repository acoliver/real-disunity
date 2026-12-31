//! A scene replacement overlaps the live inventory until its old targets retire.
use crate::compositor::{
    GameBuild, GameFeatureFactory, GamePasses, RendererConfiguration, TargetDeclaration,
    TargetExtent,
};
use std::sync::Arc;
use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationSet, ConfigurationError};
use worldrunner_render_post::{FrameConfig, FrameError, FrameFeature, ToneMap};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const FRAME: [u32; 2] = [8, 8];
// Both generations need their own Rgba16Float colour and Depth32Float depth textures.
const STOCK_PAIR: u64 = 2 * 8 * 8 * (8 + 4);
const BACKING: u64 = 8 * 8 * 4;

struct Ledger([u32; 2]);

impl GameFeatureFactory for Ledger {
    fn name(&self) -> &'static str {
        "ledger"
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new("ledger", FORMAT, TargetExtent::Fixed(self.0)).persistent()]
    }

    fn build(&self, _: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        panic!("allocation planning must precede building the feature")
    }
}

fn settings(extent: [u32; 2]) -> RendererConfiguration {
    let mut settings = RendererConfiguration::new(FRAME, FORMAT, ToneMap::Clamp);
    settings.game_passes = GamePasses::new().with(Arc::new(Ledger(extent)));
    settings
}

fn check_peak(mut live: AllocationSet, candidate: AllocationSet, required: u64) {
    live.extend(candidate);
    let limits = wgpu::Limits::default();
    let budget = required - 1;
    assert_eq!(
        live.validate_budget::<()>(&limits, AllocationBudget(budget)),
        Err(ConfigurationError::Budget { required, budget })
    );
    assert_eq!(
        live.validate_budget::<()>(&limits, AllocationBudget(required)),
        Ok(required)
    );
}

#[test]
fn retained_identical_plan_counts_its_backing_once() {
    let live = settings(FRAME)
        .new_scene_allocations_with_route(None)
        .unwrap();
    check_peak(live.clone(), live, STOCK_PAIR + BACKING);
}

#[test]
fn fresh_scene_with_identical_settings_needs_both_backings() {
    let scene = settings(FRAME);
    let live = scene.new_scene_allocations_with_route(None).unwrap();
    let fresh = scene.new_scene_allocations_with_route(None).unwrap();
    check_peak(live, fresh, STOCK_PAIR + 2 * BACKING);
}

#[test]
fn fresh_scene_with_changed_extent_needs_both_backings() {
    let live = settings(FRAME)
        .new_scene_allocations_with_route(None)
        .unwrap();
    let fresh = settings([10, 6])
        .new_scene_allocations_with_route(None)
        .unwrap();
    check_peak(live, fresh, STOCK_PAIR + BACKING + 10 * 6 * 4);
}
