//! Captures read back after later frames render must describe the frame they were taken from.
use super::*;
use crate::{
    CaptureJitter, CaptureOutput, RetainedCaptureObservation, RetainedCaptureProducts,
    RetainedCaptureRecipe, RetainedUpdate,
};

/// Water scene with SSR water receivers, so every native G-buffer product is available.
fn water_scene() -> RenderScene {
    let base = crate::renderer::retained_tests::source();
    let mut water = crate::tests::scene(true)
        .effects()
        .unwrap()
        .water()
        .unwrap()
        .clone();
    water.east_min_millimeters = -2000;
    water.north_min_millimeters = -2000;
    water.east_extent_millimeters = 4000;
    water.north_extent_millimeters = 4000;
    water.height_millimeters = 100;
    water.flow_millimeters_per_second = [700, 300];
    let effects = base
        .effects()
        .unwrap()
        .clone()
        .with_water_bodies(vec![water])
        .unwrap()
        .with_ssr(SceneSsr {
            enabled: true,
            max_steps: 8,
            hit_facing: SceneSsrHitFacing::AnyForWaterReceivers,
            ..Default::default()
        })
        .unwrap();
    RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: base.geometry().clone(),
        terrain: None,
        effects: Some(effects),
    })
    .unwrap()
}

fn water_host() -> RetainedHost {
    RetainedHost::new(
        water_scene(),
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
    .unwrap()
}

/// A rendered state: the water flow time and the camera eye.
#[derive(Clone, Copy)]
struct Look {
    seconds: u64,
    eye: [i64; 3],
}

const LOOKS: [Look; 3] = [
    Look {
        seconds: 0,
        eye: [0, -2000, 2000],
    },
    Look {
        seconds: 3,
        eye: [1200, -1500, 1200],
    },
    Look {
        seconds: 7,
        eye: [-1500, -2500, 2600],
    },
];

fn show(run: &mut WindowlessRetained<'_>, look: Look) {
    run.host_mut()
        .set_render_clock(RenderClock::Fixed(Duration::from_secs(look.seconds)));
    let mut pose = crate::tests::START_CAMERA.pose;
    pose.eye_millimeters = look.eye;
    run.host_mut()
        .apply(RetainedUpdate::Camera {
            pose,
            lens: crate::tests::START_CAMERA.lens,
            convention: crate::tests::START_CAMERA.convention,
        })
        .unwrap();
    // A queued edit closes capture admission until it is published.
    let mut watchdog = CaptureWatchdog::new(run, "camera publication".to_string());
    loop {
        run.frame_settled().unwrap();
        run.poll().unwrap();
        let published = run.host().ready_generation() == run.host().accepted_generation();
        watchdog.check(run, published);
        if published {
            return;
        }
        std::thread::yield_now();
    }
}

fn recipe() -> RetainedCaptureRecipe {
    RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![
            CaptureOutput::Srgb8,
            CaptureOutput::LinearHdr,
            CaptureOutput::Depth,
            CaptureOutput::Normals,
            CaptureOutput::SsrConfidence,
            CaptureOutput::SsrConfidenceWater,
            CaptureOutput::Specular,
        ],
        8 * 1024 * 1024,
    )
    .unwrap()
}

struct Delivered {
    frame: u64,
    time: Duration,
    observation: RetainedCaptureObservation,
    image: Option<RgbaImage>,
    products: Option<RetainedCaptureProducts>,
}

fn delivered(events: &RefCell<Vec<RetainedEvent>>, id: u64) -> Option<Delivered> {
    events.borrow().iter().find_map(|event| match event {
        RetainedEvent::Capture {
            id: actual,
            outcome:
                RetainedCaptureOutcome::Completed {
                    frame,
                    time,
                    observation,
                    image,
                },
            ..
        } if *actual == id => Some(Delivered {
            frame: *frame,
            time: *time,
            observation: (**observation).clone(),
            image: Some(image.clone()),
            products: None,
        }),
        RetainedEvent::Capture {
            id: actual,
            outcome:
                RetainedCaptureOutcome::RecipeCompleted {
                    frame,
                    time,
                    observation,
                    products,
                },
            ..
        } if *actual == id => Some(Delivered {
            frame: *frame,
            time: *time,
            observation: (**observation).clone(),
            image: None,
            products: Some((**products).clone()),
        }),
        _ => None,
    })
}

fn await_capture(
    run: &mut WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
    id: u64,
) -> Delivered {
    let mut watchdog = CaptureWatchdog::new(run, format!("delayed capture {id}"));
    loop {
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
        let result = delivered(events, id);
        watchdog.check(run, result.is_some());
        if let Some(result) = result {
            return result;
        }
        std::thread::yield_now();
    }
}

/// Captures one look with nothing else rendering, as the reference for a delayed capture.
fn undisturbed(
    run: &mut WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
    look: Look,
    plain: bool,
) -> Delivered {
    show(run, look);
    let generation = run.host().accepted_generation();
    let id = if plain {
        run.host_mut().request_capture(generation).unwrap()
    } else {
        run.host_mut()
            .request_capture_recipe(generation, recipe())
            .unwrap()
    };
    submit_frame(run);
    await_capture(run, events, id)
}

/// Frame admission can lag a loaded device, so a frame is retried until one is submitted.
fn submit_frame(run: &mut WindowlessRetained<'_>) {
    let mut watchdog = CaptureWatchdog::new(run, "frame submission".to_string());
    loop {
        let submitted = run.frame_settled().unwrap();
        watchdog.check(run, submitted);
        if submitted {
            return;
        }
        // With every frame slot taken, a slot comes free only when the device is polled.
        run.poll().unwrap();
        std::thread::yield_now();
    }
}

struct Submitted {
    id: u64,
    frame: u64,
    scene: crate::SceneStatistics,
}

/// Submits one capture of each look back to back, then renders more frames in other looks
/// before any readback is polled.
fn submit_all_then_render_on(
    run: &mut WindowlessRetained<'_>,
    plain: bool,
    diagnostic: Option<[[u32; 2]; 2]>,
) -> Vec<Submitted> {
    run.with_renderer(|renderer| renderer.hold_capture_readback(true));
    let mut submitted = Vec::new();
    for look in LOOKS {
        show(run, look);
        let generation = run.host().accepted_generation();
        let id = match (plain, diagnostic) {
            (true, Some(points)) => run
                .host_mut()
                .request_capture_with_display_diagnostic(generation, points)
                .unwrap(),
            (true, None) => run.host_mut().request_capture(generation).unwrap(),
            (false, _) => run
                .host_mut()
                .request_capture_recipe(generation, recipe())
                .unwrap(),
        };
        submit_frame(run);
        let statistics = run.host().statistics().unwrap();
        submitted.push(Submitted {
            id,
            frame: statistics.frame,
            scene: statistics.scene,
        });
    }
    // Later frames move the water and the camera before the readbacks are collected.
    for look in [LOOKS[1], LOOKS[2], LOOKS[0], LOOKS[2]] {
        show(run, look);
        submit_frame(run);
    }
    // The GPU work and its maps are done; only delivery to the host waits.
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    run.with_renderer(|renderer| renderer.hold_capture_readback(false));
    submitted
}

fn assert_frame_identity(delivered: &Delivered, submitted: &Submitted, look: Look) {
    assert_eq!(delivered.frame, submitted.frame);
    assert_eq!(delivered.observation.final_sample.frame, submitted.frame);
    assert_eq!(delivered.observation.scene, submitted.scene);
    assert_eq!(delivered.time, Duration::from_secs(look.seconds));
}

#[test]
fn submit_frame_draws_after_every_frame_slot_was_taken() {
    // This run has its own device, so only the helper can poll it and free a slot.
    let mut driver = Driver::default();
    let mut run = water_host().windowless(&mut driver, None).unwrap();
    let drawn = run.drawn_frames();
    run.fill_frame_slots().unwrap();
    submit_frame(&mut run);
    assert_eq!(run.drawn_frames() - drawn, 1);
    run.shutdown().unwrap();
}

#[test]
fn delayed_ordinary_captures_deliver_the_image_and_diagnostic_of_their_frame() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = water_host().windowless(&mut driver, None).unwrap();
    let references: Vec<_> = LOOKS
        .iter()
        .map(|&look| undisturbed(&mut run, &events, look, true))
        .collect();
    assert!(
        references[0].image != references[1].image && references[1].image != references[2].image,
        "the looks must be distinguishable for this test to detect a later frame"
    );
    let points = [[10, 20], [40, 50]];
    let submitted = submit_all_then_render_on(&mut run, true, Some(points));
    for ((submitted, look), reference) in submitted.iter().zip(LOOKS).zip(&references) {
        let actual = await_capture(&mut run, &events, submitted.id);
        assert_frame_identity(&actual, submitted, look);
        assert_eq!(actual.image, reference.image, "look at {}s", look.seconds);
        let reference_image = reference.image.as_ref().unwrap();
        let signature = actual
            .observation
            .display_diagnostic
            .as_ref()
            .expect("requested display diagnostic")
            .result()
            .unwrap()
            .clone();
        let expected = points.map(|[x, y]| {
            let i = (y as usize * 64 + x as usize) * 4;
            [
                reference_image.pixels[i],
                reference_image.pixels[i + 1],
                reference_image.pixels[i + 2],
            ]
        });
        assert_eq!(signature.samples, expected, "look at {}s", look.seconds);
        assert_eq!(
            actual.observation.display_diagnostic.unwrap().frame(),
            submitted.frame
        );
    }
    run.shutdown().unwrap();
}

#[test]
fn delayed_recipe_captures_with_rcas_off_deliver_the_products_of_their_frame() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = water_host().windowless(&mut driver, None).unwrap();
    let references: Vec<_> = LOOKS
        .iter()
        .map(|&look| undisturbed(&mut run, &events, look, false))
        .collect();
    let products = |delivered: &Delivered| delivered.products.clone().unwrap();
    assert!(
        products(&references[0]).depth != products(&references[1]).depth
            && products(&references[1]).normals != products(&references[2]).normals,
        "the looks must change the G-buffer for this test to detect a later frame"
    );
    assert!(products(&references[0]).ssr_confidence_water.is_some());
    let submitted = submit_all_then_render_on(&mut run, false, None);
    for ((submitted, look), reference) in submitted.iter().zip(LOOKS).zip(&references) {
        let actual = await_capture(&mut run, &events, submitted.id);
        assert_frame_identity(&actual, submitted, look);
        let (actual, reference) = (products(&actual), products(reference));
        assert_eq!(actual.srgb8, reference.srgb8, "{}s srgb8", look.seconds);
        assert_eq!(
            actual.linear_hdr, reference.linear_hdr,
            "{}s hdr",
            look.seconds
        );
        assert_eq!(actual.depth, reference.depth, "{}s depth", look.seconds);
        assert_eq!(
            actual.normals, reference.normals,
            "{}s normals",
            look.seconds
        );
        assert_eq!(
            actual.specular, reference.specular,
            "{}s specular",
            look.seconds
        );
        assert_eq!(
            actual.ssr_confidence, reference.ssr_confidence,
            "{}s ssr confidence",
            look.seconds
        );
        assert_eq!(
            actual.ssr_confidence_water, reference.ssr_confidence_water,
            "{}s water confidence",
            look.seconds
        );
    }
    run.shutdown().unwrap();
}
