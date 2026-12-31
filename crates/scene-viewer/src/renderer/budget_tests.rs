use super::*;

fn host() -> crate::RetainedHost {
    crate::RetainedHost::new(
        crate::tests::scene(false),
        crate::ViewerOptions {
            size: [8, 8],
            capture_pool: crate::CapturePoolPolicy::default(),
            ..crate::tests::options()
        },
    )
    .unwrap()
}

pub(super) fn retained_output_bytes(census: &worldrunner_render_gpu::census::MemoryCensus) -> u64 {
    census
        .snapshot()
        .owners()
        .iter()
        .filter(|(owner, _)| owner == "retained output")
        .map(|(_, bytes)| *bytes)
        .sum()
}

#[test]
fn windowless_startup_survives_resize_settings_and_single_sample_recipe() {
    let mut host = host();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    exercise_resize_settings_and_recipe(&mut renderer, &mut host);
    let size = [2048, 2048];
    renderer.resize(size).unwrap();

    // The rows already meet the copy alignment. Staging and completed images each
    // need three slots, and unpadding needs one additional image.
    let image_bytes = u64::from(size[0]) * u64::from(size[1]) * 4;
    let capture_pool = 256 * 1024 * 1024;
    let inventory = renderer
        .presentation
        .scheduler
        .configuration()
        .additional
        .validate(&renderer.context.device().limits())
        .unwrap();
    assert_eq!(inventory, capture_pool + 7 * image_bytes);
    let census = renderer.context.submission().census();
    assert_eq!(retained_output_bytes(census), image_bytes);
}

fn exercise_resize_settings_and_recipe(renderer: &mut Renderer, host: &mut crate::RetainedHost) {
    renderer.resize([16, 8]).unwrap();
    host.input(crate::RetainedInput::Resized([16, 8]));
    assert!(renderer.render_retained(host).unwrap().is_some());
    renderer.drain().unwrap();
    let generation = renderer.presentation.scheduler.generation();
    let effects = host
        .scene()
        .effects()
        .unwrap()
        .clone()
        .with_specular_convention(worldrunner_render_plan::SceneSpecularConvention {
            roughness: worldrunner_render_plan::SceneRoughnessRemap::Perceptual04,
            ..Default::default()
        });
    host.apply(crate::RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    assert!(renderer.render_retained(host).unwrap().is_some());
    renderer.drain().unwrap();
    assert!(renderer.presentation.scheduler.generation() > generation);
    assert_eq!(host.ready_generation(), host.accepted_generation());
    assert_single_sample_generation(renderer, host);
}

#[test]
fn windowless_explicit_cap_survives_resize_settings_and_single_sample_recipe() {
    const CAP: u64 = 300 * 1024 * 1024;
    let mut host = host();
    // Leave room for the default 256 MiB capture pool and the small frame targets.
    host.options.presentation_cap_bytes = Some(CAP);
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let census = renderer.context.submission().census().clone();
    census.set_capacity(u64::MAX);
    exercise_resize_settings_and_recipe(&mut renderer, &mut host);
    let resident = census.snapshot();
    let generation = renderer.presentation.scheduler.generation();
    let old_extent = renderer
        .presentation
        .scheduler
        .configuration()
        .frame
        .output_extent();

    let result = renderer.resize([2048, 2048]);

    assert!(
        matches!(
            &result,
            Err(crate::ViewerError::Configuration(
                worldrunner_render_gpu::configuration::ConfigurationError::Budget {
                    required,
                    budget,
                }
            )) if *required > *budget && *budget == CAP
        ),
        "the explicit viewer cap should refuse the larger resize: {result:?}"
    );
    assert_eq!(
        renderer
            .presentation
            .scheduler
            .configuration()
            .frame
            .output_extent(),
        old_extent,
        "a cap-refused resize must keep the published presentation"
    );
    assert_eq!(renderer.presentation.scheduler.generation(), generation);
    assert_eq!(census.snapshot(), resident);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
}

#[test]
fn refused_renderer_resize_keeps_old_presentation_drawable_and_releases_candidate() {
    let mut host = host();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
    let before = renderer.context.submission().census().snapshot().total();
    let old_extent = renderer
        .presentation
        .scheduler
        .configuration()
        .frame
        .output_extent();
    renderer
        .context
        .submission()
        .census()
        .set_capacity(u64::try_from(before).unwrap() + 1);

    let result = renderer.resize([2048, 2048]);

    assert!(
        matches!(result, Err(error) if error.capacity_refusal().is_some()),
        "resize should report a typed capacity refusal"
    );
    assert_eq!(
        renderer
            .presentation
            .scheduler
            .configuration()
            .frame
            .output_extent(),
        old_extent,
        "a refused candidate must not replace the published presentation"
    );
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
    assert_eq!(
        renderer.context.submission().census().snapshot().total(),
        before
    );
    assert_resize_peak(&mut renderer, &mut host);
}

fn assert_resize_peak(renderer: &mut Renderer, host: &mut crate::RetainedHost) {
    let census = renderer.census_for_test().clone();
    let before = census.snapshot();
    let generation = renderer.presentation.scheduler.generation();
    let viewport = renderer.viewport;
    // Only the surface grows. Both widths use eight rows padded to 256 bytes for
    // capture. The host images and recipe pool do not take device capacity.
    let fresh = renderer
        .presentation
        .scheduler
        .configuration()
        .allocations()
        .gpu_bytes(&renderer.context.device().limits())
        .unwrap();
    let output = 16 * 8 * 4;
    let peak = u64::try_from(before.total()).unwrap() + fresh + output;
    census.set_capacity(peak - 1);
    assert_eq!(census.free(), Some(fresh + output - 1));

    let result = renderer.resize([16, 8]);

    let refusal = result
        .as_ref()
        .err()
        .and_then(ViewerError::capacity_refusal);
    assert!(
        matches!(refusal, Some((required, free)) if required == free + 1),
        "the replacement and its output together are one byte short: {result:?}"
    );
    assert_eq!(renderer.presentation.scheduler.generation(), generation);
    assert_eq!(renderer.viewport, viewport);
    assert_eq!(retained_output_bytes(&census), 8 * 8 * 4);
    assert_eq!(census.snapshot(), before);
    assert_eq!(census.free(), Some(fresh + output - 1));
    assert!(renderer.render_retained(host).unwrap().is_some());
    renderer.drain().unwrap();

    census.set_capacity(peak);
    assert_eq!(census.free(), Some(fresh + output));
    renderer.resize([16, 8]).unwrap();
    assert_eq!(renderer.presentation.scheduler.generation(), generation + 1);
    assert_eq!(retained_output_bytes(&census), output);
    // The next frame grows the scene to the new surface, which replaces the generation again.
    census.set_capacity(u64::MAX);
    host.input(crate::RetainedInput::Resized([16, 8]));
    assert!(renderer.render_retained(host).unwrap().is_some());
    renderer.drain().unwrap();
}

#[test]
fn retained_output_counts_each_resized_target_until_renderer_drop() {
    let mut host = host();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let census = renderer.context.submission().census().clone();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
    assert_eq!(retained_output_bytes(&census), 8 * 8 * 4);
    renderer.resize([16, 8]).unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
    assert_eq!(retained_output_bytes(&census), 16 * 8 * 4);
    drop(renderer);
    assert_eq!(retained_output_bytes(&census), 0);
}

#[test]
fn resized_output_stays_counted_until_its_in_flight_frame_completes() {
    let mut host = host();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let census = renderer.context.submission().census().clone();
    let settings = renderer.presentation.scheduler.configuration().clone();
    let mut pair = settings.allocations();
    pair.extend(settings.allocations());
    let budget = pair.validate(&renderer.context.device().limits()).unwrap();
    renderer.presentation.scheduler =
        worldrunner_render_scene::compositor::ConfiguredFrameRenderer::new(
            &renderer.context,
            settings,
            worldrunner_render_gpu::configuration::AllocationBudget(budget + 4096),
        )
        .unwrap();
    renderer.presentation.refresh_targets();

    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.context.submission().wait_submitted().unwrap();
    let held = worldrunner_render_gpu::test_support::HeldPoller::start(renderer.context.device());
    renderer.resize([16, 8]).unwrap();
    let in_flight = retained_output_bytes(&census);
    let releaser = held.release_after(std::time::Duration::ZERO);
    releaser.join().unwrap();
    held.join();
    assert_eq!(in_flight, 8 * 8 * 4 + 16 * 8 * 4);
    renderer.drain().unwrap();
    assert_eq!(retained_output_bytes(&census), 16 * 8 * 4);
}

#[test]
fn frame_collection_releases_a_resized_presentation_once_its_frame_completes() {
    let mut host = host();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let limits = renderer.context.device().limits();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.context.submission().wait_submitted().unwrap();
    let held = worldrunner_render_gpu::test_support::HeldPoller::start(renderer.context.device());
    let submitted = renderer.context.submission().submitted_serial();
    let before = renderer.presentation.scheduler.generation();
    renderer.resize([16, 8]).unwrap();
    let completed = renderer.context.submission().completed_serial();
    let in_flight = renderer.presentation.scheduler.resident_bytes(&limits);
    let releaser = held.release_after(std::time::Duration::ZERO);
    releaser.join().unwrap();
    held.join();
    assert!(
        completed < submitted,
        "the old generation's frame must still be in flight during the resize"
    );
    assert!(renderer.presentation.scheduler.generation() > before);
    renderer.drain().unwrap();

    renderer.collect_retained(&mut host).unwrap();

    let census = renderer.context.submission().census().clone();
    let collected = renderer.presentation.scheduler.resident_bytes(&limits);
    let counted = census.snapshot().total();
    assert!(
        collected.unwrap() < in_flight.unwrap(),
        "frame collection should release the completed generation"
    );
    renderer.presentation.scheduler.collect();
    assert_eq!(
        renderer.presentation.scheduler.resident_bytes(&limits),
        collected,
        "frame collection should leave nothing for an explicit collection"
    );
    assert_eq!(census.snapshot().total(), counted);
}

#[test]
fn refused_output_resize_preserves_the_previous_drawable() {
    let mut host = host();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
    let census = renderer.context.submission().census().clone();
    let before = census.snapshot().total();
    let output_before = retained_output_bytes(&census);
    census.set_capacity(u64::try_from(before).unwrap() + 512 - 1);

    let refusal = renderer.execution.resize(&renderer.context, [16, 8]);

    assert!(
        matches!(
            &refusal,
            Err(crate::ViewerError::Post(worldrunner_render_post::PostError::Memory(refusal)))
                if refusal.owner == "retained output"
                    && refusal.bytes == 512
                    && refusal.free < refusal.bytes
        ) && refusal
            .as_ref()
            .err()
            .and_then(crate::ViewerError::capacity_refusal)
            .is_some_and(|(required, available)| required == 512 && available < required),
        "resized output returns its typed retained-output refusal: {refusal:?}"
    );
    assert_eq!(
        retained_output_bytes(&census),
        output_before,
        "a refused output candidate leaves the previous allocation retained"
    );
    assert_eq!(census.snapshot().total(), before);
    assert!(
        renderer.render_retained(&mut host).unwrap().is_some(),
        "the previous output remains available to draw"
    );
    renderer.drain().unwrap();
}

#[test]
fn output_slot_reuses_shapes_and_retains_replaced_frames_until_completion() {
    let mut host = host();
    let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let authority = renderer.context.submission().clone();
    let census = authority.census().clone();
    let baseline = retained_output_bytes(&census);
    let mut slot = None;
    crate::renderer::execution::ensure_output(
        &mut slot,
        &authority,
        renderer.context.device(),
        [8, 8],
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .unwrap();
    let initial = retained_output_bytes(&census);
    let original = slot.as_ref().unwrap().texture.clone();
    crate::renderer::execution::ensure_output(
        &mut slot,
        &authority,
        renderer.context.device(),
        [8, 8],
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .unwrap();
    assert_eq!(&*original, &*slot.as_ref().unwrap().texture);
    assert_eq!(retained_output_bytes(&census), initial);
    drop(original);

    let frame = slot.as_ref().unwrap().frame(false);
    let flight = worldrunner_render_gpu::flight::FrameAdmission::new(1).unwrap();
    let admission = flight.try_acquire().unwrap();
    let prepared = authority
        .prepare(renderer.context.device(), |encoder, _| {
            worldrunner_render_gpu::submission::Publications::retain_lease(encoder, &frame.lease)
                .map_err(|_| "output lease")?;
            Ok::<_, &str>(())
        })
        .unwrap();
    let ticket = flight.submit_prepared(admission, prepared, None).unwrap();
    drop(frame);
    crate::renderer::execution::ensure_output(
        &mut slot,
        &authority,
        renderer.context.device(),
        [16, 8],
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .unwrap();
    renderer.context.submission().wait_submitted().unwrap();
    let held = worldrunner_render_gpu::test_support::HeldPoller::start(renderer.context.device());
    let in_flight = retained_output_bytes(&census);
    let releaser = held.release_after(std::time::Duration::ZERO);
    releaser.join().unwrap();
    held.join();
    assert_eq!(in_flight, baseline + 8 * 8 * 4 + 16 * 8 * 4);
    ticket.wait(renderer.context.device()).unwrap();
    assert_eq!(retained_output_bytes(&census), baseline + 16 * 8 * 4);
}

#[test]
fn refused_shared_output_allocation_preserves_the_previous_slot() {
    let mut host = host();
    let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let authority = renderer.context.submission().clone();
    let census = authority.census().clone();
    let mut slot = None;
    crate::renderer::execution::ensure_output(
        &mut slot,
        &authority,
        renderer.context.device(),
        [8, 8],
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .unwrap();
    let previous = slot.as_ref().unwrap().texture.clone();
    let before = census.snapshot().total();
    let output_before = retained_output_bytes(&census);
    census.set_capacity(u64::try_from(before).unwrap() + 16 * 8 * 4 - 1);
    let result = crate::renderer::execution::ensure_output(
        &mut slot,
        &authority,
        renderer.context.device(),
        [16, 8],
        wgpu::TextureFormat::Rgba8Unorm,
    );
    assert!(matches!(
        result,
        Err(crate::ViewerError::Post(worldrunner_render_post::PostError::Memory(refusal)))
            if refusal.owner == "retained output"
                && refusal.bytes == 16 * 8 * 4
                && refusal.free < refusal.bytes
    ));
    assert_eq!(&*previous, &*slot.as_ref().unwrap().texture);
    assert_eq!(retained_output_bytes(&census), output_before);
    assert_eq!(census.snapshot().total(), before);
}

fn assert_single_sample_generation(renderer: &mut Renderer, host: &mut crate::RetainedHost) {
    let generation = renderer.presentation.scheduler.generation();
    let recipe = crate::RetainedCaptureRecipe::new(
        1,
        1,
        crate::CaptureJitter::None,
        false,
        vec![crate::CaptureOutput::Srgb8],
        1024 * 1024,
    )
    .unwrap();
    let id = host
        .request_capture_recipe(host.ready_generation(), recipe)
        .unwrap();
    assert!(renderer.render_retained(host).unwrap().is_some());
    assert_eq!(renderer.presentation.scheduler.generation(), generation);
    renderer.drain().unwrap();
    renderer.collect_retained(host).unwrap();
    assert!(matches!(host.take_capture_event(),
        Some(crate::RetainedEvent::Capture { id: actual,
            outcome: crate::RetainedCaptureOutcome::RecipeCompleted { .. }, .. }) if actual == id));
}

#[test]
fn native_rcas_settings_publish_once_with_an_earlier_frame_in_flight() {
    let mut host = host();
    let rcas = crate::NativeRcasSettings {
        stops: 0.75,
        domain: crate::RcasDomain::EncodedOutput,
    };
    host.options.frame_profile = crate::FrameProfile::HdrNativeRcas {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
        rcas,
    };
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let settings = renderer.presentation.scheduler.configuration().clone();
    let mut pair = settings.allocations();
    pair.extend(settings.allocations());
    let budget = pair.validate(&renderer.context.device().limits()).unwrap();
    renderer.presentation.scheduler =
        worldrunner_render_scene::compositor::ConfiguredFrameRenderer::new(
            &renderer.context,
            settings,
            worldrunner_render_gpu::configuration::AllocationBudget(budget),
        )
        .unwrap();
    renderer.presentation.refresh_targets();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    let authority = renderer.context.submission();
    assert!(authority.submitted_serial() > authority.completed_serial());
    let generation = renderer.presentation.scheduler.generation();
    let effects = host.scene().effects().unwrap().clone();
    host.apply(crate::RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    host.publish_with(&mut renderer).unwrap();
    assert_eq!(host.ready_generation(), host.accepted_generation());
    assert_eq!(
        renderer
            .presentation
            .scheduler
            .configuration()
            .post
            .native_rcas,
        Some(rcas)
    );
    assert_eq!(renderer.presentation.scheduler.generation(), generation + 1);
    let size = host.view().unwrap().unwrap().viewport();
    renderer
        .presentation
        .resize(&renderer.context, size, size)
        .unwrap();
    assert_eq!(renderer.presentation.scheduler.generation(), generation + 1);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(renderer.presentation.scheduler.generation(), generation + 1);
    renderer.drain().unwrap();
}
