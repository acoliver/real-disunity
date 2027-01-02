use crate::renderer::game_screen::ViewMisses;
use crate::renderer::retained_tests::frame_inputs::{ExtentProbe, camera_game};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use worldrunner_render_post::FrameConfig;

mod frame_records;
mod game_edits;
mod native_rcas;
mod pool;
mod screen;

fn primed_page_scene(game: crate::GameRendering) -> (RetainedHost, Renderer) {
    let mut host = RetainedHost::new(
        crate::retained::layered_scene(),
        crate::ViewerOptions {
            size: [64, 64],
            game,
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
    (host, renderer)
}

fn invalidate_only_page(host: &RetainedHost, renderer: &mut Renderer) -> SceneView {
    let view = host.view().unwrap().unwrap();
    assert!(renderer.view_pages_ready(&view).unwrap());
    renderer
        .resident
        .scene_mut()
        .invalidate_terrain_pages([0.0; 2], [1.0; 2]);
    assert!(!renderer.view_pages_ready(&view).unwrap());
    view
}

/// Start a ready page-dependent capture and invalidate its only page before the first sample.
fn capture_with_invalidated_page() -> (RetainedHost, Renderer, u64, SceneView) {
    capture_with_invalidated_page_game(crate::GameRendering::default())
}

fn capture_with_invalidated_page_game(
    game: crate::GameRendering,
) -> (RetainedHost, Renderer, u64, SceneView) {
    let (mut host, mut renderer) = primed_page_scene(game);

    let id = host
        .request_capture_recipe(0, recipe(1, 2, CaptureJitter::None).with_page_dependency())
        .unwrap();
    // A queued recipe can only start with its dependencies ready. Invalidate the sole
    // terrain page after startup so the active recipe sees a real residency miss.
    host.stage_render();
    assert_eq!(
        renderer.start_queued_recipe(&mut host.render).unwrap(),
        Some(true)
    );
    host.apply_render_effects();
    let view = invalidate_only_page(&host, &mut renderer);

    (host, renderer, id, view)
}

#[test]
fn accumulated_capture_offscreen_packet_is_handed_off_during_capture_page_warmup() {
    use crate::renderer::retained_tests::offscreen::{clearing_operations, is_cleared};

    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut host, mut renderer, id, view) = capture_with_invalidated_page();
    let device = renderer.context.device().clone();
    let authority = renderer.context.submission().clone();
    let (operations, image, _runtime) = clearing_operations(&device, &authority);
    host.offer_program_entries(operations);
    let serial = authority.submitted_serial();

    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    assert_eq!(authority.submitted_serial(), serial + 1);
    let active = renderer.streaming.captures.active.as_ref().unwrap();
    assert_eq!((active.id, active.sample), (id, 0));
    assert!(
        active.pending.is_none(),
        "warm-up produced no capture sample"
    );
    assert!(
        host.render
            .captures
            .waiting
            .iter()
            .any(|request| request.0 == id)
    );
    assert_eq!(host.render.captures.submitted_sample, None);
    renderer.drain().unwrap();
    assert!(renderer.view_pages_ready(&view).unwrap());
    assert!(
        host.queued_offscreen_for_test().is_none(),
        "the warm-up frame took the packet"
    );
    assert!(is_cleared(&image.bytes(&device)));
}

#[test]
fn recipe_warmup_and_sample_use_the_pending_sample_time() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut host, mut renderer, _, _) = capture_with_invalidated_page_game(camera_game(&seen));
    seen.lock().unwrap().clear();
    let expected = {
        let active = renderer.streaming.captures.active.as_mut().unwrap();
        active.time = Duration::from_secs(2);
        active.recipe.advance_clock = true;
        active.recipe.subframe_time(active.time, active.sample)
    };
    renderer.frame_time = Duration::from_secs(99);
    renderer
        .presentation
        .scheduler
        .set_frame_time(renderer.frame_time);

    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    assert_eq!(renderer.frame_time, expected, "warm-up frame time");
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [expected],
        "warm-up pass camera"
    );
    renderer.drain().unwrap();

    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    assert_eq!(renderer.frame_time, expected, "drawn sample time");
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [expected, expected],
        "sample pass camera"
    );
}

#[test]
fn advancing_recipe_samples_lend_each_subframe_time_to_the_game_pass() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut host, mut renderer, _, _) = capture_with_invalidated_page_game(camera_game(&seen));
    seen.lock().unwrap().clear();
    let base = Duration::from_secs(3);
    {
        let active = renderer.streaming.captures.active.as_mut().unwrap();
        active.time = base;
        active.recipe.advance_clock = true;
    }
    let expected = [base, base, base + Duration::from_nanos(1_000_000_000 / 60)];
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    renderer.drain().unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    assert_eq!(seen.lock().unwrap().as_slice(), expected);
}
#[test]
fn depth_fitted_recipe_then_ordinary_frame_and_plain_capture_keep_frame_identity() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut host = RetainedHost::new(
        crate::renderer::sdsm_tests::fitted_scene(),
        crate::ViewerOptions {
            size: [64, 64],
            shadows: Some(crate::renderer::retained_tests::shadow_settings()),
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let id = host
        .request_capture_recipe(0, recipe(1, 2, CaptureJitter::Halton23))
        .unwrap();
    let mut source = None;
    for frame in 0..2 {
        assert!(renderer.render_retained(&mut host).unwrap().is_none());
        assert_eq!(renderer.streaming.captures.next_frame(), frame + 1);
        if frame == 0 {
            source = Some(renderer.resident.scene_mut().statistics());
        }
        renderer.drain().unwrap();
        renderer.collect_retained(&mut host).unwrap();
    }
    assert_recipe_observation(&mut host, id, &source.unwrap());
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(renderer.streaming.captures.next_frame(), 3);
    renderer.drain().unwrap();
    let plain = host.request_capture(0).unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(renderer.streaming.captures.next_frame(), 4);
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    assert!(
        matches!(host.take_capture_event(), Some(RetainedEvent::Capture {
        id: actual, outcome: RetainedCaptureOutcome::Completed { frame: 3, .. }, ..
    }) if actual == plain)
    );
    let crate::renderer::Resident::Shadowed(scene) = &renderer.resident else {
        panic!("shadow resident");
    };
    let fit = scene.last_depth_fit().unwrap();
    assert_eq!((fit.source_frame, fit.adopted_frame), (3, 3));
}

#[test]
fn retained_hdr_reserves_recipe_storage_at_startup_and_preserves_it_across_resize() {
    // A windowless renderer starts from its own host: renderer creation consumes the
    // generation-zero snapshot, so a second renderer cannot be built from the first's host.
    let mut host = RetainedHost::new(
        crate::renderer::retained_tests::source(),
        crate::ViewerOptions {
            size: [64, 64],
            render_clock: RenderClock::Fixed(Duration::ZERO),
            game: crate::GameRendering::default(),
            frame_profile: crate::FrameProfile::Hdr {
                samples: 1,
                tone_map: crate::ToneMap::Reinhard,
            },
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let inventory = |renderer: &Renderer| {
        renderer
            .presentation
            .scheduler
            .configuration()
            .additional
            .validate(&renderer.context.device().limits())
            .unwrap()
    };
    let reserved = inventory(&renderer);
    let generation = renderer.presentation.scheduler.generation();
    let ordinary = 4 * 256 * 64 + 3 * 64 * 64 * 4;
    assert_eq!(reserved, ordinary + 256 * 1024 * 1024);
    host.request_capture_recipe(0, recipe(1, 2, CaptureJitter::None))
        .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    assert_eq!(inventory(&renderer), ordinary + 256 * 1024 * 1024);
    assert_eq!(renderer.presentation.scheduler.generation(), generation);
    renderer.drain().unwrap();
    renderer
        .presentation
        .resize(
            &renderer.context,
            Viewport {
                width: 96,
                height: 64,
            },
            Viewport {
                width: 96,
                height: 64,
            },
        )
        .unwrap();
    assert_eq!(
        inventory(&renderer),
        4 * 512 * 64 + 3 * 96 * 64 * 4 + 256 * 1024 * 1024
    );
}

use super::*;
use crate::{
    CaptureJitter, CaptureOutput, RenderClock, RetainedCaptureOutcome, RetainedCaptureProducts,
    RetainedEvent,
};

fn setup() -> (RetainedHost, Renderer) {
    let mut host = RetainedHost::new(
        crate::renderer::retained_tests::source(),
        crate::ViewerOptions {
            size: [64, 64],
            render_clock: RenderClock::Fixed(Duration::ZERO),
            game: crate::GameRendering::default(),
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    renderer.set_clock(RenderClock::Fixed(Duration::ZERO));
    (host, renderer)
}
fn recipe(factor: u32, samples: u32, jitter: CaptureJitter) -> RetainedCaptureRecipe {
    RetainedCaptureRecipe::new(
        factor,
        samples,
        jitter,
        false,
        vec![CaptureOutput::Srgb8],
        4 * 1024 * 1024,
    )
    .unwrap()
}
fn completed(
    host: &mut RetainedHost,
    renderer: &mut Renderer,
    recipe: RetainedCaptureRecipe,
) -> RetainedCaptureProducts {
    let id = host.request_capture_recipe(0, recipe).unwrap();
    await_capture(host, renderer, id)
}
fn await_capture(
    host: &mut RetainedHost,
    renderer: &mut Renderer,
    id: u64,
) -> RetainedCaptureProducts {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let _ = renderer.render_retained(host).unwrap();
        renderer.poll().unwrap();
        renderer.collect_retained(host).unwrap();
        if let Some(RetainedEvent::Capture {
            id: actual,
            outcome: RetainedCaptureOutcome::RecipeCompleted { products, .. },
            ..
        }) = host.take_capture_event()
        {
            assert_eq!(id, actual);
            return *products;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
}
#[test]
fn recipe_sample_output_stays_counted_until_its_frame_completes() {
    let (mut host, mut renderer) = setup();
    host.request_capture_recipe(0, recipe(1, 2, CaptureJitter::None))
        .unwrap();
    assert_recipe_output_lifetime(&mut host, &mut renderer, "recipe sample");
}

#[test]
fn recipe_page_warmup_output_stays_counted_until_its_frame_completes() {
    let (mut host, mut renderer, _, _) = capture_with_invalidated_page();
    assert_recipe_output_lifetime(&mut host, &mut renderer, "page warm-up");
}

fn assert_recipe_output_lifetime(host: &mut RetainedHost, renderer: &mut Renderer, path: &str) {
    let census = renderer.context.submission().census().clone();
    let before = super::super::super::budget_tests::retained_output_bytes(&census);
    let size = host.view().unwrap().unwrap().viewport();
    let (send, receive) = std::sync::mpsc::channel();
    let submission = renderer.context.submission().clone();
    renderer.test_hooks.before_recipe_submit(move |device| {
        submission.wait_submitted().unwrap();
        send.send(worldrunner_render_gpu::test_support::HeldPoller::start(
            device,
        ))
        .unwrap();
    });
    let result = renderer.render_retained(host).unwrap();
    let held = receive.recv().unwrap();
    let in_flight = super::super::super::budget_tests::retained_output_bytes(&census);
    let releaser = held.release_after(Duration::ZERO);
    releaser.join().unwrap();
    held.join();
    assert!(result.is_none(), "{path} should submit a recipe-only frame");
    assert_eq!(
        in_flight,
        before + u64::from(size.width) * u64::from(size.height) * 4,
        "{path} keeps its submitted recipe target charged in flight"
    );
    renderer.drain().unwrap();
    assert_eq!(
        super::super::super::budget_tests::retained_output_bytes(&census),
        before,
        "{path} releases the recipe target after completion"
    );
}

fn direct(renderer: &mut Renderer, view: &SceneView, time: Duration) -> RetainedCaptureProducts {
    let size = view.viewport();
    let mut ready = renderer
        .execution
        .acquire_capture(
            &renderer.context,
            [size.width, size.height],
            renderer.presentation.output_format(),
        )
        .unwrap()
        .unwrap();
    renderer
        .presentation
        .resize(&renderer.context, size, size)
        .unwrap();
    renderer.resident.select_frame_slot(ready.admission.slot());
    renderer
        .presentation
        .scheduler
        .select_frame_slot(ready.admission.slot());
    renderer.presentation.scheduler.set_frame_time(time);
    let output = ready
        .frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let mut image = Products::new(
        &renderer.context,
        crate::renderer::execution::OutputShape::of(&ready.frame.texture),
        renderer.presentation.scheduler.targets().texture(),
        &[CaptureOutput::Srgb8],
        None,
    )
    .unwrap();
    let prepared = renderer
        .encode_frame(
            view,
            &mut None,
            crate::renderer::target::FrameTarget {
                view: &output,
                lease: Some(&ready.frame.lease),
                presents: false,
            },
            Some(&mut image),
            ViewMisses::default(),
        )
        .unwrap();
    ready.frame.detach_owner();
    renderer
        .execution
        .submit_capture(ready, prepared)
        .unwrap()
        .wait(renderer.context.device())
        .unwrap();
    renderer.streaming.captures.advance_frame();
    image.begin().unwrap();
    loop {
        renderer.poll().unwrap();
        if let Some(products) = image.try_read().unwrap() {
            return products;
        }
        std::thread::yield_now();
    }
}
#[test]
fn supersample_two_equals_exact_box_of_double_resolution_render() {
    let (mut host, mut renderer) = setup();
    let actual = completed(&mut host, &mut renderer, recipe(2, 1, CaptureJitter::None));
    let large = host
        .view()
        .unwrap()
        .unwrap()
        .with_raster_sample(
            Viewport {
                width: 128,
                height: 128,
            },
            [0.0; 2],
        )
        .unwrap();
    let reference = direct(&mut renderer, &large, Duration::ZERO).srgb8.unwrap();
    let mut expected = Vec::new();
    for y in 0..64 {
        for x in 0..64 {
            for c in 0..4 {
                let mut sum = 0_u32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        sum +=
                            u32::from(reference.pixels[((y * 2 + dy) * 128 + x * 2 + dx) * 4 + c]);
                    }
                }
                expected.push(u8::try_from((sum + 2) / 4).unwrap());
            }
        }
    }
    assert_eq!(actual.srgb8.unwrap().pixels, expected);
}
#[test]
fn temporal_is_deterministic_and_uses_declared_projection_sequence() {
    let (mut host, mut renderer) = setup();
    let recipe = recipe(1, 4, CaptureJitter::Halton23);
    let first = completed(&mut host, &mut renderer, recipe.clone());
    assert_eq!(first, completed(&mut host, &mut renderer, recipe.clone()));
    let view = host.view().unwrap().unwrap();
    let mut sum = Accumulation::new(view.viewport(), &recipe);
    for (sample, expected) in [
        [0.0, -1.0 / 6.0],
        [-0.25, 1.0 / 6.0],
        [0.25, -7.0 / 18.0],
        [-0.375, -1.0 / 18.0],
    ]
    .into_iter()
    .enumerate()
    {
        let jitter = recipe.jitter_offset(u32::try_from(sample).unwrap());
        for c in 0..2 {
            assert!((jitter[c] - expected[c]).abs() < 0.000_001);
        }
        let shifted = view.with_raster_sample(view.viewport(), jitter).unwrap();
        let point = glam::Vec3::ZERO;
        let before = view.resolved_view().world_to_screen(point).unwrap();
        let after = shifted.resolved_view().world_to_screen(point).unwrap();
        assert!((after.x - before.x - jitter[0]).abs() < 0.000_01);
        assert!((after.y - before.y - jitter[1]).abs() < 0.000_01);
        sum.add(&direct(&mut renderer, &shifted, Duration::ZERO))
            .unwrap();
    }
    assert_eq!(first, sum.finish().unwrap());
}
#[test]
fn cancellation_during_accumulation_preserves_request_and_drops_no_completion() {
    let (mut host, mut renderer) = setup();
    let id = host
        .request_capture_recipe(0, recipe(2, 4, CaptureJitter::Halton23))
        .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    assert!(renderer.streaming.captures.active.is_some());
    assert!(host.render.captures.waiting.iter().any(|r| r.0 == id));
    host.render.captures.cancel();
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    assert!(renderer.streaming.captures.active.is_none());
    assert!(
        matches!(host.take_capture_event(), Some(RetainedEvent::Capture { id: actual, outcome: RetainedCaptureOutcome::Cancelled, .. }) if actual == id)
    );
    assert!(host.take_capture_event().is_none());
}
#[test]
fn subframe_clock_is_fixed_or_advances_at_declared_sixty_hertz() {
    let fixed = recipe(1, 4, CaptureJitter::None);
    let mut moving = fixed.clone();
    moving.advance_clock = true;
    let base = Duration::from_secs(3);
    for sample in 0..4 {
        assert_eq!(fixed.subframe_time(base, sample), base);
        assert_eq!(
            moving.subframe_time(base, sample),
            base + Duration::from_nanos(u64::from(sample) * 1_000_000_000 / 60)
        );
    }
}

#[test]
fn hdr_upscaled_accumulation_uses_full_resolution_and_restores_plain_render_scale() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let probe = Arc::new(ExtentProbe::default());
    let scaled = FrameConfig::new([64, 64], wgpu::TextureFormat::Rgba16Float, 4)
        .with_render_extent([32, 32]);
    // A windowless renderer starts from its own host: renderer creation consumes the
    // generation-zero snapshot, so a second renderer cannot be built from the first's host.
    let mut host = RetainedHost::new(
        crate::renderer::retained_tests::source(),
        crate::ViewerOptions {
            size: [64, 64],
            render_clock: RenderClock::Fixed(Duration::ZERO),
            game: probe.game(),
            frame_profile: crate::FrameProfile::HdrUpscaled {
                samples: 4,
                tone_map: crate::ToneMap::Reinhard,
                scale: worldrunner_render_plan::post::RenderScale::new(500_000).unwrap(),
                upscale: worldrunner_render_plan::post::UpscaleSettings {
                    mode: worldrunner_render_plan::post::UpscaleMode::Easu,
                    sharpness: None,
                },
            },
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    renderer.set_clock(RenderClock::Fixed(Duration::ZERO));
    probe.check_generations(&[scaled]);
    let recipe = RetainedCaptureRecipe::new(
        2,
        2,
        CaptureJitter::Halton23,
        false,
        vec![CaptureOutput::Srgb8, CaptureOutput::LinearHdr],
        4 * 1024 * 1024,
    )
    .unwrap();
    let result = completed(&mut host, &mut renderer, recipe);
    assert_eq!(
        result.linear_hdr.unwrap().viewport,
        Viewport {
            width: 64,
            height: 64
        }
    );
    // The render call that collects the last sample also draws an ordinary frame, so the plain
    // size may be back before this call. Only the order of the two generations is fixed.
    host.request_capture(0).unwrap();
    let _ = renderer.render_retained(&mut host).unwrap();
    assert_eq!(renderer.presentation.targets.color.texture().width(), 32);
    let supersampled = FrameConfig::new([128, 128], wgpu::TextureFormat::Rgba16Float, 4);
    probe.check_generations(&[supersampled, scaled]);
}

fn windy_scene() -> worldrunner_render_plan::RenderScene {
    use worldrunner_render_plan::*;
    let base = crate::renderer::retained_tests::source();
    let material = base.resources().materials()[0]
        .with_features(SceneMaterialFeatures {
            tint: SceneTint::WHITE,
            ambient_occlusion: SceneAmbientOcclusion::UNOCCLUDED,
            wind: Some(
                SceneWind::new(SceneDirection::new([1_000_000, 0, 0]).unwrap(), 500, 100, 0)
                    .unwrap(),
            ),
            layer: None,
            translucency: None,
        })
        .unwrap();
    RenderScene::new(SceneParts {
        resources: SceneResources::new(base.resources().textures().to_vec(), vec![material])
            .unwrap(),
        geometry: base.geometry().clone(),
        terrain: None,
        effects: base.effects().cloned(),
    })
    .unwrap()
}
#[test]
fn advancing_clock_matches_rendered_subframe_times_and_changes_wind() {
    let mut host = RetainedHost::new(
        windy_scene(),
        crate::ViewerOptions {
            size: [64, 64],
            render_clock: RenderClock::Fixed(Duration::ZERO),
            game: crate::GameRendering::default(),
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    renderer.set_clock(RenderClock::Fixed(Duration::ZERO));
    let fixed = recipe(1, 4, CaptureJitter::None);
    let mut moving = fixed.clone();
    moving.advance_clock = true;
    let baseline = completed(&mut host, &mut renderer, fixed);
    let result = completed(&mut host, &mut renderer, moving.clone());
    let view = host.view().unwrap().unwrap();
    let mut expected = Accumulation::new(view.viewport(), &moving);
    for sample in 0..4 {
        expected
            .add(&direct(
                &mut renderer,
                &view,
                moving.subframe_time(Duration::ZERO, sample),
            ))
            .unwrap();
    }
    assert_eq!(result, expected.finish().unwrap());
    assert_ne!(result, baseline);
    assert_eq!(result, completed(&mut host, &mut renderer, moving));
}

#[test]
fn temporal_accumulation_pins_generation_until_last_sample() {
    let (mut host, mut renderer) = setup();
    host.request_capture_recipe(0, recipe(1, 4, CaptureJitter::Halton23))
        .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    host.apply(crate::RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    for _ in 0..3 {
        renderer.drain().unwrap();
        renderer.poll().unwrap();
        renderer.collect_retained(&mut host).unwrap();
        assert_eq!(host.ready_generation(), 0);
        assert!(host.render.captures.holds_generation(0));
        assert!(renderer.render_retained(&mut host).unwrap().is_none());
    }
    renderer.drain().unwrap();
    renderer.poll().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    assert!(!host.render.captures.holds_generation(0));
    let _ = renderer.render_retained(&mut host).unwrap();
    assert_eq!(host.ready_generation(), 1);
}

#[test]
fn accumulated_capture_freezes_left_handed_camera_across_queued_edit_and_resize() {
    let mut options = crate::tests::options();
    options.size = [64, 64];
    options.render_clock = RenderClock::Fixed(Duration::ZERO);
    options.camera_convention = worldrunner_camera::ViewConvention {
        handedness: worldrunner_camera::ViewHandedness::DirectXLeftHanded,
    };
    let mut host =
        RetainedHost::new(crate::renderer::retained_tests::terrain_source(), options).unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let fixed = recipe(2, 2, CaptureJitter::None);
    let reference = completed(&mut host, &mut renderer, fixed.clone());
    host.request_capture_recipe(0, fixed).unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    host.apply(crate::RetainedUpdate::Camera {
        pose: host.options.pose,
        lens: host.options.camera,
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
    })
    .unwrap();
    host.input(crate::RetainedInput::Resized([48, 32]));
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    let Some(RetainedEvent::Capture {
        generation: 0,
        outcome: RetainedCaptureOutcome::RecipeCompleted { products, .. },
        ..
    }) = host.take_capture_event()
    else {
        panic!("fixed capture");
    };
    assert_eq!(*products, reference);
    assert_eq!(
        products.srgb8.unwrap().viewport,
        Viewport {
            width: 64,
            height: 64
        }
    );
    assert_eq!(host.ready_generation(), 0);
}

fn assert_recipe_observation(
    host: &mut RetainedHost,
    id: u64,
    source: &worldrunner_render_scene::draw::SceneStatistics,
) {
    let Some(RetainedEvent::Capture {
        id: actual,
        outcome:
            RetainedCaptureOutcome::RecipeCompleted {
                frame: 0,
                observation,
                ..
            },
        ..
    }) = host.take_capture_event()
    else {
        panic!("recipe completion");
    };
    assert_eq!(actual, id);
    assert_eq!(&observation.scene, source);
}

#[test]
fn geometry_recipe_observations_match_first_source_sample() {
    let base = crate::renderer::retained_tests::terrain_source();
    let terrain = base.terrain().unwrap().clone().with_streaming_policy(Some(
        worldrunner_render_plan::TerrainStreamingPolicy::new(1, 9, 4, 1000).unwrap(),
    ));
    let scene = base
        .with_terrain(Some(std::sync::Arc::new(terrain)))
        .unwrap();
    let mut host = RetainedHost::new(
        scene,
        crate::ViewerOptions {
            size: [64, 64],
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let id = host
        .request_capture_recipe(0, recipe(1, 2, CaptureJitter::Halton23))
        .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    let first = renderer.resident.scene_mut().statistics();
    assert!(matches!(
        first.terrain_geometry,
        Some(crate::TerrainGeometryStatistics::Streaming(_))
    ));
    renderer.drain().unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    assert_recipe_observation(&mut host, id, &first);
}
