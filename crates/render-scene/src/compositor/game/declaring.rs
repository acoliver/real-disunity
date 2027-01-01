//! A game that declares which stock surfaces it draws and records nothing, for tests of what
//! the declaration takes out of the stock frame.
use super::{GameBuffer, GameBufferDeclaration, GameBufferUsage, GameResourceError, GameResources};
use super::{GameBuild, GameFeatureFactory, GamePasses, StockReplacement};
use crate::compositor::{ConfiguredFrameRenderer, RendererConfiguration};
use crate::device::GpuContext;
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::configuration::{AllocationBudget, ConfigurationError};
use worldrunner_render_post::ToneMap;
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PassDeclaration,
    PlanningViews, PrepareContext, PreparedFeature,
};

struct Declaring(StockReplacement);

struct Silent;

impl FrameFeature for Silent {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        _passes: &mut Vec<PassDeclaration>,
        _views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        Ok(self.declare())
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Silent))
    }
}

const _: () = worldrunner_render_post::assert_send_sync::<Silent>();
impl PreparedFeature for Silent {
    fn prepare(&mut self, _context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }

    fn draw(
        &self,
        _context: &DrawContext,
        _pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}

impl GameFeatureFactory for Declaring {
    fn name(&self) -> &'static str {
        "declaring"
    }

    fn replaces_stock(&self) -> StockReplacement {
        self.0
    }

    fn build(&self, _context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(Silent))
    }
}

/// An inventory of one game that draws `replaces` and nothing else.
pub(crate) fn declaring_stock(replaces: StockReplacement) -> GamePasses {
    GamePasses::new().with(Arc::new(Declaring(replaces)))
}

#[derive(Default)]
struct Recorder {
    builds: Mutex<Vec<(GameResources, GameBuffer)>>,
}

impl GameFeatureFactory for Recorder {
    fn name(&self) -> &'static str {
        "generation recorder"
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let tint = context.resources.declare_buffer(&GameBufferDeclaration {
            label: "recorder.tint",
            usage: GameBufferUsage::Uniform,
            contents: &[0; 16],
        })?;
        self.builds
            .lock()
            .unwrap()
            .push((context.resources.clone(), tint));
        Ok(Box::new(Silent))
    }
}

#[test]
fn factory_resources_keep_their_generation_across_renderer_replacement() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let recorder = Arc::new(Recorder::default());
    let mut settings =
        RendererConfiguration::new([5, 3], wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    settings.game_passes = GamePasses::new().with(recorder.clone());
    let mut replacement = settings.clone();
    replacement.frame.size = [7, 3];
    // The old generation stays live while the renderer builds its replacement.
    let mut peak = settings.allocations();
    peak.extend(replacement.allocations());
    let budget = AllocationBudget(peak.validate(&context.device().limits()).unwrap());
    let mut renderer = ConfiguredFrameRenderer::new(&context, settings.clone(), budget).unwrap();
    assert_eq!(renderer.generation(), 0);
    let tint = || worldrunner_render_program::binding::EngineSemantic::named("recorder.tint");
    let (first, handle) = recorder.builds.lock().unwrap()[0].clone();
    assert_eq!(first.renderer_generation(), Some(0));
    assert!(first.import_buffer(tint(), handle).is_ok());
    let mut too_big = settings;
    too_big.frame.size = [100, 100];
    assert!(matches!(
        renderer.reconfigure(&context, too_big),
        Err(ConfigurationError::Budget { .. })
    ));
    assert_eq!(renderer.generation(), 0);
    assert_eq!(first.renderer_generation(), Some(0));
    assert_eq!(recorder.builds.lock().unwrap().len(), 1);
    renderer.reconfigure(&context, replacement).unwrap();
    assert_eq!(recorder.builds.lock().unwrap().len(), 2);
    assert_eq!(renderer.generation(), 1);
    let (second, second_handle) = recorder.builds.lock().unwrap().pop().unwrap();
    assert_eq!(second.renderer_generation(), Some(1));
    assert_ne!(second_handle, handle, "the new generation declared its own");
    assert_eq!(
        first.renderer_generation(),
        Some(0),
        "the retained generation keeps its own"
    );
    assert!(second.import_buffer(tint(), second_handle).is_ok());
    assert!(first.import_buffer(tint(), handle).is_ok());
    assert!(matches!(
        second.import_buffer(tint(), handle),
        Err(GameResourceError::Foreign("game buffer"))
    ));
}

struct TargetInventory(&'static str);

impl GameFeatureFactory for TargetInventory {
    fn name(&self) -> &'static str {
        "route inventory target"
    }

    fn targets(
        &self,
        _frame: &worldrunner_render_post::FrameConfig,
    ) -> Vec<super::TargetDeclaration> {
        vec![super::TargetDeclaration::new(
            self.0,
            wgpu::TextureFormat::Rgba8Unorm,
            super::TargetExtent::Frame,
        )]
    }

    fn build(&self, _context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(Silent))
    }
}

fn inventory_settings(size: [u32; 2], target: &'static str) -> RendererConfiguration {
    let mut settings =
        RendererConfiguration::new(size, wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    settings.game_passes = GamePasses::new().with(Arc::new(TargetInventory(target)));
    settings
}

fn inventory_route() -> crate::compositor::RouteHandle {
    crate::compositor::RouteHandle::from_route(
        vec![("route albedo", wgpu::TextureFormat::Rgba8Unorm)],
        Arc::default(),
    )
}

fn renderer_bytes(renderer: &ConfiguredFrameRenderer, context: &GpuContext) -> u64 {
    renderer.resident_bytes(&context.device().limits()).unwrap()
}

#[test]
fn route_target_is_excluded_from_construction_inventory() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let settings = inventory_settings([8, 8], "route albedo");
    let budget = AllocationBudget(1_000_000);
    let routed = ConfiguredFrameRenderer::new_with_route(
        &context,
        settings.clone(),
        budget,
        Some(inventory_route()),
        None,
    )
    .unwrap();
    let control = ConfiguredFrameRenderer::new(&context, settings, budget).unwrap();
    assert_eq!(
        renderer_bytes(&control, &context) - renderer_bytes(&routed, &context),
        8 * 8 * 4
    );
}

#[test]
fn route_target_stays_excluded_after_reconfigure() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let budget = AllocationBudget(1_000_000);
    let initial = inventory_settings([8, 8], "route albedo");
    let mut routed = ConfiguredFrameRenderer::new_with_route(
        &context,
        initial.clone(),
        budget,
        Some(inventory_route()),
        None,
    )
    .unwrap();
    let mut control = ConfiguredFrameRenderer::new(&context, initial, budget).unwrap();
    let replacement = inventory_settings([10, 6], "route albedo");
    routed.reconfigure(&context, replacement.clone()).unwrap();
    control.reconfigure(&context, replacement).unwrap();
    routed.collect();
    control.collect();
    assert_eq!(
        renderer_bytes(&control, &context) - renderer_bytes(&routed, &context),
        10 * 6 * 4
    );
}

#[test]
fn route_target_is_excluded_when_replacing_scene() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let budget = AllocationBudget(1_000_000);
    let settings = inventory_settings([8, 8], "route albedo");
    let mut routed = ConfiguredFrameRenderer::new(&context, settings.clone(), budget).unwrap();
    let mut control = ConfiguredFrameRenderer::new(&context, settings.clone(), budget).unwrap();
    routed
        .replace_scene(
            &context,
            settings.clone(),
            crate::compositor::SceneFrameConfiguration {
                budget: budget.into(),
                environment: None,
                route: Some(inventory_route()),
                scene: None,
            },
        )
        .unwrap();
    control
        .replace_scene(
            &context,
            settings,
            crate::compositor::SceneFrameConfiguration {
                budget: budget.into(),
                environment: None,
                route: None,
                scene: None,
            },
        )
        .unwrap();
    routed.collect();
    control.collect();
    assert_eq!(
        renderer_bytes(&control, &context) - renderer_bytes(&routed, &context),
        8 * 8 * 4
    );
}

#[test]
fn unrelated_game_target_remains_counted_with_or_without_route() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let settings = inventory_settings([8, 8], "unrelated target");
    let budget = AllocationBudget(1_000_000);
    let control = ConfiguredFrameRenderer::new(&context, settings.clone(), budget).unwrap();
    let routed = ConfiguredFrameRenderer::new_with_route(
        &context,
        settings,
        budget,
        Some(inventory_route()),
        None,
    )
    .unwrap();
    assert_eq!(
        renderer_bytes(&routed, &context),
        renderer_bytes(&control, &context)
    );
}
