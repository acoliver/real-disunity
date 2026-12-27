use super::{Driver, host};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PrepareContext,
    PreparedFeature,
};
use worldrunner_render_scene::compositor::{GameBuild, GameFeatureFactory, GamePasses, GameScene};

struct Receiver {
    marker: usize,
    edits: AtomicUsize,
}
impl GameScene for Receiver {
    type Edit = ();
    fn publish(&self, _: u64, _: Self::Edit) {
        self.edits.fetch_add(1, Ordering::SeqCst);
    }
}
struct WrongReceiver;
impl GameScene for WrongReceiver {
    type Edit = ();
    fn publish(&self, _: u64, _: Self::Edit) {}
}

#[derive(Default)]
struct Observed {
    created: AtomicUsize,
    callback: Mutex<Vec<Arc<Receiver>>>,
    feature: Mutex<Vec<Arc<Receiver>>>,
    builds: AtomicUsize,
}
struct SceneFactory(Arc<Observed>);
impl GameFeatureFactory for SceneFactory {
    fn name(&self) -> &'static str {
        "declared scene identity"
    }
    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        self.0.builds.fetch_add(1, Ordering::SeqCst);
        self.0
            .feature
            .lock()
            .unwrap()
            .push(build.scene::<Receiver>()?);
        Ok(Box::new(Feature))
    }
}
struct Feature;
impl FrameFeature for Feature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }
    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Feature))
    }
}
impl PreparedFeature for Feature {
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

fn game(observed: Arc<Observed>, marker: usize) -> crate::GameRendering {
    let made = Arc::clone(&observed);
    let callback = Arc::clone(&observed);
    crate::GameRendering {
        passes: GamePasses::new()
            .with(Arc::new(SceneFactory(Arc::clone(&observed))))
            .with_scene(move || {
                made.created.fetch_add(1, Ordering::SeqCst);
                Receiver {
                    marker,
                    edits: AtomicUsize::new(0),
                }
            }),
        declared: Some(crate::DeclaredRegistration::new(move |context| {
            callback.callback.lock().unwrap().push(
                context
                    .scene::<Receiver>()
                    .map_err(|error| error.to_string())?,
            );
            Ok(crate::DeclaredGameRegistration {
                programs: Default::default(),
                route: None,
            })
        })),
    }
}

#[test]
fn declared_scene_startup_callback_and_feature_share_one_instance() {
    let observed = Arc::new(Observed::default());
    let mut options = host(crate::renderer::retained_tests::source());
    options.options.game = game(Arc::clone(&observed), 7);
    let mut driver = Driver::default();
    let mut run = options.windowless(&mut driver, None).unwrap();
    assert!(run.frame_settled().unwrap());
    let callback = observed.callback.lock().unwrap();
    let feature = observed.feature.lock().unwrap();
    assert_eq!(observed.created.load(Ordering::SeqCst), 1);
    assert_eq!(observed.builds.load(Ordering::SeqCst), 1);
    assert_eq!(callback[0].marker, 7);
    assert!(Arc::ptr_eq(&callback[0], &feature[0]));
    run.shutdown().unwrap();
}

#[test]
fn declared_scene_replacement_makes_one_new_instance_and_keeps_its_identity() {
    let old = Arc::new(Observed::default());
    let next = Arc::new(Observed::default());
    let mut options = host(crate::renderer::retained_tests::source());
    options.options.game = game(Arc::clone(&old), 1);
    let mut driver = Driver::default();
    let mut run = options.windowless(&mut driver, None).unwrap();
    assert!(run.frame_settled().unwrap());
    let old_instance = Arc::clone(&old.callback.lock().unwrap()[0]);
    run.host_mut()
        .apply_with_game::<Receiver>(None, ())
        .unwrap();
    assert!(run.frame_settled().unwrap());
    assert_eq!(old_instance.edits.load(Ordering::SeqCst), 1);
    let replacement = crate::SceneContent {
        scene: crate::renderer::retained_tests::source(),
        camera: crate::tests::START_CAMERA,
        game: game(Arc::clone(&next), 2),
        settings: None,
    };
    run.host_mut()
        .apply(crate::RetainedUpdate::ReplaceScene(Box::new(replacement)))
        .unwrap();
    let generation = run.host().accepted_generation();
    assert_eq!(generation, 2);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while run.host().ready_generation() != generation {
        run.frame_settled().unwrap();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
        assert!(
            std::time::Instant::now() < deadline,
            "replacement did not install"
        );
    }
    let old_callback = old.callback.lock().unwrap();
    let new_callback = next.callback.lock().unwrap();
    let new_feature = next.feature.lock().unwrap();
    assert_eq!(old.created.load(Ordering::SeqCst), 1);
    assert_eq!(next.created.load(Ordering::SeqCst), 1);
    assert_eq!(new_callback[0].marker, 2);
    assert!(Arc::ptr_eq(&new_callback[0], &new_feature[0]));
    assert!(!Arc::ptr_eq(&old_callback[0], &new_callback[0]));
    run.host_mut()
        .apply_with_game::<Receiver>(None, ())
        .unwrap();
    assert!(run.frame_settled().unwrap());
    assert_eq!(old_instance.edits.load(Ordering::SeqCst), 1);
    assert_eq!(new_callback[0].edits.load(Ordering::SeqCst), 1);
    run.shutdown().unwrap();
}

#[test]
fn declared_route_sends_edits_only_to_the_installed_scene_instance() {
    let old = Arc::new(Observed::default());
    let next = Arc::new(Observed::default());
    let mut options = host(crate::renderer::retained_tests::source());
    options.options.game = game(Arc::clone(&old), 1);
    let mut driver = Driver::default();
    let mut run = options.windowless(&mut driver, None).unwrap();
    assert!(run.frame_settled().unwrap());
    let old_instance = Arc::clone(&old.callback.lock().unwrap()[0]);
    run.host_mut()
        .apply_with_game::<Receiver>(None, ())
        .unwrap();
    assert!(run.frame_settled().unwrap());
    assert_eq!(old_instance.edits.load(Ordering::SeqCst), 1);

    let replacement = crate::SceneContent {
        scene: crate::renderer::retained_tests::source(),
        camera: crate::tests::START_CAMERA,
        game: game(Arc::clone(&next), 2),
        settings: None,
    };
    run.host_mut()
        .apply(crate::RetainedUpdate::ReplaceScene(Box::new(replacement)))
        .unwrap();
    let blocked = run.host_mut().apply_with_game::<Receiver>(None, ());
    assert!(matches!(
        blocked,
        Err(crate::ViewerError::PendingScene { .. })
    ));
    let generation = run.host().accepted_generation();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while run.host().ready_generation() != generation {
        run.frame_settled().unwrap();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
        assert!(
            std::time::Instant::now() < deadline,
            "replacement did not install"
        );
    }
    let new_instance = Arc::clone(&next.callback.lock().unwrap()[0]);
    run.host_mut()
        .apply_with_game::<Receiver>(None, ())
        .unwrap();
    assert!(run.frame_settled().unwrap());
    assert_eq!(old_instance.edits.load(Ordering::SeqCst), 1);
    assert_eq!(new_instance.edits.load(Ordering::SeqCst), 1);
    run.shutdown().unwrap();
}

#[test]
fn declared_scene_resize_and_retained_edit_reuse_the_startup_instance() {
    let observed = Arc::new(Observed::default());
    let mut options = host(crate::renderer::retained_tests::source());
    options.options.game = game(Arc::clone(&observed), 7);
    let mut driver = Driver::default();
    let mut run = options.windowless(&mut driver, None).unwrap();
    assert!(run.frame_settled().unwrap());
    run.resize([48, 32]).unwrap();
    assert!(run.frame_settled().unwrap());
    let object = run.host().object(crate::ObjectId(0)).unwrap();
    run.host_mut()
        .apply(crate::RetainedUpdate::Replace {
            id: crate::ObjectId(0),
            object,
        })
        .unwrap();
    // A worker thread prepares the edit, and the frame that publishes it may draw nothing.
    let generation = run.host().accepted_generation();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while run.host().ready_generation() != generation {
        run.frame_settled().unwrap();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
        assert!(
            std::time::Instant::now() < deadline,
            "the retained edit did not publish"
        );
    }
    assert!(run.frame_settled().unwrap());
    assert_eq!(observed.created.load(Ordering::SeqCst), 1);
    let callback = observed.callback.lock().unwrap();
    let feature = observed.feature.lock().unwrap();
    assert_eq!(callback.len(), 1);
    assert!(
        feature
            .iter()
            .all(|instance| Arc::ptr_eq(instance, &callback[0]))
    );
    run.shutdown().unwrap();
}
#[test]
fn declared_scene_registration_refusal_drops_pending_instance_and_keeps_live_route() {
    let old = Arc::new(Observed::default());
    let pending = Arc::new(Mutex::new(None));
    let pending_scene = Arc::clone(&pending);
    let mut options = host(crate::renderer::retained_tests::source());
    options.options.game = game(Arc::clone(&old), 1);
    let mut driver = Driver::default();
    let mut run = options.windowless(&mut driver, None).unwrap();
    assert!(run.frame_settled().unwrap());
    let replacement = crate::SceneContent {
        scene: crate::renderer::retained_tests::source(),
        camera: crate::tests::START_CAMERA,
        game: crate::GameRendering {
            passes: GamePasses::new().with_scene(|| Receiver {
                marker: 9,
                edits: AtomicUsize::new(0),
            }),
            declared: Some(crate::DeclaredRegistration::new(move |context| {
                let scene = context
                    .scene::<Receiver>()
                    .map_err(|error| error.to_string())?;
                *pending_scene.lock().unwrap() = Some(Arc::downgrade(&scene));
                Err("registration refused".into())
            })),
        },
        settings: None,
    };
    run.host_mut()
        .apply(crate::RetainedUpdate::ReplaceScene(Box::new(replacement)))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        run.frame_settled().unwrap();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
        let released = pending
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|scene| scene.upgrade().is_none());
        if released {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "refused scene stayed alive"
        );
    }
    let live = Arc::clone(&old.callback.lock().unwrap()[0]);
    run.host_mut()
        .apply_with_game::<Receiver>(None, ())
        .unwrap();
    assert!(run.frame_settled().unwrap());
    assert_eq!(live.edits.load(Ordering::SeqCst), 1);
    run.shutdown().unwrap();
}

#[test]
fn declared_scene_context_reports_missing_and_wrong_types() {
    let mut missing = host(crate::renderer::retained_tests::source());
    missing.options.game.declared = Some(crate::DeclaredRegistration::new(|context| {
        context
            .scene::<Receiver>()
            .map_err(|error| error.to_string())?;
        Ok(crate::DeclaredGameRegistration {
            programs: Default::default(),
            route: None,
        })
    }));
    let mut driver = Driver::default();
    assert!(
        matches!(missing.windowless(&mut driver, None), Err(crate::ViewerError::DeclaredRegistration(message)) if message.contains("no game scene receiver registered"))
    );

    let mut wrong = host(crate::renderer::retained_tests::source());
    wrong.options.game = game(Arc::new(Observed::default()), 1);
    wrong.options.game.declared = Some(crate::DeclaredRegistration::new(|context| {
        context
            .scene::<WrongReceiver>()
            .map_err(|error| error.to_string())?;
        Ok(crate::DeclaredGameRegistration {
            programs: Default::default(),
            route: None,
        })
    }));
    assert!(
        matches!(wrong.windowless(&mut driver, None), Err(crate::ViewerError::DeclaredRegistration(message)) if message.contains("another type"))
    );
}
