use super::{Driver, host};
use crate::RetainedEvent;
use std::cell::RefCell;

#[test]
fn windowless_startup_refuses_an_undersized_presentation_before_driver_updates() {
    let mut host = host(crate::renderer::retained_tests::source());
    host.census_capacity_override = Some(1);
    let mut driver = Driver::default();

    let result = host.windowless(&mut driver, None);

    let refusal = result
        .as_ref()
        .err()
        .and_then(crate::ViewerError::capacity_refusal);
    let configuration_refusal = matches!(
        &result,
        Err(crate::ViewerError::Configuration(
            worldrunner_render_gpu::configuration::ConfigurationError::Memory(_)
        ))
    );
    drop(result);
    assert!(
        refusal.is_some_and(|(required, available)| required > available && available == 1)
            && configuration_refusal,
        "startup should refuse the first presentation allocation against the full budget"
    );
    assert_eq!(
        driver.ticks.get(),
        0,
        "startup refusal must precede driver updates"
    );
}

#[test]
fn windowless_startup_runs_the_driver_when_the_presentation_fits() {
    let mut driver = Driver::default();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();

    assert!(run.frame_settled().unwrap());
    run.shutdown().unwrap();
    drop(run);
    assert!(
        driver.ticks.get() > 0,
        "an admitted presentation should run the driver"
    );
}

#[test]
fn windowless_statistics_track_the_census_after_resize() {
    let mut driver = Driver::default();

    let mut host = host(crate::renderer::retained_tests::source());
    host.options.window_size_unit = crate::WindowSizeUnit::Physical;
    let mut run = host.windowless(&mut driver, None).unwrap();
    // The drain completes the frame that still used the replaced targets; the next frame
    // collects them before its statistics are taken.
    let [first, larger, restored] = [None, Some([128, 96]), Some([64, 64])].map(|size| {
        if let Some(size) = size {
            run.resize(size).unwrap();
        }
        assert!(run.frame_settled().unwrap());
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        assert!(run.frame_settled().unwrap());
        run.host().statistics().unwrap().resident_bytes.total()
    });
    assert!(first > 0);
    assert!(
        larger > first,
        "resize should increase census bytes: {first} -> {larger}"
    );
    assert_eq!(
        restored, first,
        "returning to the original extent should release replaced allocations"
    );
    run.shutdown().unwrap();
}

#[test]
fn windowless_resize_refusal_closes_the_run() {
    let mut driver = Driver::default();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    let size = run.host().size();
    let census = run.with_renderer(|renderer| renderer.census_for_test().clone());
    let before = census.snapshot();
    let capacity = u64::try_from(before.total()).unwrap();
    census.set_capacity(capacity);
    assert_eq!(census.free(), Some(0));

    let unchanged = run.resize(size);

    assert!(
        unchanged.is_ok(),
        "an identical physical resize needs no spare capacity: {unchanged:?}"
    );
    assert!(!run.is_closed());
    assert_eq!(census.snapshot(), before);
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();

    run.with_renderer(move |renderer| renderer.set_census_capacity_for_test(capacity + 1));
    let result = run.resize([2048, 2048]);

    assert!(
        matches!(result, Err(refusal) if refusal.capacity_refusal().is_some()),
        "oversized resize should return a typed capacity refusal"
    );
    assert!(run.is_closed(), "a failed run operation closes the run");
}

fn resize_and_limit(
    run: &mut crate::WindowlessRetained<'_>,
    size: [u32; 2],
) -> (u64, crate::CensusSnapshot) {
    run.resize(size).unwrap();
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    let census = run.with_renderer(|renderer| renderer.census_for_test().clone());
    let before = census.snapshot();
    let capacity = u64::try_from(before.total()).unwrap();
    census.set_capacity(capacity);
    (capacity, before)
}

fn frame_refusals(events: &RefCell<Vec<RetainedEvent>>) -> Vec<(u64, u64)> {
    events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            RetainedEvent::FrameRefused {
                required,
                available,
            } => Some((*required, *available)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_frame_refused_for_memory_keeps_the_run_open_and_retries_at_the_new_size() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    run.host_mut()
        .apply(crate::RetainedUpdate::Camera {
            convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
            pose: crate::tests::START_CAMERA,
            lens: crate::tests::options().camera,
        })
        .unwrap();
    let generation = run.host().accepted_generation();
    let (capacity, before) = resize_and_limit(&mut run, [128, 96]);
    let frames = run.drawn_frames();
    let event_count = events.borrow().len();

    assert!(!run.frame_settled().unwrap());

    assert!(!run.is_closed());
    assert_eq!(run.drawn_frames(), frames);
    assert_eq!(run.host().published_generation(), 0);
    assert_eq!(run.host().accepted_generation(), generation);
    assert_eq!(
        run.with_renderer(|renderer| renderer.census_for_test().snapshot()),
        before
    );
    let refusals = frame_refusals(&events);
    assert_eq!(refusals.len(), 1);
    assert!(refusals[0].0 > refusals[0].1);
    assert_eq!(refusals[0].1, capacity);
    assert!(!events.borrow()[event_count..].iter().any(|event| matches!(
        event,
        RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. }
    )));

    assert!(!run.frame_settled().unwrap());
    assert_eq!(frame_refusals(&events).len(), 1);
    assert!(!run.is_closed());
    assert_eq!(
        run.with_renderer(|renderer| renderer.census_for_test().snapshot()),
        before
    );

    run.with_renderer(|renderer| renderer.set_census_capacity_for_test(u64::MAX));
    assert!(run.frame_settled().unwrap());
    assert_eq!(run.host().view().unwrap().unwrap().viewport.width, 128);
    assert_eq!(run.host().published_generation(), generation);
    assert!(!run.is_closed());
    run.shutdown().unwrap();
}

#[test]
fn a_drawn_frame_ends_the_refusal_run() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    let (_, _) = resize_and_limit(&mut run, [128, 96]);
    assert!(!run.frame_settled().unwrap());
    assert_eq!(frame_refusals(&events).len(), 1);

    run.with_renderer(|renderer| renderer.set_census_capacity_for_test(u64::MAX));
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    let (_, _) = resize_and_limit(&mut run, [160, 112]);
    assert!(!run.frame_settled().unwrap());

    let refusals = frame_refusals(&events);
    assert_eq!(refusals.len(), 2);
    assert!(
        refusals
            .iter()
            .all(|(required, available)| required > available)
    );
    assert!(!run.is_closed());
    run.shutdown().unwrap();
}

#[test]
fn windowless_statistics_report_resident_bytes_by_class() {
    use crate::ResourceClass;
    let mut driver = Driver::default();
    let host = host(crate::renderer::retained_tests::source());
    let mut run = host.windowless(&mut driver, None).unwrap();
    assert!(run.frame_settled().unwrap());
    let resident = run.host().statistics().unwrap().resident_bytes.clone();
    // The scene's placements are drawn from instance buffers, which the census counts.
    assert!(resident.get(ResourceClass::Instance) > 0, "{resident}");
    assert_eq!(
        resident.total(),
        resident
            .classes()
            .map(|(_, bytes)| u128::from(bytes))
            .sum::<u128>()
    );
    run.shutdown().unwrap();
}

#[test]
fn windowless_steady_frames_reuse_upload_staging() {
    let mut driver = Driver::default();
    let host = host(crate::renderer::retained_tests::source());
    let mut run = host.windowless(&mut driver, None).unwrap();
    let mut staging = Vec::new();
    // A frame is skipped while every flight slot is busy; polling lets earlier frames retire.
    let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
    while staging.len() < 24 {
        assert!(std::time::Instant::now() < deadline, "{staging:?}");
        if run.frame_settled().unwrap() {
            staging.push(run.host().statistics().unwrap().upload_staging);
        } else {
            run.poll().unwrap();
        }
    }
    // Every frame uploads at least its frame uniforms through the staging.
    assert!(
        staging
            .windows(2)
            .all(|pair| pair[1].uploads > pair[0].uploads),
        "{staging:?}"
    );
    // Admission bounds the frames in flight, but a submitted chunk is free again only once its
    // mapping callback has run, which depends on when the device is polled, so whether and
    // when the in-flight frames create more chunks is timing. Once the device is idle every
    // chunk's mapping has completed, and a frame that starts on an idle device creates none.
    let in_flight = staging[23].chunks_created;
    let mut settled = Vec::new();
    while settled.len() < 8 {
        assert!(std::time::Instant::now() < deadline, "{settled:?}");
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        if run.frame_settled().unwrap() {
            settled.push(run.host().statistics().unwrap().upload_staging);
        } else {
            run.poll().unwrap();
        }
    }
    assert!(
        settled
            .iter()
            .all(|stats| stats.chunks_created == in_flight),
        "in flight {staging:?}, settled {settled:?}"
    );
    let resident = run.host().statistics().unwrap().resident_bytes.clone();
    assert_eq!(
        resident.get(crate::ResourceClass::Staging),
        settled[7].bytes,
        "{resident}"
    );
    run.shutdown().unwrap();
}

fn budget_refusal(result: Result<crate::WindowlessRetained<'_>, crate::ViewerError>) -> (u64, u64) {
    use worldrunner_render_gpu::configuration::ConfigurationError;
    match result {
        Err(crate::ViewerError::Configuration(ConfigurationError::Budget { required, budget })) => {
            (required, budget)
        }
        Err(error) => panic!("expected a budget refusal: {error}"),
        Ok(_) => panic!("a presentation over its cap started"),
    }
}

#[test]
fn windowless_startup_over_the_cap_is_refused_before_driver_updates() {
    const CAP: u64 = 256 * 1024 * 1024;
    let mut host = host(crate::renderer::retained_tests::source());
    host.census_capacity_override = Some(u64::MAX);
    host.options.presentation_cap_bytes = Some(CAP);
    let mut driver = Driver::default();

    let (required, budget) = budget_refusal(host.windowless(&mut driver, None));

    // The default capture pool alone fills this cap.
    assert!(required > CAP);
    assert_eq!(budget, CAP);
    assert_eq!(driver.ticks.get(), 0);
}

#[test]
fn an_unset_cap_refuses_over_one_gibibyte_when_device_memory_is_unknown() {
    let mut gpu = crate::SharedGpu::headless_for_test();
    let (_device, authority) = gpu
        .device(
            &crate::tests::options(),
            &worldrunner_render_gpu::device::DeviceRequirements::default(),
        )
        .unwrap();
    authority.census().set_device_local(0);
    assert_eq!(authority.census().capacity(), None);
    // The pool is a planned size, so the refusal allocates none of it.
    let host = crate::RetainedHost::new(
        crate::renderer::retained_tests::source(),
        crate::ViewerOptions {
            size: [64, 64],
            capture_pool: crate::CapturePoolPolicy::Fixed(1 << 30),
            ..crate::tests::options()
        },
    )
    .unwrap();
    assert_eq!(host.options.presentation_cap_bytes, None);
    let mut driver = Driver::default();

    let (required, budget) = budget_refusal(host.windowless(&mut driver, Some(gpu)));

    assert!(required > 1 << 30);
    assert_eq!(budget, 1 << 30);
    assert_eq!(driver.ticks.get(), 0);
    assert_eq!(authority.census().capacity(), None);
}

#[test]
fn storage_owned_by_others_on_the_device_does_not_count_towards_the_cap() {
    use worldrunner_render_gpu::census::ResourceClass;
    const CAP: u64 = 512 * 1024 * 1024;
    let mut gpu = crate::SharedGpu::headless_for_test();
    let (_device, authority) = gpu
        .device(
            &crate::tests::options(),
            &worldrunner_render_gpu::device::DeviceRequirements::default(),
        )
        .unwrap();
    let _runtime =
        authority
            .census()
            .track_owned(ResourceClass::Texture, "player runtime", 2 * CAP);
    let mut host = host(crate::renderer::retained_tests::source());
    host.census_capacity_override = Some(u64::MAX);
    host.options.presentation_cap_bytes = Some(CAP);
    let mut driver = Driver::default();

    let mut run = host.windowless(&mut driver, Some(gpu)).unwrap();

    assert!(run.frame_settled().unwrap());
    assert!(run.host().statistics().unwrap().resident_bytes.total() > u128::from(CAP));
    run.shutdown().unwrap();
}

#[test]
fn startup_refuses_scene_textures_over_the_cap_after_the_targets_fit() {
    use worldrunner_render_plan::{SceneResources, SceneTexture, TexelFormat, TextureColorSpace};

    const CAP: u64 = 2 << 20;
    let base = crate::renderer::retained_tests::source();
    let options = crate::ViewerOptions {
        size: [8, 8],
        capture_pool: crate::CapturePoolPolicy::Fixed(1024),
        presentation_cap_bytes: Some(CAP),
        ..crate::tests::options()
    };
    let mut driver = Driver::default();
    let mut control = crate::RetainedHost::new(base.clone(), options.clone()).unwrap();
    control.census_capacity_override = Some(u64::MAX);
    control
        .windowless(&mut driver, None)
        .unwrap()
        .shutdown()
        .unwrap();

    let mut textures = base.resources().textures().to_vec();
    textures.push(SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 1024,
        height: 1024,
        mips: 1,
        bytes: vec![255; 4 << 20].into(),
    });
    let resources = SceneResources::new(textures, base.resources().materials().to_vec()).unwrap();
    let scene = base
        .with_resources(resources, base.geometry().clone(), base.effects().cloned())
        .unwrap();
    let mut host = crate::RetainedHost::new(scene, options).unwrap();
    host.census_capacity_override = Some(u64::MAX);
    let mut driver = Driver::default();
    let (required, budget) = budget_refusal(host.windowless(&mut driver, None));
    assert!(required > 4 << 20 && required <= CAP + (4 << 20));
    assert_eq!(budget, CAP);
    assert_eq!(driver.ticks.get(), 0);
}
