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

const TARGET: &str = "inventory target";
const SMALL: [u32; 2] = [8, 8];
const RESIZED: [u32; 2] = [10, 6];
// The stock frame owns RGBA16F and Depth32F. The game adds one RGBA8 texture.
const STOCK: u64 = 8 * 8 * (8 + 4);
const OLD: u64 = 8 * 8 * 4;
const NEW: u64 = 10 * 6 * 4;

fn target_bytes(context: &GpuContext) -> u64 {
    context
        .submission()
        .census()
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget)
}

fn backing(targets: &super::GameTargets) -> super::TargetBackingId {
    targets.target_backing_id(TARGET).unwrap()
}

fn stock_frame(context: &GpuContext, size: [u32; 2]) -> crate::compositor::FrameRenderer {
    crate::compositor::FrameRenderer::hdr(
        context,
        size,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        1,
        ToneMap::Clamp,
        None,
    )
    .unwrap()
}

fn configured(context: &GpuContext) -> ConfiguredFrameRenderer {
    ConfiguredFrameRenderer::new(
        context,
        inventory_settings(SMALL, TARGET),
        AllocationBudget(1_000_000),
    )
    .unwrap()
}

#[test]
fn direct_game_target_install_reuses_then_replaces_and_releases_backings() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let bytes = || target_bytes(&context);
    let baseline = bytes();
    let mut first = stock_frame(&context, SMALL);
    let mut second = stock_frame(&context, SMALL);
    let mut resized = stock_frame(&context, RESIZED);
    let stock = bytes();
    // Install on separate frames before any configuration can count its inventory.
    let passes = inventory_settings(SMALL, TARGET).game_passes;
    passes.install(&mut first, &context, None).unwrap();
    let old = first.game_targets();
    let id = backing(&old);
    assert_eq!(bytes(), stock + OLD);
    passes
        .install(&mut second, &context, Some(old.store().as_ref()))
        .unwrap();
    let kept = second.game_targets();
    assert!(id.same_backing(&backing(&kept)));
    assert_eq!(kept.created(), 1);
    assert_eq!(bytes(), stock + OLD);
    passes
        .install(&mut resized, &context, Some(kept.store().as_ref()))
        .unwrap();
    let new = resized.game_targets();
    assert!(!id.same_backing(&backing(&new)));
    assert_eq!(new.created(), 2);
    assert_eq!(bytes(), stock + OLD + NEW);

    drop(first);
    drop(second);
    drop(resized);
    assert_eq!(bytes(), baseline + OLD + NEW);
    drop(old);
    assert_eq!(bytes(), baseline + OLD + NEW);
    drop(kept);
    assert_eq!(bytes(), baseline + NEW);
    drop(new);
    assert_eq!(bytes(), baseline);
}

#[test]
fn direct_game_target_install_refusal_preserves_live_backing_and_census() {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    use worldrunner_render_post::PostError;

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let census = context.submission().census();
    let mut live = stock_frame(&context, SMALL);
    let mut candidate = stock_frame(&context, RESIZED);
    let passes = inventory_settings(SMALL, TARGET).game_passes;
    passes.install(&mut live, &context, None).unwrap();
    let prior = live.game_targets();
    let id = backing(&prior);
    let before = census.snapshot();
    let capacity = u64::try_from(before.total()).unwrap() + NEW;
    census.set_capacity(capacity - 1);
    assert_eq!(census.free(), Some(239));
    let result = passes.install(&mut candidate, &context, Some(prior.store().as_ref()));
    assert!(
        matches!(
            &result,
            Err(PostError::Memory(MemoryRefusal {
                class: ResourceClass::RenderTarget,
                bytes: NEW,
                free: 239,
                cause: None,
                ..
            }))
        ),
        "{result:?}"
    );
    assert!(candidate.game.store.is_none());
    assert!(id.same_backing(&backing(&live.game_targets())));
    assert_eq!(live.game_targets().created(), 1);
    assert_eq!(census.snapshot(), before);
    assert_eq!(census.free(), Some(239));

    census.set_capacity(capacity);
    assert_eq!(census.free(), Some(NEW));
    passes
        .install(&mut candidate, &context, Some(prior.store().as_ref()))
        .unwrap();
    assert!(!id.same_backing(&backing(&candidate.game_targets())));
    assert!(id.same_backing(&backing(&live.game_targets())));
    assert_eq!(
        target_bytes(&context),
        before.get(ResourceClass::RenderTarget) + NEW
    );
    assert_eq!(census.free(), Some(0));
}

#[test]
fn configured_game_target_stays_counted_until_the_last_store_drops() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let baseline = target_bytes(&context);
    let renderer = configured(&context);
    let targets = renderer.game_targets();
    assert_eq!(target_bytes(&context), baseline + STOCK + OLD);
    drop(renderer);
    assert_eq!(target_bytes(&context), baseline + OLD);
    drop(targets);
    assert_eq!(target_bytes(&context), baseline);
}

#[test]
fn kept_game_target_replacement_fits_with_only_stock_gpu_inventory_free() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let census = context.submission().census();
    let mut renderer = configured(&context);
    let id = backing(&renderer.game_targets());
    let before = census.snapshot();
    census.set_capacity(u64::try_from(before.total()).unwrap() + STOCK);
    assert_eq!(census.free(), Some(STOCK));
    let mut next = renderer.configuration().clone();
    next.clear_color = wgpu::Color::WHITE;
    renderer.reconfigure(&context, next).unwrap();
    renderer.collect();
    assert_eq!(renderer.generation(), 1);
    assert!(id.same_backing(&backing(&renderer.game_targets())));
    assert_eq!(renderer.game_targets().created(), 1);
    assert_eq!(target_bytes(&context), STOCK + OLD);
    assert_eq!(census.free(), Some(STOCK));
}

#[test]
fn game_target_resize_refusal_preserves_generation_and_exact_fit_retries() {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let census = context.submission().census();
    let mut renderer = configured(&context);
    let id = backing(&renderer.game_targets());
    let before = census.snapshot();
    let next = inventory_settings(RESIZED, TARGET);
    let bytes = next
        .allocations()
        .gpu_bytes(&context.device().limits())
        .unwrap();
    assert_eq!(bytes, 10 * 6 * (8 + 4) + NEW);
    let capacity = u64::try_from(before.total()).unwrap() + bytes;
    census.set_capacity(capacity - 1);
    assert_eq!(census.free(), Some(959));
    assert_eq!(
        renderer.reconfigure(&context, next.clone()),
        Err(ConfigurationError::Memory(MemoryRefusal {
            owner: "renderer generation".into(),
            class: ResourceClass::RenderTarget,
            bytes,
            free: 959,
            cause: None,
        }))
    );
    assert_eq!(renderer.generation(), 0);
    assert_eq!(renderer.configuration().frame.size, SMALL);
    assert!(id.same_backing(&backing(&renderer.game_targets())));
    assert_eq!(renderer.game_targets().created(), 1);
    assert_eq!(census.snapshot(), before);
    assert_eq!(census.free(), Some(959));

    census.set_capacity(capacity);
    assert_eq!(census.free(), Some(bytes));
    renderer.reconfigure(&context, next).unwrap();
    renderer.collect();
    assert_eq!(renderer.generation(), 1);
    assert_eq!(renderer.configuration().frame.size, RESIZED);
    assert!(!id.same_backing(&backing(&renderer.game_targets())));
    assert_eq!(renderer.game_targets().created(), 2);
    assert_eq!(target_bytes(&context), bytes);
    assert_eq!(census.free(), Some(STOCK + OLD));
}

fn scene_configuration(budget: u64) -> crate::compositor::SceneFrameConfiguration {
    crate::compositor::SceneFrameConfiguration {
        budget: AllocationBudget(budget).into(),
        environment: None,
        route: None,
        scene: None,
    }
}

fn retained_scene_budget(context: &GpuContext) {
    let census = context.submission().census();
    let baseline = census.snapshot();
    let settings = inventory_settings(SMALL, TARGET);
    let mut renderer =
        ConfiguredFrameRenderer::new(context, settings.clone(), AllocationBudget(1_792)).unwrap();
    let id = backing(&renderer.game_targets());
    let before = census.snapshot();
    let mut next = settings;
    next.clear_color = wgpu::Color::WHITE;
    renderer.reconfigure(context, next).unwrap();
    renderer.collect();
    assert_eq!(renderer.generation(), 1);
    assert!(id.same_backing(&backing(&renderer.game_targets())));
    assert_eq!(renderer.game_targets().created(), 1);
    assert_eq!(renderer_bytes(&renderer, context), STOCK + OLD);
    assert_eq!(census.snapshot(), before);
    drop(renderer);
    assert_eq!(census.snapshot(), baseline);
}

fn fresh_scene_device_boundary(context: &GpuContext) {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};

    let census = context.submission().census();
    let baseline = census.snapshot();
    let budget = 1_000_000;
    let settings = inventory_settings(SMALL, TARGET);
    let mut renderer =
        ConfiguredFrameRenderer::new(context, settings.clone(), AllocationBudget(budget)).unwrap();
    let id = backing(&renderer.game_targets());
    let before = census.snapshot();
    let held = u64::try_from(before.total()).unwrap();
    let bytes = STOCK + OLD;
    assert_eq!(renderer.game_targets().created(), 1);
    // Each scene starts its own lineage at serial zero, even with identical declarations.
    for free in [STOCK, bytes - 1] {
        census.set_capacity(held + free);
        assert_eq!(census.free(), Some(free));
        assert_eq!(
            renderer.replace_scene(context, settings.clone(), scene_configuration(budget)),
            Err(ConfigurationError::Memory(MemoryRefusal {
                owner: "renderer generation".into(),
                class: ResourceClass::RenderTarget,
                bytes,
                free,
                cause: None,
            }))
        );
        assert_eq!(renderer.generation(), 0);
        assert_eq!(renderer.configuration().frame.size, SMALL);
        assert!(id.same_backing(&backing(&renderer.game_targets())));
        assert_eq!(renderer.game_targets().created(), 1);
        assert_eq!(census.snapshot(), before);
        assert_eq!(census.free(), Some(free));
    }
    census.set_capacity(held + bytes);
    assert_eq!(census.free(), Some(bytes));
    renderer
        .replace_scene(context, settings, scene_configuration(budget))
        .unwrap();
    renderer.collect();
    assert_eq!(renderer.generation(), 1);
    assert!(!id.same_backing(&backing(&renderer.game_targets())));
    assert_eq!(renderer.game_targets().created(), 1);
    assert_eq!(renderer_bytes(&renderer, context), bytes);
    assert_eq!(
        target_bytes(context),
        before.get(ResourceClass::RenderTarget)
    );
    assert_eq!(census.free(), Some(bytes));
    drop(renderer);
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(2 * bytes));
}

fn assert_fresh_scene_fits(
    context: &GpuContext,
    renderer: &mut ConfiguredFrameRenderer,
    id: &super::TargetBackingId,
    size: [u32; 2],
    peak: u64,
) {
    let census = context.submission().census();
    let before = target_bytes(context);
    let free = census.free().unwrap();
    renderer
        .replace_scene(
            context,
            inventory_settings(size, TARGET),
            scene_configuration(peak),
        )
        .unwrap();
    renderer.collect();
    assert_eq!(renderer.generation(), 1);
    assert_eq!(renderer.configuration().frame.size, size);
    assert!(!id.same_backing(&backing(&renderer.game_targets())));
    assert_eq!(renderer.game_targets().created(), 1);
    let next = peak - (STOCK + OLD);
    assert_eq!(renderer_bytes(renderer, context), next);
    assert_eq!(target_bytes(context), before - (STOCK + OLD) + next);
    assert_eq!(census.free(), Some(free + STOCK + OLD - next));
}

fn fresh_scene_budget_boundaries(context: &GpuContext) {
    let census = context.submission().census();
    let baseline = census.snapshot();
    let mut same = configured(context);
    let mut changed = configured(context);
    let same_id = backing(&same.game_targets());
    let changed_id = backing(&changed.game_targets());
    let before = census.snapshot();
    let free = census.free().unwrap();
    assert!(free >= 2_048);

    // Capture both results before asserting: serial zero collides in both new scenes.
    let equal_size = same.replace_scene(
        context,
        inventory_settings(SMALL, TARGET),
        scene_configuration(2_047),
    );
    let after_equal = (census.snapshot(), census.free());
    let resized = changed.replace_scene(
        context,
        inventory_settings(RESIZED, TARGET),
        scene_configuration(1_983),
    );
    assert_eq!(
        (equal_size, resized),
        (
            Err(ConfigurationError::Budget {
                required: 2_048,
                budget: 2_047,
            }),
            Err(ConfigurationError::Budget {
                required: 1_984,
                budget: 1_983,
            }),
        )
    );
    assert_eq!(after_equal.0, before);
    assert_eq!(after_equal.1, Some(free));
    for (renderer, id) in [(&same, &same_id), (&changed, &changed_id)] {
        assert_eq!(renderer.generation(), 0);
        assert_eq!(renderer.configuration().frame.size, SMALL);
        assert!(id.same_backing(&backing(&renderer.game_targets())));
        assert_eq!(renderer.game_targets().created(), 1);
        assert_eq!(renderer_bytes(renderer, context), STOCK + OLD);
    }
    assert_eq!(census.snapshot(), before);
    assert_eq!(census.free(), Some(free));
    assert_fresh_scene_fits(context, &mut same, &same_id, SMALL, 2_048);
    assert_fresh_scene_fits(context, &mut changed, &changed_id, RESIZED, 1_984);
    drop(same);
    drop(changed);
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(free + 2 * (STOCK + OLD)));
}

#[test]
fn fresh_scene_with_the_same_target_serial_needs_the_full_generation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let census = context.submission().census();
    census.set_capacity(8_192);
    retained_scene_budget(&context);
    fresh_scene_device_boundary(&context);
    census.set_capacity(8_192);
    fresh_scene_budget_boundaries(&context);
}
