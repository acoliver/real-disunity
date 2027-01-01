use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use worldrunner_render_post::{FrameError, FrameFeature};
use worldrunner_render_scene::compositor::{GameBuild, GameFeatureFactory, GamePasses, GameScene};
use worldrunner_render_scene::device::GpuContext;

struct RetryReceiver;

impl GameScene for RetryReceiver {
    type Edit = ();

    fn publish(&self, _: u64, (): Self::Edit) {}
}

struct RetryFactory {
    feature_receivers: Arc<Mutex<Vec<Arc<RetryReceiver>>>>,
}

impl GameFeatureFactory for RetryFactory {
    fn name(&self) -> &'static str {
        "declared retry route"
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        self.feature_receivers
            .lock()
            .unwrap()
            .push(build.scene::<RetryReceiver>()?);
        Ok(Box::new(crate::presentation::game_tests::Nothing))
    }
}

struct RetryFixture {
    factory_calls: Arc<AtomicUsize>,
    registrations: Arc<AtomicUsize>,
    callback_receivers: Arc<Mutex<Vec<Arc<RetryReceiver>>>>,
    feature_receivers: Arc<Mutex<Vec<Arc<RetryReceiver>>>>,
}

impl RetryFixture {
    fn new() -> Self {
        Self {
            factory_calls: Arc::new(AtomicUsize::new(0)),
            registrations: Arc::new(AtomicUsize::new(0)),
            callback_receivers: Arc::new(Mutex::new(Vec::new())),
            feature_receivers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn game(&self) -> crate::GameRendering {
        let factory_calls = Arc::clone(&self.factory_calls);
        let registrations = Arc::clone(&self.registrations);
        let callback_receivers = Arc::clone(&self.callback_receivers);
        crate::GameRendering {
            passes: GamePasses::new()
                .with(Arc::new(RetryFactory {
                    feature_receivers: Arc::clone(&self.feature_receivers),
                }))
                .with_scene(move || {
                    factory_calls.fetch_add(1, Ordering::SeqCst);
                    RetryReceiver
                }),
            declared: Some(crate::DeclaredRegistration::new(move |context| {
                callback_receivers.lock().unwrap().push(
                    context
                        .scene::<RetryReceiver>()
                        .map_err(|error| error.to_string())?,
                );
                context
                    .resources
                    .declare_buffer(
                        &worldrunner_render_scene::compositor::GameBufferDeclaration {
                            label: "declared scene retry uniform",
                            usage: worldrunner_render_scene::compositor::GameBufferUsage::Uniform,
                            contents: &[0; 16],
                        },
                    )
                    .map_err(|error| error.to_string())?;
                registrations.fetch_add(1, Ordering::SeqCst);
                Ok(crate::DeclaredGameRegistration {
                    programs: crate::GameMaterialPrograms::default(),
                    route: Some(crate::DeferredRoute::new(vec![(
                        "albedo",
                        wgpu::TextureFormat::Rgba8Unorm,
                    )])),
                })
            })),
        }
    }
}

#[test]
fn declared_scene_replacement_retry_reuses_cached_registration_and_receiver() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let old = super::source(128, false);
    let next = no_terrain_scene(&old);
    let (mut resident, mut presentation, mut host, profile) = super::setup(&context, &old, &old);
    let fixture = RetryFixture::new();
    let accepted = queue_replacement(&mut host, &next, fixture.game(), profile);
    let mut streaming = Streaming::new(None, profile);
    let (send, generation) = hold_first_attempt(
        &context,
        &mut resident,
        &mut presentation,
        &mut host,
        &mut streaming,
    );
    assert_eq!(generation, accepted);
    assert_cached_registration(&fixture, &streaming, generation);
    send.send(Ok(PreparedScene::new(&next).unwrap())).unwrap();
    publish_candidate(
        &context,
        &mut resident,
        &mut presentation,
        &mut host,
        &mut streaming,
    );
    assert_eq!(host.ready_generation(), generation);
    assert_eq!(fixture.factory_calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.registrations.load(Ordering::SeqCst), 1);
    assert!(streaming.replacement_registration.is_none());
    assert_installed_receivers_match(&fixture);
}

#[test]
fn declared_scene_post_cache_preparation_error_rejects_candidate_and_keeps_live_edits() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let old = super::source(128, false);
    let next = no_terrain_scene(&old);
    let (mut resident, mut presentation, mut host, profile) = super::setup(&context, &old, &old);
    let fixture = RetryFixture::new();
    let generation = queue_replacement(&mut host, &next, fixture.game(), profile);
    let mut streaming = Streaming::new(None, profile);
    let (send, held_generation) = hold_first_attempt(
        &context,
        &mut resident,
        &mut presentation,
        &mut host,
        &mut streaming,
    );
    assert_eq!(held_generation, generation);
    assert_cached_registration(&fixture, &streaming, generation);
    let weak_receiver = Arc::downgrade(&fixture.callback_receivers.lock().unwrap()[0]);
    send.send(Err(ViewerError::Driver(
        "injected scene preparation failure".into(),
    )))
    .unwrap();
    publish_candidate(
        &context,
        &mut resident,
        &mut presentation,
        &mut host,
        &mut streaming,
    );
    assert_eq!(host.ready_generation(), 0);
    assert_rejected_by_injected_error(&mut host, generation);
    assert!(streaming.replacement_registration.is_none());
    fixture.callback_receivers.lock().unwrap().clear();
    fixture.feature_receivers.lock().unwrap().clear();
    assert!(weak_receiver.upgrade().is_none());
    assert_live_renderer_accepts_edit(
        &context,
        &old,
        &mut resident,
        &mut presentation,
        &mut host,
        &mut streaming,
    );
}

fn assert_rejected_by_injected_error(host: &mut RetainedHost, generation: u64) {
    let Some(crate::RetainedEvent::SceneReplacement {
        generation: rejected,
        outcome: crate::SceneReplacementOutcome::Rejected { reason },
    }) = host.take_replacement_event()
    else {
        panic!("the replacement was not rejected");
    };
    assert_eq!(rejected, generation);
    assert!(
        reason.contains("injected scene preparation failure"),
        "{reason}"
    );
}

fn assert_cached_registration(fixture: &RetryFixture, streaming: &Streaming, generation: u64) {
    assert_eq!(fixture.factory_calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.registrations.load(Ordering::SeqCst), 1);
    assert_eq!(
        streaming
            .replacement_registration
            .as_ref()
            .unwrap()
            .generation,
        generation
    );
    assert!(
        streaming
            .replacement_registration
            .as_ref()
            .unwrap()
            .declared
            .is_some()
    );
}

fn assert_installed_receivers_match(fixture: &RetryFixture) {
    let callbacks = fixture.callback_receivers.lock().unwrap();
    let installed = fixture.feature_receivers.lock().unwrap();
    assert_eq!(callbacks.len(), 1);
    assert!(!installed.is_empty());
    for feature in installed.iter() {
        assert!(Arc::ptr_eq(&callbacks[0], feature));
    }
}

fn no_terrain_scene(scene: &RenderScene) -> RenderScene {
    scene.with_terrain(None).unwrap()
}

fn hold_first_attempt(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
    host: &mut RetainedHost,
    streaming: &mut Streaming,
) -> (
    std::sync::mpsc::Sender<Result<PreparedScene, ViewerError>>,
    u64,
) {
    let generation = host.render.readiness.queue.front().unwrap().generation;
    let (send, receive) = std::sync::mpsc::channel();
    host.render.readiness.queue.front_mut().unwrap().scene = Some(receive);
    publish_candidate(context, resident, presentation, host, streaming);
    assert_eq!(
        host.render.readiness.queue.front().unwrap().generation,
        generation
    );
    assert_eq!(host.ready_generation(), 0);
    (send, generation)
}

fn publish_candidate(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
    host: &mut RetainedHost,
    streaming: &mut Streaming,
) {
    streaming
        .publish(
            context,
            resident,
            presentation,
            &mut host.render,
            Some(Viewport {
                width: 8,
                height: 8,
            }),
        )
        .unwrap();
    host.apply_render_effects();
}

fn assert_live_renderer_accepts_edit(
    context: &GpuContext,
    old: &RenderScene,
    resident: &mut Resident,
    presentation: &mut Presentation,
    host: &mut RetainedHost,
    streaming: &mut Streaming,
) {
    host.apply(crate::RetainedUpdate::Resources {
        resources: old.resources().clone(),
        meshes: old.geometry().meshes().to_vec(),
    })
    .unwrap();
    let generation = host.accepted_generation();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while host.ready_generation() != generation {
        context.device().poll(wgpu::PollType::Poll).unwrap();
        host.stage_render();
        publish_candidate(context, resident, presentation, host, streaming);
        assert!(
            std::time::Instant::now() < deadline,
            "the live edit did not publish"
        );
        std::thread::yield_now();
    }
}

fn queue_replacement(
    host: &mut RetainedHost,
    scene: &RenderScene,
    game: crate::GameRendering,
    profile: crate::FrameProfile,
) -> u64 {
    host.apply(crate::RetainedUpdate::ReplaceScene(Box::new(
        crate::SceneContent {
            scene: scene.clone(),
            game,
            camera: crate::tests::START_CAMERA,
            settings: Some(crate::FrameSettings {
                shadows: None,
                frame_profile: profile,
            }),
        },
    )))
    .unwrap();
    host.stage_render();
    host.accepted_generation()
}
