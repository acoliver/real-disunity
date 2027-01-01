use super::*;
use crate::{
    CameraPose, SceneView, Viewport,
    draw::SceneGpu,
    frame::FrameUniform,
    renderer::{ScenePipelineOptions, ScenePipelines},
};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{
    AttachmentLoad, DrawContext, FeatureDeclaration, FrameFeature, FrameState, GameFeatureId,
    GamePassId, PassDeclaration, PrepareContext, PreparedFeature, ResourceRef, ToneMap,
};

struct Idle;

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

struct Fixture {
    context: crate::device::GpuContext,
    renderer: ConfiguredFrameRenderer,
    scene: SceneGpu,
    uniform: FrameUniform,
}

struct SnapshotFactory {
    capture_reads: SnapshotReads,
}

impl GameFeatureFactory for SnapshotFactory {
    fn name(&self) -> &'static str {
        "snapshot exact factory"
    }

    fn snapshot_reads(&self) -> SnapshotReads {
        SnapshotReads::ALL
    }

    fn capture_snapshot_reads(&self, _: usize) -> Result<SnapshotReads, FrameError> {
        Ok(self.capture_reads)
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(EmptyFactoryFeature(
            SnapshotReads {
                color: true,
                ..SnapshotReads::NONE
            },
            context.targets.clone(),
        )))
    }
}

struct EmptyFactoryFeature(SnapshotReads, GameTargets);

impl FrameFeature for EmptyFactoryFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut worldrunner_render_post::PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let spec = GamePassSpec::new(SNAPSHOT_READER)
            .at(FrameState::OverTransparency)
            .writing([ColorOutput::Frame])
            .reading_snapshots(self.0);
        Ok(FeatureDeclaration {
            passes: vec![self.1.plan_pass(&spec, passes, views)?],
            effects: Vec::new(),
        })
    }

    fn build(
        &self,
        _: &worldrunner_render_post::BuildContext<'_>,
    ) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Idle))
    }
}

const FEATURE: GameFeatureId = GameFeatureId::new("snapshot_exact");
const SNAPSHOT_READER: GamePassId = GamePassId {
    feature: FEATURE,
    pass: "snapshot-reader",
    index: 0,
};

fn fixture() -> Fixture {
    fixture_with(GamePasses::new())
}

fn factory_fixture(reads: SnapshotReads) -> Fixture {
    fixture_with(GamePasses::new().with(std::sync::Arc::new(SnapshotFactory {
        capture_reads: reads,
    })))
}

fn fixture_with(game_passes: GamePasses) -> Fixture {
    let context = pollster::block_on(crate::device::GpuContext::request_for_test()).unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let scene = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
    let view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -10_000, 1_700],
            target_millimeters: [0, 0, 1_700],
        },
        worldrunner_render_plan::SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        Viewport {
            width: 4,
            height: 4,
        },
    )
    .unwrap();
    let uniform = FrameUniform::new(&view, None).unwrap();
    let mut settings =
        RendererConfiguration::new([4, 4], wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    settings.game_passes = game_passes;
    let renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(1 << 28)).unwrap();
    Fixture {
        context,
        renderer,
        scene,
        uniform,
    }
}

fn declaration(reads: &'static str) -> FeatureDeclaration {
    let mut pass = worldrunner_render_post::FeaturePass::new(
        worldrunner_render_post::PassSlot::ScreenSpaceAfterTransparent,
    );
    pass.reads.push(ResourceRef::new(reads));
    FeatureDeclaration {
        passes: vec![pass],
        effects: Vec::new(),
    }
}

fn capture<'a>(
    renderer: &'a mut FrameRenderer,
    context: &crate::device::GpuContext,
    scene: &SceneGpu,
    authored: &[FeatureDeclaration],
) -> SceneCapture<'a> {
    renderer
        .scene_capture(context.device(), scene, authored)
        .unwrap()
}

fn encode(
    context: &crate::device::GpuContext,
    uniform: &FrameUniform,
    guard: &mut SceneCapture<'_>,
    feature: Option<FeatureDeclaration>,
) -> Result<(), FrameError> {
    let mut encoder = context.submission().begin(context.device()).unwrap();
    encode_in(context, uniform, guard, feature, &mut encoder)
}

fn encode_in(
    context: &crate::device::GpuContext,
    uniform: &FrameUniform,
    guard: &mut SceneCapture<'_>,
    feature: Option<FeatureDeclaration>,
    encoder: &mut wgpu::CommandEncoder,
) -> Result<(), FrameError> {
    let mut prepared = Idle;
    let mut features = Vec::new();
    if let Some(declaration) = feature {
        features.push(BorrowedFeature {
            declaration,
            prepared: &mut prepared as &mut dyn worldrunner_render_post::PreparedFeature,
        });
    }
    let texture = guard.renderer().targets().scene().texture().clone();
    let view = AttachmentView::new(ResourceRef::new("scene color"), &texture).unwrap();
    let mut pass = PassDeclaration::new(worldrunner_render_post::PassSlot::Opaque);
    pass.color = Some(super::attachment(view.resource(), &view, false));
    let mut screen = pass.clone();
    screen.slot = worldrunner_render_post::PassSlot::ScreenSpaceAfterTransparent;
    for attachment in screen.color.iter_mut().chain(&mut screen.depth) {
        attachment.load = AttachmentLoad::Load;
    }
    let passes = vec![pass, screen];
    guard.renderer().encode_composed_frame(
        context.device(),
        encoder,
        snapshot_capture::ComposedCapture {
            plan: PassPlan {
                passes: &passes,
                views: &[view],
            },
            program: None,
            features: &mut features,
            input: &ComposedFrameInput {
                frame: FrameInput {
                    uniform: *uniform,
                    shadow: None,
                },
                mesh_alpha: Some(false),
            },
        },
    )
}

fn exact(error: &FrameError, reason: &str) {
    assert_eq!(
        error.to_string(),
        format!("frame snapshots preparation failed: {reason}")
    );
}

fn exact_total(error: &FrameError, expected: SnapshotReads, actual: SnapshotReads) {
    let expected = crate::water::planning::snapshot_request(&expected.resources());
    let actual = crate::water::planning::snapshot_request(&actual.resources());
    assert_eq!(
        error.to_string(),
        format!(
            "frame snapshots preparation failed: slot 0 total expected {expected:?}, got {actual:?}"
        )
    );
}

fn exact_retained(error: &FrameError, expected: SnapshotReads, actual: SnapshotReads) {
    let expected = crate::water::planning::snapshot_request(&expected.resources());
    let actual = crate::water::planning::snapshot_request(&actual.resources());
    assert_eq!(
        error.to_string(),
        format!(
            "frame snapshots preparation failed: slot 0 feature 0 expected {expected:?}, got Some({actual:?})"
        )
    );
}

#[test]
fn scene_capture_refuses_factory_reads_below_and_above_suffix_declarations() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let color = SnapshotReads {
        color: true,
        ..SnapshotReads::NONE
    };
    let mut low = factory_fixture(SnapshotReads::NONE);
    let mut guard = capture(low.renderer.renderer_mut(), &low.context, &low.scene, &[]);
    exact_retained(
        &encode(&low.context, &low.uniform, &mut guard, None).unwrap_err(),
        SnapshotReads::NONE,
        color,
    );
    drop(guard);
    let mut high = factory_fixture(SnapshotReads::ALL);
    let mut guard = capture(
        high.renderer.renderer_mut(),
        &high.context,
        &high.scene,
        &[],
    );
    exact_retained(
        &encode(&high.context, &high.uniform, &mut guard, None).unwrap_err(),
        SnapshotReads::ALL,
        color,
    );
}

#[test]
fn slot_changes_spend_the_capture_and_same_slot_selection_also_spends_it() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    guard.renderer().select_frame_slot(1);
    exact(
        &encode(&fixture.context, &fixture.uniform, &mut guard, None).unwrap_err(),
        "capture guard already consumed",
    );
    drop(guard);
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    guard.renderer().select_frame_slot(1);
    exact(
        &encode(&fixture.context, &fixture.uniform, &mut guard, None).unwrap_err(),
        "capture guard already consumed",
    );
}

#[test]
fn resize_spends_the_capture_for_changed_and_unchanged_sizes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    guard
        .renderer()
        .resize(fixture.context.device(), [5, 4])
        .unwrap();
    exact(
        &encode(&fixture.context, &fixture.uniform, &mut guard, None).unwrap_err(),
        "capture guard already consumed",
    );
    drop(guard);
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    guard
        .renderer()
        .resize(fixture.context.device(), [5, 4])
        .unwrap();
    exact(
        &encode(&fixture.context, &fixture.uniform, &mut guard, None).unwrap_err(),
        "capture guard already consumed",
    );
}

#[test]
fn one_guard_refuses_a_second_suffix() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    encode(&fixture.context, &fixture.uniform, &mut guard, None).unwrap();
    exact(
        &encode(&fixture.context, &fixture.uniform, &mut guard, None).unwrap_err(),
        "capture guard already consumed",
    );
}

#[test]
fn a_cached_schedule_refuses_changed_capture_reads() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    let color = declaration("opaque snapshot color");
    let mut cached = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        std::slice::from_ref(&color),
    );
    encode(
        &fixture.context,
        &fixture.uniform,
        &mut cached,
        Some(color.clone()),
    )
    .unwrap();
    drop(cached);
    let first = fixture.renderer.renderer_mut().stock_plan_statistics();
    let mut reused = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        std::slice::from_ref(&color),
    );
    encode(
        &fixture.context,
        &fixture.uniform,
        &mut reused,
        Some(color.clone()),
    )
    .unwrap();
    drop(reused);
    let second = fixture.renderer.renderer_mut().stock_plan_statistics();
    assert_eq!(second.reuses, first.reuses + 1);
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    exact_total(
        &encode(&fixture.context, &fixture.uniform, &mut guard, Some(color)).unwrap_err(),
        SnapshotReads::NONE,
        SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        },
    );
    drop(guard);
    assert_eq!(
        fixture.renderer.renderer_mut().stock_plan_statistics(),
        second
    );
}

#[test]
fn refused_derive_does_not_allocate_unrequested_snapshot_banks() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    let before = fixture.renderer.renderer_mut().snapshots.is_none();
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    let error = encode(
        &fixture.context,
        &fixture.uniform,
        &mut guard,
        Some(declaration("opaque snapshot color")),
    )
    .unwrap_err();
    exact_total(
        &error,
        SnapshotReads::NONE,
        SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        },
    );
    drop(guard);
    assert!(before && fixture.renderer.renderer_mut().snapshots.is_none());
}

fn encode_ordinary(fixture: &mut Fixture) -> Result<(), FrameError> {
    let texture = fixture.renderer.targets().scene().texture().clone();
    let view = AttachmentView::new(ResourceRef::new("scene color"), &texture).unwrap();
    let mut pass = PassDeclaration::new(worldrunner_render_post::PassSlot::Opaque);
    pass.color = Some(super::attachment(view.resource(), &view, false));
    let mut encoder = fixture
        .context
        .submission()
        .begin(fixture.context.device())
        .unwrap();
    fixture.renderer.renderer_mut().encode_composed_frame(
        fixture.context.device(),
        &mut encoder,
        snapshot_capture::ComposedCapture {
            plan: PassPlan {
                passes: &[pass],
                views: &[view],
            },
            program: None,
            features: &mut [],
            input: &ComposedFrameInput {
                frame: FrameInput {
                    uniform: fixture.uniform,
                    shadow: None,
                },
                mesh_alpha: Some(false),
            },
        },
    )
}

fn assert_idle_recovery(fixture: &mut Fixture) {
    encode_ordinary(fixture).unwrap();
    drop(capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    ));
}

#[test]
fn capture_state_recovers_after_success() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    encode(&fixture.context, &fixture.uniform, &mut guard, None).unwrap();
    drop(guard);
    assert_idle_recovery(&mut fixture);
}

#[test]
fn capture_state_recovers_after_error() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    let error = encode(
        &fixture.context,
        &fixture.uniform,
        &mut guard,
        Some(declaration("opaque snapshot color")),
    )
    .unwrap_err();
    exact_total(
        &error,
        SnapshotReads::NONE,
        SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        },
    );
    drop(guard);
    assert_idle_recovery(&mut fixture);
}

#[test]
fn capture_state_recovers_after_drop() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    drop(capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    ));
    assert_idle_recovery(&mut fixture);
}

#[test]
fn registered_feature_fixed_reads_are_included_in_the_contract() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    fixture
        .renderer
        .renderer_mut()
        .register(
            fixture.context.device(),
            Box::new(Registered(declaration("opaque snapshot color"))),
        )
        .unwrap();
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        &fixture.context,
        &fixture.scene,
        &[],
    );
    let key = color_key(&mut guard);
    assert!(guard.keys().contains(&key));
    encode(&fixture.context, &fixture.uniform, &mut guard, None).unwrap();
}

struct Registered(FeatureDeclaration);

impl worldrunner_render_post::FrameFeature for Registered {
    fn declare(&self) -> FeatureDeclaration {
        self.0.clone()
    }

    fn build(
        &self,
        _: &worldrunner_render_post::BuildContext<'_>,
    ) -> Result<Box<dyn worldrunner_render_post::PreparedFeature>, FrameError> {
        Ok(Box::new(Idle))
    }
}

fn color_key(
    guard: &mut SceneCapture<'_>,
) -> worldrunner_render_gpu::submission::capture::WriteKey {
    let renderer = guard.renderer();
    let texture = &renderer
        .snapshots
        .as_ref()
        .expect("registered snapshot reads must allocate a snapshot bank")[0]
        .color;
    renderer
        .chain
        .capture_write_keys_initial(&[(texture, None)])
        .unwrap()[0]
}

fn submit_prefix(
    context: &crate::device::GpuContext,
    uniform: &FrameUniform,
    guard: &mut SceneCapture<'_>,
    suffix_keys: Vec<worldrunner_render_gpu::submission::capture::WriteKey>,
    feature: FeatureDeclaration,
) -> Result<(), worldrunner_render_gpu::submission::capture::CaptureError<FrameError>> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use worldrunner_render_gpu::submission::capture::{CaptureWrites, WriteKey};
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let prefix_key = WriteKey::Resident(44);
    let texture = guard.renderer().targets().scene().texture().clone();
    let scene_color = guard.renderer().capture_texture_keys(&[&texture]).unwrap();
    let mut suffix_keys = suffix_keys;
    suffix_keys.extend(scene_color);
    suffix_keys.extend(guard.renderer().capture_write_keys());
    let writes = CaptureWrites::new([prefix_key], suffix_keys.clone(), suffix_keys).unwrap();
    let published = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&published);
    let prefix = context
        .submission()
        .begin_capture(context.device(), writes, (), |_, edits, ()| {
            edits.stage_write(prefix_key, move || signal.store(true, Ordering::Release))?;
            Ok::<_, worldrunner_render_gpu::submission::capture::WriteError>(())
        })
        .unwrap();
    let continuation = prefix.submit().unwrap();
    assert!(published.load(Ordering::Acquire));
    let suffix = continuation.resume(
        context.device(),
        |_, _| Ok::<_, FrameError>(()),
        |encoder, _, (), ()| encode_in(context, uniform, guard, Some(feature), encoder),
    )?;
    suffix
        .submit()
        .unwrap()
        .finish(context.device(), |_, _| Ok::<_, FrameError>(()))
        .unwrap();
    Ok(())
}

#[test]
fn a_submitted_prefix_accepts_its_authored_snapshot_suffix() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    let context = &fixture.context;
    let uniform = &fixture.uniform;
    let feature = declaration("opaque snapshot color");
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        context,
        &fixture.scene,
        std::slice::from_ref(&feature),
    );
    let key = color_key(&mut guard);
    assert!(guard.keys().contains(&key));
    let keys = guard.keys().to_vec();
    submit_prefix(context, uniform, &mut guard, keys, feature).unwrap();
}

#[test]
fn a_submitted_prefix_refuses_its_suffix_without_the_color_snapshot_write() {
    use worldrunner_render_gpu::submission::capture::WriteError;
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = fixture();
    let context = &fixture.context;
    let uniform = &fixture.uniform;
    let feature = declaration("opaque snapshot color");
    let mut guard = capture(
        fixture.renderer.renderer_mut(),
        context,
        &fixture.scene,
        std::slice::from_ref(&feature),
    );
    let key = color_key(&mut guard);
    assert!(guard.keys().contains(&key));
    let missing: Vec<_> = guard
        .keys()
        .iter()
        .copied()
        .filter(|candidate| *candidate != key)
        .collect();
    let error = submit_prefix(context, uniform, &mut guard, missing, feature).unwrap_err();
    assert!(matches!(
        error,
        worldrunner_render_gpu::submission::capture::CaptureError::Preparation(
            FrameError::ResourceContract(
                worldrunner_render_post::contracts::ContractError::CaptureWrite(WriteError::Undeclared(actual))
            )
        ) if actual == key
    ));
}
