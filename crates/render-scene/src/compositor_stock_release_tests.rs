//! What a configured renderer counts for the stock surfaces a game replaces. The census holds the
//! renderer's allocations under the render-target class, so these read that class beside the
//! renderer that holds them.
use super::*;
use crate::device::GpuContext;
use std::sync::Arc;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_plan::{SceneSsr, SceneWaterBody, SceneWaterSettings, SceneWaterSurface};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, FrameState,
    GameFeatureId, GamePassId, PassDeclaration, PlanningViews, PrepareContext, PreparedFeature,
    ToneMap,
};

const STOCK_RELEASE_READER: GamePassId = GamePassId {
    feature: GameFeatureId::new("stock_release"),
    pass: "stock-release-reader",
    index: 0,
};

#[path = "compositor_water_release_tests.rs"]
mod water_release;

const NO_READS: SnapshotReads = SnapshotReads::NONE;

fn water_body() -> SceneWaterBody {
    SceneWaterBody {
        material: SceneWaterSettings::STOCK,
        surface: SceneWaterSurface::Rectangle,
        flow_millimeters_per_second: [0; 2],
        height_millimeters: 0,
        east_min_millimeters: -30_000,
        north_min_millimeters: -9_500,
        east_extent_millimeters: 60_000,
        north_extent_millimeters: 18_000,
        color_micro: [50_000, 200_000, 250_000],
        absorption_micro: [300_000, 100_000, 50_000],
        roughness_micro: 200_000,
    }
}

/// A game that reads the snapshots it is given from one pass after the transparent passes and
/// draws nothing.
struct Reader {
    reads: SnapshotReads,
    capture_reads: Option<SnapshotReads>,
    capture_error: Option<&'static str>,
    replaces: StockReplacement,
    prefix: bool,
    capture_slot: Option<usize>,
}

struct ReaderFeature(SnapshotReads, GameTargets);

struct Idle;

impl GameFeatureFactory for Reader {
    fn name(&self) -> &'static str {
        "stock release reader"
    }

    fn snapshot_reads(&self) -> SnapshotReads {
        self.reads
    }

    fn capture_snapshot_reads(&self, slot: usize) -> Result<SnapshotReads, FrameError> {
        match self.capture_error {
            Some(reason) => Err(FrameError::FeaturePreparation {
                feature: self.name(),
                reason: reason.into(),
            }),
            None => Ok(
                if self.capture_slot.is_some_and(|selected| selected != slot) {
                    SnapshotReads::NONE
                } else {
                    self.capture_reads.unwrap_or(self.reads)
                },
            ),
        }
    }

    fn replaces_stock(&self) -> StockReplacement {
        self.replaces
    }

    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(self.prefix.then(|| {
            Box::new(ReaderFeature(self.reads, context.targets.clone())) as Box<dyn FrameFeature>
        }))
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(ReaderFeature(self.reads, context.targets.clone())))
    }
}

impl FrameFeature for ReaderFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let spec = GamePassSpec::new(STOCK_RELEASE_READER)
            .at(FrameState::OverTransparency)
            .writing([ColorOutput::Frame])
            .reading_snapshots(self.0);
        Ok(FeatureDeclaration {
            passes: vec![self.1.plan_pass(&spec, passes, views)?],
            effects: Vec::new(),
        })
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Idle))
    }
}

impl PreparedFeature for Idle {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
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

/// The game of a configuration: a reader when it reads snapshots, a declaration when it only
/// replaces, and no game otherwise.
fn game(replaces: StockReplacement, reads: SnapshotReads) -> GamePasses {
    if reads.any() {
        GamePasses::new().with(Arc::new(Reader {
            reads,
            capture_reads: None,
            capture_error: None,
            replaces,
            prefix: false,
            capture_slot: None,
        }))
    } else if replaces != StockReplacement::NONE {
        declaring_stock(replaces)
    } else {
        GamePasses::new()
    }
}

/// A 5 x 3 configuration with the screen-space occlusion that reflections need, and water when
/// `water` is set and reflections when `reflections` is set.
fn configuration(
    replaces: StockReplacement,
    reads: SnapshotReads,
    water: bool,
    reflections: bool,
) -> RendererConfiguration {
    let mut configuration =
        RendererConfiguration::new([5, 3], wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    configuration.ssao = Some(crate::ssr::neutral_ao());
    if water {
        configuration.water = vec![water_body()];
    }
    if reflections {
        configuration.ssr = Some(SceneSsr::default());
    }
    configuration.game_passes = game(replaces, reads);
    configuration
}

/// The render-target bytes a configured renderer adds to the census while it lives.
fn render_target_bytes(context: &GpuContext, configuration: RendererConfiguration) -> u64 {
    let census = context.submission().census().clone();
    let before = census.snapshot().get(ResourceClass::RenderTarget);
    let renderer =
        ConfiguredFrameRenderer::new(context, configuration, AllocationBudget(u64::MAX)).unwrap();
    let bytes = census.snapshot().get(ResourceClass::RenderTarget) - before;
    drop(renderer);
    bytes
}
#[test]
fn a_replaced_water_counts_no_stock_water_resources_or_unread_snapshots() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let stock = render_target_bytes(
        &context,
        configuration(StockReplacement::NONE, NO_READS, true, false),
    );
    let replaced = render_target_bytes(
        &context,
        configuration(StockReplacement::WATER, NO_READS, true, false),
    );
    let receivers = 9 * 15 * 8;
    let depths = 6 * 15 * 4;
    let body_vertices = 6 * 12;
    let body_uniforms = 3 * crate::water::UNIFORM_BYTES;
    let body_staging = 3 * crate::water::STAGING_BYTES;
    assert_eq!(
        stock - replaced,
        receivers + depths + body_vertices + body_uniforms + body_staging
    );
}
#[test]
fn a_replaced_water_keeps_the_depth_snapshot_a_game_reads_and_no_other() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let unread = render_target_bytes(
        &context,
        configuration(StockReplacement::WATER, NO_READS, true, false),
    );
    let device_depth = SnapshotReads {
        device_depth: true,
        ..SnapshotReads::NONE
    };
    let read = render_target_bytes(
        &context,
        configuration(StockReplacement::WATER, device_depth, true, false),
    );
    // The device depth pass also writes the linear depth, and no post-water depth is read.
    let linear_and_device = 3 * 15 * 4 + 3 * 15 * 4;
    assert_eq!(read - unread, linear_and_device);
}
#[test]
fn a_replaced_reflection_counts_no_stock_reflection_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let plain = render_target_bytes(
        &context,
        configuration(StockReplacement::NONE, NO_READS, false, false),
    );
    let replaced = render_target_bytes(
        &context,
        configuration(StockReplacement::REFLECTIONS, NO_READS, false, true),
    );
    assert_eq!(replaced, plain);
}

/// Which depth snapshots every frame slot of a configured renderer holds once it is built:
/// `[linear, post-water]`.
fn configured_depths(context: &GpuContext, configuration: RendererConfiguration) -> [bool; 2] {
    let mut renderer =
        ConfiguredFrameRenderer::new(context, configuration, AllocationBudget(u64::MAX)).unwrap();
    let banks = renderer
        .renderer_mut()
        .snapshots
        .as_ref()
        .expect("snapshot banks");
    let all = |held: fn(&crate::water::snapshots::Snapshots) -> bool| banks.iter().all(held);
    [
        all(|bank| bank.linear_depth.is_some()),
        all(|bank| bank.post_water_depth.is_some()),
    ]
}

/// A configured renderer allocates every depth snapshot its frames write when it is built. A
/// frame that allocated one itself would write a resource that a capture begun before it does
/// not own.
#[test]
fn a_replaced_water_allocates_the_depths_its_frames_write_when_configured() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut ui_depth = configuration(StockReplacement::WATER, NO_READS, true, false);
    ui_depth.ui_depth = true;
    assert!(
        configured_depths(&context, ui_depth)[1],
        "the overlay's post-water depth"
    );
    let linear = SnapshotReads {
        linear_depth: true,
        ..SnapshotReads::NONE
    };
    assert_eq!(
        configured_depths(
            &context,
            configuration(StockReplacement::WATER, linear, true, false)
        ),
        [true, false],
        "the linear depth a game reads, and no post-water depth nobody reads"
    );
}
#[test]
fn raw_ssr_capture_lists_only_the_depths_its_stock_passes_write() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut renderer = ConfiguredFrameRenderer::new(
        &context,
        configuration(StockReplacement::NONE, NO_READS, false, true),
        AllocationBudget(u64::MAX),
    )
    .unwrap();
    let frame = renderer.renderer_mut();
    let effects = frame.capture_effect_keys(context.device()).unwrap();
    let textures = {
        let banks = frame.snapshots.as_ref().unwrap();
        let bank = &banks[frame.frame_slot];
        [
            bank.color.clone(),
            bank.linear_depth.as_ref().unwrap().texture.clone(),
            bank.post_water_depth.as_ref().unwrap().texture.clone(),
        ]
    };
    let texture_refs = textures.iter().collect::<Vec<_>>();
    let expected = frame.capture_texture_keys(&texture_refs).unwrap();
    assert_eq!(expected.len(), 3);
    for key in expected {
        assert_eq!(effects.iter().filter(|write| **write == key).count(), 1);
    }
}
#[test]
fn fixed_reader_capture_uses_only_its_declared_depth_products() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let reads = SnapshotReads {
        device_depth: true,
        ..SnapshotReads::NONE
    };
    let mut renderer = ConfiguredFrameRenderer::new(
        &context,
        configuration(StockReplacement::WATER, reads, true, false),
        AllocationBudget(u64::MAX),
    )
    .unwrap();
    let frame = renderer.renderer_mut();
    let effects = frame.capture_effect_keys(context.device()).unwrap();
    let textures = {
        let bank = &frame.snapshots.as_ref().unwrap()[frame.frame_slot];
        let mut textures = vec![bank.color.clone()];
        textures.extend(
            bank.linear_depth
                .as_ref()
                .map(|target| target.texture.clone()),
        );
        textures.extend(
            bank.post_water_depth
                .as_ref()
                .map(|target| target.texture.clone()),
        );
        textures.extend(bank.before_alpha.clone());
        textures.extend(
            bank.device_depth
                .as_ref()
                .map(|depth| depth.texture.clone()),
        );
        textures.extend(
            bank.final_device_depth
                .as_ref()
                .map(|depth| depth.texture.clone()),
        );
        textures
    };
    let keys = frame
        .capture_texture_keys(&textures.iter().collect::<Vec<_>>())
        .unwrap();
    assert_eq!(keys.len(), textures.len());
    for (index, key) in keys.into_iter().enumerate() {
        let count = effects.iter().filter(|write| **write == key).count();
        assert_eq!(count, usize::from(index == 1 || index == 2));
    }
}
#[test]
fn conditional_capture_uses_the_slot_read_selection() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let reserved = SnapshotReads {
        color: true,
        ..SnapshotReads::NONE
    };
    let mut settings = configuration(StockReplacement::NONE, NO_READS, false, false);
    settings.game_passes = GamePasses::new().with(Arc::new(Reader {
        reads: reserved,
        capture_reads: Some(SnapshotReads::NONE),
        capture_error: None,
        replaces: StockReplacement::NONE,
        prefix: false,
        capture_slot: None,
    }));
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX)).unwrap();
    let frame = renderer.renderer_mut();
    let effects = frame.capture_effect_keys(context.device()).unwrap();
    let color = frame.snapshots.as_ref().unwrap()[frame.frame_slot]
        .color
        .clone();
    let key = frame.capture_texture_keys(&[&color]).unwrap()[0];
    assert_eq!(effects.iter().filter(|write| **write == key).count(), 0);
}
#[test]
fn capture_snapshot_reads_defaults_to_the_generation_reservation() {
    let reserved = SnapshotReads {
        color: true,
        ..SnapshotReads::NONE
    };
    let reader = Reader {
        reads: reserved,
        capture_reads: None,
        capture_error: None,
        replaces: StockReplacement::NONE,
        prefix: false,
        capture_slot: None,
    };
    assert_eq!(reader.capture_snapshot_reads(2).unwrap(), reserved);
}
#[test]
fn conditional_capture_lists_selected_colour_once() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let selected = SnapshotReads {
        color: true,
        ..SnapshotReads::NONE
    };
    let mut settings = configuration(StockReplacement::NONE, NO_READS, false, false);
    settings.game_passes = GamePasses::new().with(Arc::new(Reader {
        reads: SnapshotReads::ALL,
        capture_reads: Some(selected),
        capture_error: None,
        replaces: StockReplacement::NONE,
        prefix: false,
        capture_slot: None,
    }));
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX)).unwrap();
    let frame = renderer.renderer_mut();
    let effects = frame.capture_effect_keys(context.device()).unwrap();
    let color = frame.snapshots.as_ref().unwrap()[frame.frame_slot]
        .color
        .clone();
    let key = frame.capture_texture_keys(&[&color]).unwrap()[0];
    assert_eq!(effects.iter().filter(|write| **write == key).count(), 1);
}

#[test]
fn conditional_capture_rejects_reads_beyond_reservation_before_capture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut settings = configuration(StockReplacement::NONE, NO_READS, false, false);
    settings.game_passes = GamePasses::new().with(Arc::new(Reader {
        reads: SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        },
        capture_reads: Some(SnapshotReads::ALL),
        capture_error: None,
        replaces: StockReplacement::NONE,
        prefix: false,
        capture_slot: None,
    }));
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX)).unwrap();
    let frame = renderer.renderer_mut();
    let before = frame
        .snapshots
        .as_ref()
        .unwrap()
        .iter()
        .map(|bank| bank.linear_depth.is_some())
        .collect::<Vec<_>>();
    let error = frame
        .capture_effect_keys(context.device())
        .unwrap_err()
        .to_string();
    assert!(error.contains("stock release reader"));
    assert!(error.contains("slot 0"));
    assert_eq!(error.matches("SnapshotReads").count(), 2);
    assert_eq!(
        frame
            .snapshots
            .as_ref()
            .unwrap()
            .iter()
            .map(|bank| bank.linear_depth.is_some())
            .collect::<Vec<_>>(),
        before
    );
}

#[test]
fn conditional_capture_propagates_hook_error_unchanged() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut settings = configuration(StockReplacement::NONE, NO_READS, false, false);
    settings.game_passes = GamePasses::new().with(Arc::new(Reader {
        reads: NO_READS,
        capture_reads: None,
        capture_error: Some("selector refused this slot"),
        replaces: StockReplacement::NONE,
        prefix: false,
        capture_slot: None,
    }));
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX)).unwrap();
    let error = renderer
        .renderer_mut()
        .capture_effect_keys(context.device())
        .unwrap_err();
    assert!(
        matches!(error, FrameError::FeaturePreparation { feature: "stock release reader", reason } if reason == "selector refused this slot")
    );
}

#[test]
fn prefixed_factory_error_names_ordinary_feature_index() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut settings = configuration(StockReplacement::NONE, NO_READS, false, false);
    settings.game_passes = GamePasses::new().with(Arc::new(Reader {
        reads: SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        },
        capture_reads: Some(SnapshotReads::ALL),
        capture_error: None,
        replaces: StockReplacement::NONE,
        prefix: true,
        capture_slot: None,
    }));
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX)).unwrap();
    let error = renderer
        .renderer_mut()
        .capture_effect_keys(context.device())
        .unwrap_err()
        .to_string();
    assert!(error.contains("feature 1"), "{error}");
}

#[test]
fn conditional_capture_selects_reads_per_frame_slot() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let selected = SnapshotReads {
        color: true,
        ..SnapshotReads::NONE
    };
    let mut settings = configuration(StockReplacement::NONE, NO_READS, false, false);
    settings.game_passes = GamePasses::new().with(Arc::new(Reader {
        reads: SnapshotReads::ALL,
        capture_reads: Some(selected),
        capture_error: None,
        replaces: StockReplacement::NONE,
        prefix: false,
        capture_slot: Some(1),
    }));
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX)).unwrap();
    let frame = renderer.renderer_mut();
    for (slot, count) in [(0, 0), (1, 1)] {
        frame.select_frame_slot(slot);
        let effects = frame.capture_effect_keys(context.device()).unwrap();
        let color = frame.snapshots.as_ref().unwrap()[slot].color.clone();
        let key = frame.capture_texture_keys(&[&color]).unwrap()[0];
        assert_eq!(effects.iter().filter(|write| **write == key).count(), count);
    }
}

struct CountingReader(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl GameFeatureFactory for CountingReader {
    fn name(&self) -> &'static str {
        "counting snapshot reader"
    }

    fn snapshot_reads(&self) -> SnapshotReads {
        SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        }
    }

    fn capture_snapshot_reads(&self, _: usize) -> Result<SnapshotReads, FrameError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self.snapshot_reads())
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(ReaderFeature(
            self.snapshot_reads(),
            context.targets.clone(),
        )))
    }
}

#[test]
fn scene_capture_calls_each_factory_hook_once() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let scene =
        crate::draw::SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut settings = configuration(StockReplacement::NONE, NO_READS, false, false);
    settings.game_passes = GamePasses::new().with(Arc::new(CountingReader(calls.clone())));
    let mut configured =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX)).unwrap();
    configured
        .renderer_mut()
        .prepare_scene_inputs(context.device(), &scene)
        .unwrap();
    let capture = configured
        .renderer_mut()
        .scene_capture(context.device(), &scene, &[])
        .unwrap();
    assert!(!capture.keys().is_empty());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn snapshot_c_color_only_generation_keeps_no_depth_in_its_configured_banks() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let color_settings = configuration(
        StockReplacement::NONE,
        SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        },
        false,
        false,
    );
    let dry_settings = configuration(StockReplacement::NONE, NO_READS, false, false);
    let limits = context.device().limits();
    let color_bytes = color_settings.allocations().validate(&limits).unwrap();
    let dry_bytes = dry_settings.allocations().validate(&limits).unwrap();
    assert_eq!(color_bytes - dry_bytes, 3 * (15 * 8 + 304 + 192));
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, color_settings, AllocationBudget(u64::MAX)).unwrap();
    let banks = renderer
        .renderer_mut()
        .snapshots
        .as_ref()
        .expect("a colour reader reserves banks");
    for (slot, bank) in banks.iter().enumerate() {
        assert!(
            bank.linear_depth.is_none(),
            "slot {slot} retained linear depth"
        );
        assert!(
            bank.post_water_depth.is_none(),
            "slot {slot} retained post-water depth"
        );
    }
}

#[test]
fn snapshot_c_replaced_water_post_water_reader_has_its_depth_before_capture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut renderer = ConfiguredFrameRenderer::new(
        &context,
        configuration(
            StockReplacement::WATER,
            SnapshotReads {
                post_water_depth: crate::compositor::PostWaterDepth::Linear,
                ..SnapshotReads::NONE
            },
            true,
            false,
        ),
        AllocationBudget(u64::MAX),
    )
    .unwrap();
    let banks = renderer
        .renderer_mut()
        .snapshots
        .as_ref()
        .expect("reserved banks");
    for (slot, bank) in banks.iter().enumerate() {
        assert!(
            bank.linear_depth.is_none(),
            "slot {slot} reserved opaque depth"
        );
        assert!(
            bank.post_water_depth.is_some(),
            "slot {slot} lacks post-water depth"
        );
    }
}

fn held_depths(bank: &crate::water::snapshots::Snapshots) -> [bool; 5] {
    [
        bank.linear_depth.is_some(),
        bank.post_water_depth.is_some(),
        bank.before_alpha.is_some(),
        bank.device_depth.is_some(),
        bank.final_device_depth.is_some(),
    ]
}

fn depth_source_rows() -> Vec<(RendererConfiguration, [bool; 5])> {
    let mut alpha = configuration(StockReplacement::NONE, NO_READS, false, true);
    alpha.mesh_alpha = true;
    let mut ui = configuration(StockReplacement::WATER, NO_READS, true, false);
    ui.ui_depth = true;
    vec![
        (
            configuration(StockReplacement::NONE, NO_READS, true, false),
            [true, true, false, false, false],
        ),
        (
            configuration(StockReplacement::NONE, NO_READS, false, true),
            [true, true, false, false, false],
        ),
        (alpha, [true, true, true, false, false]),
        (ui, [false, true, false, false, false]),
        (
            configuration(
                StockReplacement::WATER,
                SnapshotReads {
                    linear_depth: true,
                    ..NO_READS
                },
                true,
                false,
            ),
            [true, false, false, false, false],
        ),
        (
            configuration(
                StockReplacement::WATER,
                SnapshotReads {
                    device_depth: true,
                    ..NO_READS
                },
                true,
                false,
            ),
            [true, false, false, true, false],
        ),
        (
            configuration(
                StockReplacement::WATER,
                SnapshotReads {
                    post_water_depth: crate::compositor::PostWaterDepth::Linear,
                    ..NO_READS
                },
                true,
                false,
            ),
            [false, true, false, false, false],
        ),
    ]
}

#[test]
fn snapshot_c_each_depth_source_reserves_its_products_in_all_slots() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    for (settings, expected) in depth_source_rows() {
        let mut renderer =
            ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(u64::MAX)).unwrap();
        let banks = renderer
            .renderer_mut()
            .snapshots
            .as_ref()
            .expect("reserved banks");
        for (slot, bank) in banks.iter().enumerate() {
            assert_eq!(held_depths(bank), expected, "slot {slot}");
        }
    }
}

#[test]
fn snapshot_c_resize_keeps_slot_products_and_rebuilds_their_extent() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut frame = FrameRenderer::new(context.device());
    let config = frame.targets().config();
    let mut banks =
        std::array::from_fn(|_| crate::water::snapshots::Snapshots::new(context.device(), config));
    crate::water::planning::SnapshotRequest {
        depths: crate::water::planning::DepthWrites {
            before_alpha: true,
            ..Default::default()
        },
        ..Default::default()
    }
    .ensure_depths(&mut banks[0], context.device(), config);
    crate::water::planning::SnapshotRequest {
        depths: crate::water::planning::DepthWrites {
            linear: true,
            post_water: true,
            ..Default::default()
        },
        device: crate::water::planning::DeviceCopies {
            opaque: true,
            post_water: true,
        },
        ..Default::default()
    }
    .ensure_depths(&mut banks[1], context.device(), config);
    banks[2].ensure_depths(context.device(), config, false, true);
    frame.snapshots = Some(banks);
    frame.snapshot_ready.write()[0].depths.linear = true;
    assert!(frame.resize(context.device(), [7, 4]).unwrap());
    let banks = frame.snapshots.as_ref().expect("resized banks");
    let held = |bank: &crate::water::snapshots::Snapshots| {
        [
            bank.linear_depth.is_some(),
            bank.post_water_depth.is_some(),
            bank.before_alpha.is_some(),
            bank.device_depth.is_some(),
            bank.final_device_depth.is_some(),
        ]
    };
    assert_eq!(held(&banks[0]), [false, false, true, false, false]);
    assert_eq!(held(&banks[1]), [true, true, false, true, true]);
    assert_eq!(held(&banks[2]), [false, true, false, false, false]);
    let before_alpha_size = banks[0].before_alpha.as_ref().unwrap().size();
    assert_eq!([before_alpha_size.width, before_alpha_size.height], [7, 4]);
    let device_size = banks[1].device_depth.as_ref().unwrap().texture.size();
    assert_eq!([device_size.width, device_size.height], [7, 4]);
    assert_eq!(
        frame.snapshot_ready.read()[0],
        crate::water::planning::SnapshotRequest::default()
    );
}

#[test]
fn snapshot_c_raw_renderer_slots_keep_only_their_own_reads() {
    use crate::water::planning::{DepthWrites, DeviceCopies, SnapshotRequest};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut frame = FrameRenderer::new(context.device());
    assert!(frame.snapshots.is_none());
    let linear = DepthWrites {
        linear: true,
        ..Default::default()
    };
    let requests = [
        SnapshotRequest {
            depths: DepthWrites {
                before_alpha: true,
                ..Default::default()
            },
            ..Default::default()
        },
        SnapshotRequest {
            depths: linear,
            ..Default::default()
        },
        SnapshotRequest {
            depths: linear,
            device: DeviceCopies {
                opaque: true,
                ..Default::default()
            },
            ..Default::default()
        },
    ];
    let held = [
        [false, false, true, false, false],
        [true, false, false, false, false],
        [true, false, false, true, false],
    ];
    for (slot, request) in requests.into_iter().enumerate() {
        frame.select_frame_slot(slot);
        frame
            .capture_effect_keys_for_suffix(context.device(), request)
            .unwrap();
        let banks = frame.snapshots.as_ref().unwrap();
        for (index, bank) in banks.iter().enumerate() {
            let expected = if index <= slot {
                held[index]
            } else {
                [false; 5]
            };
            assert_eq!(
                held_depths(bank),
                expected,
                "bank {index} after slot {slot}"
            );
        }
    }
}

#[test]
fn snapshot_c_water_install_preserves_ui_alpha_and_device_products_per_slot() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut frame = FrameRenderer::new(context.device());
    let config = frame.targets().config();
    let mut banks =
        std::array::from_fn(|_| crate::water::snapshots::Snapshots::new(context.device(), config));
    crate::water::planning::SnapshotRequest {
        depths: crate::water::planning::DepthWrites {
            post_water: true,
            ..Default::default()
        },
        ..Default::default()
    }
    .ensure_depths(&mut banks[0], context.device(), config);
    crate::water::planning::SnapshotRequest {
        depths: crate::water::planning::DepthWrites {
            before_alpha: true,
            ..Default::default()
        },
        ..Default::default()
    }
    .ensure_depths(&mut banks[1], context.device(), config);
    crate::water::planning::SnapshotRequest {
        device: crate::water::planning::DeviceCopies {
            opaque: true,
            post_water: true,
        },
        ..Default::default()
    }
    .ensure_depths(&mut banks[2], context.device(), config);
    frame.snapshots = Some(banks);
    frame
        .install_water_bodies(context.device(), context.submission(), vec![water_body()])
        .unwrap();
    let banks = frame.snapshots.as_ref().unwrap();
    assert_eq!(held_depths(&banks[0]), [true, true, false, false, false]);
    assert_eq!(held_depths(&banks[1]), [true, true, true, false, false]);
    assert_eq!(held_depths(&banks[2]), [true, true, false, true, true]);
}
