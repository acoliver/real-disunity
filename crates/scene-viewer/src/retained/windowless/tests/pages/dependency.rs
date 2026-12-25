use super::*;

#[test]
fn dependency_validation_uses_the_requested_generations_page_policy() {
    let mut host = paged_host().with_capture_limit(1).unwrap();
    host.apply(RetainedUpdate::Terrain(None)).unwrap();
    assert_eq!(
        host.request_capture_with_pages(1),
        Err(crate::CaptureRequestError::PagingDisabled { generation: 1 })
    );
    assert_eq!(
        host.request_capture_with_pages(0),
        Err(crate::CaptureRequestError::BackPressure { limit: 1 })
    );
    assert!(host.request_capture(1).is_ok());
}

#[test]
fn already_resident_generation_dependency_captures_its_first_frame() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = paged_host().windowless(&mut driver, None).unwrap();
    let warm = run.host_mut().request_capture_with_pages(0).unwrap();
    finish(&mut run, &events, warm);
    let next = run.session.frame;
    jump(&mut run, true);
    let id = run.host_mut().request_capture(1).unwrap();
    assert_eq!(finish(&mut run, &events, id).0, next);
    assert_eq!(run.host().ready_generation(), 1);
    run.shutdown().unwrap();
}

fn paged_host() -> RetainedHost {
    let source = layered_scene();
    let mut parts = policy().settings().parts();
    parts.maximum_depth = 1;
    parts.maximum_selected_pages = 4;
    parts.split_threshold_millipixels = 2;
    parts.merge_threshold_millipixels = 1;
    let settings = TerrainPageSettings::new(parts).unwrap();
    parts.upload_bytes_per_frame = settings.page_bytes() * 3 / 2;
    let policy =
        TerrainPagePolicy::new(TerrainPageSettings::new(parts).unwrap(), 5, 10_000_000).unwrap();
    let terrain = source
        .terrain()
        .unwrap()
        .clone()
        .with_page_policy(Some(policy))
        .unwrap();
    host(source.with_terrain(Some(Arc::new(terrain))).unwrap())
}

fn jump(run: &mut WindowlessRetained<'_>, dependency: bool) {
    let update = RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    };
    if dependency {
        run.host_mut().apply_with_pages(update).unwrap();
    } else {
        run.host_mut().apply(update).unwrap();
    }
}

fn completed(events: &RefCell<Vec<RetainedEvent>>, id: u64) -> Option<(u64, RgbaImage)> {
    events.borrow().iter().find_map(|event| match event {
        RetainedEvent::Capture {
            id: actual,
            outcome: RetainedCaptureOutcome::Completed { frame, image, .. },
            ..
        } if *actual == id => Some((*frame, image.clone())),
        _ => None,
    })
}

fn finish(
    run: &mut WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
    id: u64,
) -> (u64, RgbaImage) {
    let mut watchdog = CaptureWatchdog::new(run, format!("page capture {id}"));
    loop {
        let first_ready = pages_ready(run).then_some(run.session.frame);
        run.frame_settled().unwrap();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
        let result = completed(events, id);
        watchdog.check(run, result.is_some());
        if let Some(result) = result {
            assert_eq!(
                Some(result.0),
                first_ready,
                "capture missed the first resident frame"
            );
            return result;
        }
        assert!(first_ready.is_none(), "resident frame was not captured");
    }
}

fn pages_ready(run: &mut WindowlessRetained<'_>) -> bool {
    let view = run.host().view().unwrap().unwrap();
    run.with_renderer(move |renderer| renderer.view_pages_ready(&view))
        .unwrap()
}

#[test]
fn camera_jump_page_capture_waits_and_matches_first_resident_and_warm_frames() {
    for generation_dependency in [false, true] {
        let mut driver = Driver::default();
        let events = driver.events.clone();
        let mut host = paged_host();
        host.render.readiness.camera.0 = worldrunner_render_scene::CameraPose {
            eye_millimeters: [100_000, 100_000, 2000],
            target_millimeters: [100_000, 102_000, 0],
        };
        let mut run = host.windowless(&mut driver, None).unwrap();
        run.frame_settled().unwrap();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
        let before_jump = run.session.frame;
        jump(&mut run, generation_dependency);
        let id = if generation_dependency {
            run.host_mut().request_capture(1).unwrap()
        } else {
            run.host_mut().request_capture_with_pages(1).unwrap()
        };
        assert!(run.frame_settled().unwrap());
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
        assert!(completed(&events, id).is_none());
        assert_eq!(run.host_mut().lent().captures.waiting.len(), 1);
        assert_eq!(
            run.host().ready_generation(),
            u64::from(!generation_dependency)
        );
        let (frame, image) = finish(&mut run, &events, id);
        assert!(frame > before_jump);
        assert_eq!(run.host().ready_generation(), 1);
        let next_frame = run.session.frame;
        let warm = run.host_mut().request_capture_with_pages(1).unwrap();
        let (warm_frame, warm_image) = finish(&mut run, &events, warm);
        assert_eq!(warm_frame, next_frame);
        assert_eq!(warm_image, image);
        run.shutdown().unwrap();
    }
}

#[test]
fn waiting_page_dependency_preserves_bounds_and_shutdown_cancellation() {
    for drop_session in [false, true] {
        let mut driver = Driver::default();
        let events = driver.events.clone();
        let mut host = paged_host().with_capture_limit(1).unwrap();
        host.preparation_limit = 1;
        let mut run = host.windowless(&mut driver, None).unwrap();
        jump(&mut run, true);
        let id = run.host_mut().request_capture_with_pages(1).unwrap();
        run.frame_settled().unwrap();
        assert!(run.host_mut().lent().readiness.page_wait);
        assert_eq!(run.host().preparations_in_flight(), 1);
        assert!(matches!(
            run.host_mut().request_capture_with_pages(1),
            Err(crate::CaptureRequestError::BackPressure { limit: 1 })
        ));
        assert!(matches!(
            run.host_mut().apply(RetainedUpdate::Camera {
                convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
                pose: crate::tests::options().pose,
                lens: crate::tests::options().camera
            }),
            Err(ViewerError::BackPressure { limit: 1 })
        ));
        if !drop_session {
            run.host_mut().request_exit();
            assert!(!run.frame_settled().unwrap());
        }
        drop(run);
        assert!(events.borrow().iter().any(|event| matches!(event, RetainedEvent::Capture { id: actual, outcome: RetainedCaptureOutcome::Cancelled, .. } if *actual == id)));
        assert!(completed(&events, id).is_none());
    }
}

#[test]
fn disabled_paging_rejects_dependencies_before_accepting_work() {
    let mut host = host(crate::renderer::retained_tests::source())
        .with_capture_limit(1)
        .unwrap();
    assert_eq!(
        host.request_capture_with_pages(0),
        Err(crate::CaptureRequestError::PagingDisabled { generation: 0 })
    );
    assert!(
        host.apply_with_pages(RetainedUpdate::Camera {
            convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
            pose: crate::tests::options().pose,
            lens: crate::tests::options().camera
        })
        .is_err()
    );
    assert_eq!(host.accepted_generation(), 0);
    assert!(host.request_capture(0).is_ok());
    host.request_exit();
    assert_eq!(
        host.request_capture_with_pages(0),
        Err(crate::CaptureRequestError::Exiting)
    );
}

#[test]
fn recipes_share_page_dependency_admission_and_accumulation_waits_for_residency() {
    for (factor, samples) in [(1, 1), (1, 2), (2, 2)] {
        let mut driver = Driver::default();
        let events = driver.events.clone();
        let mut run = paged_host().windowless(&mut driver, None).unwrap();
        let recipe = crate::RetainedCaptureRecipe::new(
            factor,
            samples,
            if samples == 1 {
                crate::CaptureJitter::None
            } else {
                crate::CaptureJitter::Halton23
            },
            false,
            vec![crate::CaptureOutput::Srgb8],
            4 * 1024 * 1024,
        )
        .unwrap()
        .with_page_dependency();
        let id = run.host_mut().request_capture_recipe(0, recipe).unwrap();
        let mut watchdog = CaptureWatchdog::new(&run, format!("page recipe capture {id}"));
        loop {
            run.frame_settled().unwrap();
            run.with_renderer(|renderer| renderer.drain()).unwrap();
            run.poll_settled().unwrap();
            let delivered = events.borrow().iter().any(|event| matches!(event,
                RetainedEvent::Capture { id: actual, outcome: RetainedCaptureOutcome::RecipeCompleted { products, .. }, .. }
                    if *actual == id && products.srgb8.as_ref().unwrap().viewport.width == 64));
            watchdog.check(&run, delivered);
            if delivered {
                break;
            }
        }
        run.shutdown().unwrap();
    }
}

#[test]
fn streamed_page_dependency_accepts_camera_work() {
    let source = layered_scene();
    let terrain = source
        .terrain()
        .unwrap()
        .clone()
        .with_streaming_policy(Some(
            worldrunner_render_plan::TerrainStreamingPolicy::new(1, 5, 4, 1000).unwrap(),
        ));
    let mut host = host(source.with_terrain(Some(Arc::new(terrain))).unwrap());
    host.apply_with_geometry_and_pages(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: host.options.pose,
        lens: host.options.camera,
    })
    .unwrap();
    assert_eq!(host.accepted_generation(), 1);
    assert!(
        host.preparations_for_test()
            .into_iter()
            .next()
            .unwrap()
            .dependencies
            .pages
    );
    assert!(
        host.preparations_for_test()
            .into_iter()
            .next()
            .unwrap()
            .dependencies
            .geometry
    );
    host.request_capture_with_pages(1).unwrap();
}

#[test]
fn streamed_accumulation_combines_geometry_and_page_dependencies() {
    let source = layered_scene();
    let terrain = source
        .terrain()
        .unwrap()
        .clone()
        .with_streaming_policy(Some(TerrainStreamingPolicy::new(1, 9, 4, 1000).unwrap()));
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(source.with_terrain(Some(Arc::new(terrain))).unwrap())
        .windowless(&mut driver, None)
        .unwrap();
    let recipe = crate::RetainedCaptureRecipe::new(
        2,
        2,
        crate::CaptureJitter::Halton23,
        false,
        vec![crate::CaptureOutput::Srgb8],
        4 * 1024 * 1024,
    )
    .unwrap()
    .with_page_dependency()
    .with_geometry_dependency();
    let id = run.host_mut().request_capture_recipe(0, recipe).unwrap();
    let mut watchdog = CaptureWatchdog::new(&run, format!("streamed recipe capture {id}"));
    loop {
        let delivered = events.borrow().iter().any(|event| matches!(event,
            RetainedEvent::Capture { id: actual, outcome: RetainedCaptureOutcome::RecipeCompleted { .. }, .. }
                if *actual == id));
        watchdog.check(&run, delivered);
        if delivered {
            break;
        }
        run.frame_settled().unwrap();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
    }
    run.shutdown().unwrap();
}

#[test]
fn observations_freeze_selected_page_readiness_at_capture_submission() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = paged_host().windowless(&mut driver, None).unwrap();
    let id = run.host_mut().request_capture(0).unwrap();
    run.frame_settled().unwrap();
    let first = run.host().statistics().unwrap().clone();
    assert!(first.scene.terrain_pages.pending > 0);
    let deadline = Instant::now() + Duration::from_secs(10);
    while run.host().statistics().unwrap().scene.terrain_pages.pending != 0 {
        run.frame_settled().unwrap();
        run.poll().unwrap();
        assert!(Instant::now() < deadline);
    }
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    run.poll_settled().unwrap();
    let settled = run.host().statistics().unwrap().scene.terrain_pages;
    assert!(settled.requested > 0);
    assert_eq!(settled.resident, settled.requested);
    assert!(run.host().statistics().unwrap().scene.passes.terrain.calls > 0);
    let events = events.borrow();
    let outcome = events
        .iter()
        .find_map(|event| match event {
            RetainedEvent::Capture {
                id: actual,
                outcome,
                ..
            } if *actual == id => Some(outcome),
            _ => None,
        })
        .unwrap();
    let RetainedCaptureOutcome::Completed {
        frame, observation, ..
    } = outcome
    else {
        panic!("capture completion")
    };
    assert_eq!(*frame, first.frame);
    assert_eq!(observation.generation, first.generation);
    assert_eq!(observation.scene, first.scene);
    drop(events);
    run.shutdown().unwrap();
}

#[test]
fn replacement_terrain_rejects_page_dependent_edits_without_accepting_work() {
    let stock = paged_host();
    let mut options = stock.options().clone();
    options.game.passes = GamePasses::new().with(Arc::new(ReplacesCameraTerrain));
    let mut host = RetainedHost::new(stock.scene().clone(), options).unwrap();
    let paged = host.scene().terrain().unwrap().clone();
    let camera_update = RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    };
    assert!(matches!(
        host.apply_with_pages(camera_update.clone()),
        Err(crate::ViewerError::InvalidOptions(
            "page dependency requires paging"
        ))
    ));
    assert_eq!(host.accepted_generation(), 0);
    assert_eq!(host.preparations_in_flight(), 0);
    assert!(matches!(
        host.apply_with_pages(RetainedUpdate::Terrain(Some(Arc::new(paged)))),
        Err(crate::ViewerError::InvalidOptions(
            "page dependency requires paging"
        ))
    ));
    assert_eq!(host.accepted_generation(), 0);
    assert_eq!(host.preparations_in_flight(), 0);
    host.apply_with_geometry(camera_update).unwrap();
    assert_eq!(host.accepted_generation(), 1);
    let front = host.preparations_for_test().into_iter().next().unwrap();
    assert!(front.dependencies.geometry);
    assert!(!front.dependencies.pages);
}

use worldrunner_render_post::{FrameError, FrameFeature};
use worldrunner_render_scene::compositor::{
    GameBuild, GameFeatureFactory, GamePasses, StockReplacement,
};

struct ReplacesCameraTerrain;

impl GameFeatureFactory for ReplacesCameraTerrain {
    fn name(&self) -> &'static str {
        "replaces-camera-terrain"
    }

    fn replaces_stock(&self) -> StockReplacement {
        StockReplacement {
            terrain_surface: true,
            ..StockReplacement::NONE
        }
    }

    fn build(&self, _context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        panic!("replaces-camera-terrain must not build")
    }
}

#[test]
fn replacement_terrain_rejects_stock_page_capture() {
    let stock = paged_host();
    let mut options = stock.options().clone();
    options.game.passes = GamePasses::new().with(Arc::new(ReplacesCameraTerrain));
    let mut host = RetainedHost::new(stock.scene().clone(), options)
        .unwrap()
        .with_capture_limit(1)
        .unwrap();
    assert_eq!(
        host.request_capture_with_pages(0),
        Err(crate::CaptureRequestError::PagingDisabled { generation: 0 })
    );
    assert!(host.request_capture(0).is_ok());
}

#[test]
fn replacement_terrain_rejects_queued_stock_page_capture() {
    let stock = paged_host();
    let mut options = stock.options().clone();
    options.game.passes = GamePasses::new().with(Arc::new(ReplacesCameraTerrain));
    let mut host = RetainedHost::new(stock.scene().clone(), options)
        .unwrap()
        .with_capture_limit(1)
        .unwrap();
    host.apply(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    assert_eq!(host.accepted_generation(), 1);
    assert_eq!(host.ready_generation(), 0);
    assert_eq!(
        host.request_capture_with_pages(1),
        Err(crate::CaptureRequestError::PagingDisabled { generation: 1 })
    );
    let id = host.request_capture_with_geometry(1).unwrap();
    assert_eq!(host.accepted_generation(), 1);
    assert_eq!(host.ready_generation(), 0);
    assert_eq!(host.render.captures.waiting.front(), Some(&(id, 1, false)));
    assert!(host.render.captures.geometry.contains(&id));
}

fn game_with_replacement(
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> crate::GameRendering {
    use std::sync::Arc;

    struct DeferredReplace {
        flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }
    impl GameFeatureFactory for DeferredReplace {
        fn name(&self) -> &'static str {
            "deferred game"
        }
        fn build(&self, _context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
            unreachable!("RetainedHost::with_initial_content does not create the renderer")
        }
        fn replaces_stock(&self) -> StockReplacement {
            StockReplacement {
                terrain_surface: self.flag.load(std::sync::atomic::Ordering::Relaxed),
                ..StockReplacement::NONE
            }
        }
    }

    crate::GameRendering {
        passes: GamePasses::new().with(Arc::new(DeferredReplace { flag })),
        declared: None,
    }
}

#[test]
fn deferred_startup_rejects_page_dependency_before_installing_scene() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let flag = Arc::new(AtomicBool::new(false));
    let scene = paged_host().scene().clone();
    let game = game_with_replacement(Arc::clone(&flag));
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), move |_| {
        flag.store(true, Ordering::Relaxed);
        Ok(crate::SceneContent {
            camera: crate::tests::START_CAMERA,
            game,
            scene,
            settings: None,
        })
    })
    .unwrap();
    host.request_capture_with_pages(0).unwrap();

    let adapter = crate::AdapterIdentity {
        name: "selected".into(),
        class: crate::AdapterClass::Integrated,
        backend: wgpu::Backend::Metal,
        memory: None,
    };
    assert!(matches!(
        host.resolve_initial_content(crate::InitialContext {
            adapter: &adapter,
            surface_extent: [64, 32],
            display: None,
            presentable_backends: None,
        }),
        Err(crate::ViewerError::Capture(
            crate::CaptureRequestError::PagingDisabled { generation: 0 }
        ))
    ));
    assert!(host.initial_scene.is_none());
    assert!(host.require_initial_scene().is_err());
    assert!(matches!(
        host.apply(RetainedUpdate::Terrain(None)),
        Err(crate::ViewerError::InitialSceneUnavailable)
    ));
}

#[test]
fn deferred_startup_stock_resolution_retains_queued_request() {
    let scene = paged_host().scene().clone();
    let options = paged_host().options().clone();
    let mut host = RetainedHost::with_initial_content(options, move |_| {
        Ok(crate::SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene,
            settings: None,
        })
    })
    .unwrap();
    let id = host.request_capture_with_pages(0).unwrap();

    let adapter = crate::AdapterIdentity {
        name: "selected".into(),
        class: crate::AdapterClass::Integrated,
        backend: wgpu::Backend::Metal,
        memory: None,
    };
    host.resolve_initial_content(crate::InitialContext {
        adapter: &adapter,
        surface_extent: [64, 32],
        display: None,
        presentable_backends: None,
    })
    .unwrap();
    assert!(host.initial_scene.is_some());
    assert_eq!(host.accepted_generation(), 0);
    assert_eq!(host.ready_generation(), 0);
    assert_eq!(host.render.captures.waiting.front(), Some(&(id, 0, true)));
}

#[test]
fn whole_scene_dependencies_use_candidate_terrain_and_pass_inventory() {
    let source = layered_scene();
    let terrain = source
        .terrain()
        .unwrap()
        .clone()
        .with_streaming_policy(Some(TerrainStreamingPolicy::new(1, 5, 4, 1000).unwrap()));
    let scene = source.with_terrain(Some(Arc::new(terrain))).unwrap();
    let mut host = host(crate::renderer::retained_tests::source());
    let mut content = crate::SceneContent {
        scene,
        camera: crate::tests::START_CAMERA,
        game: crate::GameRendering {
            passes: GamePasses::new().with(Arc::new(ReplacesCameraTerrain)),
            declared: None,
        },
        settings: None,
    };
    let suppressing = || RetainedUpdate::ReplaceScene(Box::new(content.clone()));
    assert!(matches!(
        host.apply_with_pages(suppressing()),
        Err(crate::ViewerError::InvalidOptions(
            "page dependency requires paging"
        ))
    ));
    assert!(matches!(
        host.apply_with_geometry(suppressing()),
        Err(crate::ViewerError::InvalidOptions(
            "geometry dependency requires stock terrain streaming"
        ))
    ));
    assert_eq!(host.accepted_generation(), 0);
    content.game = crate::GameRendering::default();
    host.apply_with_geometry_and_pages(RetainedUpdate::ReplaceScene(Box::new(content)))
        .unwrap();
    assert!(host.scene().terrain().is_none());
    host.publish_front(); // CPU half of an acknowledged renderer exchange.
    assert!(host.render.readiness.page_wait && host.render.readiness.geometry_wait);
    assert_eq!(host.ready_generation(), 0);
    assert!(host.request_capture_with_pages(1).is_ok());
}
