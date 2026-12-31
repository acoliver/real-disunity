use super::*;
use crate::{
    CaptureJitter, CaptureOutput, GameRendering, RetainedCaptureOutcome, RetainedCaptureRecipe,
    RetainedEvent, RetainedHost, RetainedInput, RetainedUpdate, SceneContent,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use worldrunner_render_post::{FrameError, FrameFeature};
use worldrunner_render_scene::compositor::{
    GameBuild, GameFeatureFactory, GamePasses, TargetDeclaration, TargetExtent,
};

use crate::renderer::retained_tests::frame_inputs::CameraReader;

#[derive(Default)]
struct Factory {
    targets: Mutex<Vec<wgpu::Texture>>,
    prefixes: Mutex<usize>,
    refusal: Option<&'static str>,
    cameras: Arc<Mutex<Vec<Duration>>>,
}

impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        "scene replacement fixture"
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![
            TargetDeclaration::new(
                "persistent lookup",
                wgpu::TextureFormat::Rgba8Unorm,
                TargetExtent::Fixed([8, 8]),
            )
            .persistent(),
        ]
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        self.targets
            .lock()
            .unwrap()
            .push(context.targets.texture("persistent lookup")?);
        if let Some(reason) = self.refusal {
            return Err(FrameError::UnsupportedEffect(reason));
        }
        Ok(Box::new(CameraReader {
            camera: context.camera.clone(),
            seen: self.cameras.clone(),
        }))
    }

    fn build_depth_prefix(
        &self,
        _: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        *self.prefixes.lock().unwrap() += 1;
        Ok(Some(Box::new(crate::presentation::game_tests::Nothing)))
    }
}

fn rendering(factory: &Arc<Factory>) -> GameRendering {
    GameRendering {
        passes: GamePasses::new().with(factory.clone()),
        declared: None,
    }
}

fn setup(factory: &Arc<Factory>) -> (RetainedHost, Renderer) {
    setup_with_pool(
        factory,
        crate::CapturePoolPolicy::Derived {
            recipes: vec![
                RetainedCaptureRecipe::new(
                    1,
                    1,
                    CaptureJitter::None,
                    false,
                    vec![CaptureOutput::AmbientOcclusion],
                    4 * 1024 * 1024,
                )
                .unwrap(),
            ],
            max_extent: [80, 72],
            headroom_bytes: 512 * 1024,
            granularity_bytes: 1,
            cap_bytes: None,
        },
    )
}

fn setup_with_pool(
    factory: &Arc<Factory>,
    capture_pool: crate::CapturePoolPolicy,
) -> (RetainedHost, Renderer) {
    let mut host = RetainedHost::new(
        source(),
        crate::ViewerOptions {
            size: [64, 64],
            game: rendering(factory),
            capture_pool,
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    renderer.set_clock(crate::RenderClock::Fixed(Duration::ZERO));
    (host, renderer)
}

fn replace(host: &mut RetainedHost, factory: &Arc<Factory>) -> u64 {
    let mut camera = crate::tests::START_CAMERA;
    camera.pose.eye_millimeters[1] -= 1000;
    let scene = source();
    let effects = SceneEffects::new(SceneEffectsParts {
        ssao: Some(worldrunner_render_plan::SceneSsao {
            receiver: worldrunner_render_plan::SceneSsaoReceiver::DepthAwareGather,
            depth_footprint: worldrunner_render_plan::SceneSsaoDepthFootprint::default(),
            kernel: worldrunner_render_plan::SceneSsaoKernel::Hemisphere,
            filter: worldrunner_render_plan::SceneSsaoFilter::DepthAwareBox,
            sample_count: 4,
            bias_millimeters: 1,
            radius_millimeters: 100,
            intensity_micro: 1_000_000,
            horizon_angle_millidegrees: 90_000,
        }),
        ..crate::tests::effects_parts(false)
    })
    .unwrap();
    host.apply(RetainedUpdate::ReplaceScene(Box::new(SceneContent {
        scene: scene
            .with_objects_and_effects(vec![], Some(effects))
            .unwrap(),
        camera,
        game: rendering(factory),
        settings: Some(crate::FrameSettings {
            frame_profile: crate::tests::CLAMP,
            shadows: None,
        }),
    })))
    .unwrap();
    host.accepted_generation()
}

fn capture(host: &mut RetainedHost, renderer: &mut Renderer, generation: u64) -> RgbaImage {
    let id = host.request_capture(generation).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        renderer.render_retained(host).unwrap();
        renderer.drain().unwrap();
        renderer.collect_retained(host).unwrap();
        if let Some(RetainedEvent::Capture {
            id: actual,
            generation: observed,
            outcome: RetainedCaptureOutcome::Completed { image, .. },
        }) = host.take_capture_event()
        {
            assert_eq!((actual, observed), (id, generation));
            return image;
        }

        assert!(Instant::now() < deadline, "capture did not complete");
    }
}

#[test]
fn first_frame_after_scene_replacement_reads_its_selected_time() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let old_factory = Arc::new(Factory::default());
    let new_factory = Arc::new(Factory::default());
    let (mut host, mut renderer) = setup(&old_factory);
    let old_time = Duration::from_secs(1);
    renderer.set_clock(crate::RenderClock::Fixed(old_time));
    renderer.render_retained(&mut host).unwrap();
    let expected = Duration::from_nanos(3_456_789);
    let generation = replace(&mut host, &new_factory);
    assert_eq!(
        outcome(&mut host, &mut renderer),
        RetainedEvent::SceneReplacement {
            generation,
            outcome: crate::SceneReplacementOutcome::Published,
        }
    );
    assert_eq!(host.ready_generation(), generation);
    assert!(new_factory.cameras.lock().unwrap().is_empty());
    renderer.set_clock(crate::RenderClock::Fixed(expected));
    renderer.render_retained(&mut host).unwrap();
    assert_eq!(new_factory.cameras.lock().unwrap().as_slice(), [expected]);
    assert_eq!(old_factory.cameras.lock().unwrap().as_slice(), [old_time]);
}
fn outcome(host: &mut RetainedHost, renderer: &mut Renderer) -> RetainedEvent {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        host.publish_with(renderer).unwrap();
        if let Some(event) = host.take_replacement_event() {
            return event;
        }
        assert!(Instant::now() < deadline, "replacement did not resolve");
        std::thread::yield_now();
    }
}

#[test]
fn capture_holds_scene_and_passes_until_its_last_sample() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for size in [[64, 64], [80, 72]] {
        let a = Arc::new(Factory::default());
        let b = Arc::new(Factory::default());
        let (mut host, mut renderer) = setup(&a);
        host.apply(RetainedUpdate::Ui(crate::retained::opaque_overlay()))
            .unwrap();
        let old = host.accepted_generation();
        let before = capture(&mut host, &mut renderer, old);
        assert_eq!(pixel(&before, [18, 18]), [255, 0, 0, 255]);
        let old_pool = host.capture_pool_bytes();
        let old_target = a.targets.lock().unwrap()[0].clone();
        let recipe = RetainedCaptureRecipe::new(
            1,
            2,
            CaptureJitter::None,
            false,
            vec![CaptureOutput::Srgb8],
            4 * 1024 * 1024,
        )
        .unwrap();
        let id = host.request_capture_recipe(old, recipe).unwrap();
        let generation = replace(&mut host, &b);
        host.request_first_presented_drawable(generation).unwrap();
        renderer.render_retained(&mut host).unwrap();
        renderer.drain().unwrap();
        renderer.collect_retained(&mut host).unwrap();
        assert_drawable_waits_for_capture(&host, old, generation);
        host.input(RetainedInput::Resized(size));
        renderer.resize(size).unwrap();
        host.publish_with(&mut renderer).unwrap();
        assert_eq!(host.ready_generation(), old);
        assert!(b.targets.lock().unwrap().is_empty());
        assert!(a.targets.lock().unwrap().iter().all(|t| *t == old_target));
        renderer.render_retained(&mut host).unwrap();
        renderer.drain().unwrap();
        renderer.collect_retained(&mut host).unwrap();
        assert_held_capture_completed(&mut host, id, old, &before);
        renderer.resize([0, 0]).unwrap();
        host.publish_with(&mut renderer).unwrap();
        assert!(host.take_replacement_event().is_none());
        renderer.resize(size).unwrap();
        assert_eq!(
            outcome(&mut host, &mut renderer),
            RetainedEvent::SceneReplacement {
                generation,
                outcome: crate::SceneReplacementOutcome::Published,
            }
        );
        assert_replacement_factory(&b, &old_target);
        assert_replacement_frame(
            &mut host,
            &mut renderer,
            generation,
            size,
            old_pool,
            &before,
        );
    }
}

fn assert_held_capture_completed(host: &mut RetainedHost, id: u64, old: u64, before: &RgbaImage) {
    let Some(RetainedEvent::Capture {
        id: actual,
        generation: captured,
        outcome: RetainedCaptureOutcome::RecipeCompleted { products, .. },
    }) = host.take_capture_event()
    else {
        panic!("old capture must complete on the held generation");
    };
    assert_eq!((actual, captured), (id, old));
    assert!(host.drawable_events.is_empty());
    let old_sample = products.srgb8.unwrap();
    assert_eq!(old_sample.viewport, before.viewport);
    assert_eq!(pixel(&old_sample, [18, 18]), pixel(before, [18, 18]));
}

fn assert_replacement_factory(factory: &Arc<Factory>, old_target: &wgpu::Texture) {
    assert_eq!(*factory.prefixes.lock().unwrap(), 1);
    assert_ne!(factory.targets.lock().unwrap()[0], *old_target);
}

fn assert_replacement_frame(
    host: &mut RetainedHost,
    renderer: &mut Renderer,
    generation: u64,
    size: [u32; 2],
    old_pool: u64,
    before: &RgbaImage,
) {
    assert_eq!(
        host.view().unwrap().unwrap().eye_millimeters()[1],
        crate::tests::START_CAMERA.pose.eye_millimeters[1] - 1000
    );
    assert!(!renderer.presentation.scheduler.has_temporal_history());
    assert!(host.capture_pool_bytes() > old_pool);
    assert_eq!(host.capture_pool_bytes(), renderer.capture_pool_bytes());
    let after = capture(host, renderer, generation);
    assert_drawable_failed_offscreen(host, generation);
    assert_eq!(
        renderer.temporal_history_reset(),
        crate::TemporalHistoryReset::CameraCut
    );
    // UI positions use the lower-left origin, while capture rows start at the top.
    let red = [18, size[1] as usize - (64 - 18)];
    assert_eq!(pixel(&after, red), [255, 0, 0, 255], "extent {size:?}");
    assert_eq!(renderer.resident.scene_mut().instance_handles().count(), 0);
    if size == [64, 64] {
        assert_ne!(before.pixels, after.pixels);
    }
    assert_eq!([after.viewport.width, after.viewport.height], size);
}

fn assert_drawable_waits_for_capture(host: &RetainedHost, old: u64, generation: u64) {
    assert!(host.render.captures.holds_generation(old));
    assert_eq!(host.render.first_drawable_generation, Some(generation));
    assert!(host.drawable_events.is_empty());
}

fn assert_drawable_failed_offscreen(host: &mut RetainedHost, generation: u64) {
    assert_eq!(
        host.drawable_events.pop_front(),
        Some(RetainedEvent::FirstPresentedDrawable {
            generation,
            outcome: crate::FirstPresentedDrawableOutcome::Failed(
                crate::FirstPresentedDrawableFailure::Offscreen,
            ),
        })
    );
    assert!(host.drawable_events.is_empty());
}

fn pixel(image: &RgbaImage, [x, y]: [usize; 2]) -> [u8; 4] {
    let start = (y * image.viewport.width as usize + x) * 4;
    image.pixels[start..start + 4].try_into().unwrap()
}

#[test]
fn factory_refusal_keeps_old_frame() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let a = Arc::new(Factory::default());
    let (mut host, mut renderer) = setup(&a);
    let before = capture(&mut host, &mut renderer, 0);
    let refusal = Arc::new(Factory {
        refusal: Some("refused scene factory"),
        ..Factory::default()
    });
    let budget = renderer.presentation.scheduler.budget();
    let rejected = replace(&mut host, &refusal);
    host.request_first_presented_drawable(rejected).unwrap();
    let event = outcome(&mut host, &mut renderer);
    assert!(
        matches!(
            &event,
            RetainedEvent::SceneReplacement {
                generation,
                outcome: crate::SceneReplacementOutcome::Rejected { reason },
            } if *generation == rejected && reason.contains("refused scene factory")
        ),
        "{event:?}"
    );
    assert_eq!(
        host.drawable_events.pop_front(),
        Some(RetainedEvent::FirstPresentedDrawable {
            generation: rejected,
            outcome: crate::FirstPresentedDrawableOutcome::Failed(
                crate::FirstPresentedDrawableFailure::Superseded,
            ),
        })
    );
    assert_eq!(host.ready_generation(), 0);
    assert_eq!(renderer.presentation.scheduler.budget(), budget);
    assert_eq!(capture(&mut host, &mut renderer, 0), before);
    assert!(
        host.drawable_events.is_empty(),
        "exactly one event was queued"
    );
    let accepted = replace(&mut host, &a);
    assert!(accepted > rejected);
    assert_eq!(
        outcome(&mut host, &mut renderer),
        RetainedEvent::SceneReplacement {
            generation: accepted,
            outcome: crate::SceneReplacementOutcome::Published,
        }
    );
    assert_ne!(capture(&mut host, &mut renderer, accepted), before);
}

#[test]
fn replacement_admission_uses_device_census_when_host_capture_pool_exceeds_default_cap() {
    const GIB: u64 = 1024 * 1024 * 1024;
    const HOST_POOL: u64 = GIB + 512 * 1024 * 1024;
    const RETRY_HEADROOM: u64 = 8 * 1024 * 1024;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let old_factory = Arc::new(Factory::default());
    let new_factory = Arc::new(Factory::default());
    let (mut host, mut renderer) =
        setup_with_pool(&old_factory, crate::CapturePoolPolicy::Fixed(HOST_POOL));
    assert_eq!(host.capture_pool_bytes(), HOST_POOL);
    assert_eq!(renderer.capture_pool_bytes(), HOST_POOL);
    assert!(host.capture_pool_bytes() > GIB);

    let census = renderer.context.submission().census().clone();
    let live = u64::try_from(census.snapshot().total()).unwrap();
    census.set_capacity(live);
    let refused_generation = replace(&mut host, &new_factory);
    let refused = outcome(&mut host, &mut renderer);
    assert!(
        matches!(
            &refused,
            RetainedEvent::SceneReplacement {
                generation,
                outcome: crate::SceneReplacementOutcome::Rejected { reason },
            } if *generation == refused_generation
                && reason.contains("device memory are free")
                && !reason.contains("budget is")
        ),
        "expected a device-census refusal, got {refused:?}"
    );
    assert_eq!(host.ready_generation(), 0);
    assert_eq!(host.capture_pool_bytes(), HOST_POOL);
    assert_eq!(renderer.capture_pool_bytes(), HOST_POOL);
    // Drawing the old scene also needs room for frame-local allocations.
    census.set_capacity(live + RETRY_HEADROOM);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    let accepted_generation = replace(&mut host, &new_factory);
    assert!(accepted_generation > refused_generation);
    assert_eq!(
        outcome(&mut host, &mut renderer),
        RetainedEvent::SceneReplacement {
            generation: accepted_generation,
            outcome: crate::SceneReplacementOutcome::Published,
        }
    );
    assert_eq!(host.ready_generation(), accepted_generation);
    assert_eq!(host.capture_pool_bytes(), HOST_POOL);
    assert_eq!(renderer.capture_pool_bytes(), HOST_POOL);
    assert!(HOST_POOL > live + RETRY_HEADROOM);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
}

#[test]
fn a_scene_replacement_over_census_capacity_keeps_the_old_scene() {
    const RETRY_HEADROOM: u64 = 8 * 1024 * 1024;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let factory = Arc::new(Factory::default());
    let (mut host, mut renderer) = setup(&factory);
    let census = renderer.context.submission().census().clone();
    let live = u64::try_from(census.snapshot().total()).unwrap();
    census.set_capacity(live);

    let rejected = replace(&mut host, &factory);
    let event = outcome(&mut host, &mut renderer);
    assert!(
        matches!(
            &event,
            RetainedEvent::SceneReplacement {
                generation,
                outcome: crate::SceneReplacementOutcome::Rejected { reason },
            } if *generation == rejected
                && reason.contains("device memory are free")
                && !reason.contains("budget is")
        ),
        "{event:?}"
    );
    assert_eq!(host.ready_generation(), 0);
    census.set_capacity(live + RETRY_HEADROOM);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
}
