#[test]
fn tiny_targets_keep_the_large_host_capture_pool_out_of_gpu_census_capacity() {
    const POOL: u64 = 1536 << 20;
    const GPU: u64 = 768 + 3 * 256 * 16;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = startup_context(false);
    let census = context.submission().census();
    let baseline = census.snapshot();
    let extents = tiny_extents([16, 16]);
    let mut policy = startup_policy(true);
    policy.capture_pool = crate::CapturePoolPolicy::Fixed(POOL);
    let start = || {
        Presentation::new(
            &context,
            COLOR,
            [extents.render, extents.surface],
            crate::tests::CLAMP,
            None,
            &policy,
        )
    };
    census.set_capacity(GPU - 1);
    assert_startup_failure(start(), StartupOutcome::Memory(GPU, GPU - 1));
    assert_eq!(census.snapshot(), baseline);
    census.set_capacity(GPU);
    let presentation = start().unwrap();
    assert_eq!(presentation.capture_pool_bytes(), POOL);
    // Full descriptor inventory includes the pool and host copies. Only targets are live.
    assert_startup_success(&context, Ok(presentation), extents, POOL + GPU + 7_168, 768);
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(GPU));
}

#[test]
fn startup_admission_separates_full_inventory_from_gpu_capacity() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for timing in [false, true] {
        let context = startup_context(timing);
        assert_startup_modes(&context, timing);
    }
}

fn startup_context(timing: bool) -> worldrunner_render_scene::device::GpuContext {
    if timing {
        worldrunner_render_scene::device::GpuContext::shared_for_test_with_features(
            wgpu::Features::TIMESTAMP_QUERY,
        )
        .unwrap()
    } else {
        worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap()
    }
}

fn assert_startup_modes(context: &worldrunner_render_scene::device::GpuContext, timing: bool) {
    let gpu = if timing { 357_176 } else { 13_056 };
    let live: u64 = if timing { 344_888 } else { 768 };
    for recipes in [false, true] {
        let full = gpu + 7_168 + if recipes { 256 * 1024 * 1024 } else { 0 };
        let policy = startup_policy(recipes);
        let extents = tiny_extents([16, 16]);
        for (capacity, expected) in [
            (gpu - 1, StartupOutcome::Memory(gpu, gpu - 1)),
            (gpu, StartupOutcome::Success),
            (full - 1, StartupOutcome::Success),
            (full, StartupOutcome::Success),
            (u64::MAX, StartupOutcome::Success),
        ] {
            assert_startup_attempt(
                context,
                &policy,
                StartupCase {
                    extents,
                    full,
                    live,
                    capacity,
                    expected,
                },
            );
        }
    }
}

fn startup_policy(recipes: bool) -> PresentationPolicy {
    PresentationPolicy {
        recipes,
        game: crate::GameRendering::default(),
        receiver_gradients:
            worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
        capture_pool: crate::CapturePoolPolicy::default(),
    }
}

enum StartupOutcome {
    Success,
    Memory(u64, u64),
}

struct StartupCase {
    extents: Extents,
    full: u64,
    live: u64,
    capacity: u64,
    expected: StartupOutcome,
}

fn assert_startup_attempt(
    context: &worldrunner_render_scene::device::GpuContext,
    policy: &PresentationPolicy,
    case: StartupCase,
) {
    let StartupCase {
        extents,
        full,
        live,
        capacity,
        expected,
    } = case;
    let census = context.submission().census();
    let baseline = census.snapshot();
    assert_eq!(baseline.total(), 0);
    census.set_capacity(capacity);
    let result = Presentation::new(
        context,
        COLOR,
        [extents.render, extents.surface],
        crate::tests::CLAMP,
        None,
        policy,
    );
    match expected {
        StartupOutcome::Success => assert_startup_success(context, result, extents, full, live),
        refusal @ StartupOutcome::Memory(..) => assert_startup_failure(result, refusal),
    }
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(capacity));
}

fn assert_startup_success(
    context: &worldrunner_render_scene::device::GpuContext,
    result: Result<Presentation, crate::ViewerError>,
    extents: Extents,
    full: u64,
    live: u64,
) {
    let presentation = result.unwrap();
    let census = context.submission().census();
    assert_eq!(presentation.capture_size, extents.surface);
    assert_eq!(presentation.scheduler.generation(), 0);
    assert_eq!(
        presentation
            .scheduler
            .resident_bytes(&context.device().limits()),
        Ok(full)
    );
    assert_eq!(census.snapshot().total(), u128::from(live));
    drop(presentation);
}

fn assert_startup_failure(
    result: Result<Presentation, crate::ViewerError>,
    expected: StartupOutcome,
) {
    use worldrunner_render_gpu::{
        census::{MemoryRefusal, ResourceClass},
        configuration::ConfigurationError,
    };
    match (result, expected) {
        (
            Err(crate::ViewerError::Configuration(ConfigurationError::Memory(refusal))),
            StartupOutcome::Memory(bytes, free),
        ) => assert_eq!(
            refusal,
            MemoryRefusal {
                owner: "renderer generation".into(),
                class: ResourceClass::RenderTarget,
                bytes,
                free,
                cause: None,
            }
        ),
        (Err(error), _) => panic!("unexpected startup refusal: {error:?}"),
        (Ok(_), _) => panic!("startup succeeded instead of being refused"),
    }
}

#[test]
fn hdr_without_recipes_has_only_ordinary_capture_inventory() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let first = Viewport {
        width: 64,
        height: 64,
    };
    let next = Viewport {
        width: 96,
        height: 64,
    };
    let mut presentation = Presentation::new(
        &context,
        COLOR,
        [first, first],
        crate::FrameProfile::Hdr {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
        },
        None,
        &PresentationPolicy {
            game: crate::GameRendering::default(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
            capture_pool: crate::CapturePoolPolicy::default(),
            recipes: false,
        },
    )
    .unwrap();
    for size in [first, next] {
        presentation.resize(&context, size, size).unwrap();
        assert_eq!(
            presentation
                .scheduler
                .configuration()
                .additional
                .validate(&context.device().limits())
                .unwrap(),
            capture_allocations(size)
                .validate(&context.device().limits())
                .unwrap()
        );
        assert!(presentation.capture_pool.is_none());
    }
}

use super::*;

#[test]
fn hdr_msaa_inventory_validates_without_recipes() {
    let size = Viewport {
        width: 4096,
        height: 2400,
    };
    let limits = wgpu::Limits {
        max_texture_dimension_2d: 8192,
        max_buffer_size: 1024 * 1024 * 1024,
        ..Default::default()
    };
    let mut settings =
        RendererConfiguration::new([size.width, size.height], COLOR, crate::ToneMap::Reinhard);
    settings.frame = FrameConfig::new(
        [size.width, size.height],
        wgpu::TextureFormat::Rgba16Float,
        4,
    );
    settings.additional = capture_allocations(size);
    assert_eq!(settings.additional.validate(&limits).unwrap(), 275_251_200);
    assert!(settings.allocations().validate(&limits).is_ok());
}

#[test]
fn native_capture_inventory_includes_staging_padded_read_and_three_images() {
    let limits = wgpu::Limits {
        max_texture_dimension_2d: 8192,
        max_buffer_size: 1024 * 1024 * 1024,
        ..Default::default()
    };
    for [width, height] in [[5120, 2880], [5121, 2880], [8192, 8192]] {
        let size = Viewport { width, height };
        let padded = (u64::from(width) * 4).next_multiple_of(256) * u64::from(height);
        let pixels = u64::from(width) * u64::from(height) * 4;
        let allocations = capture_allocations(size);
        assert_eq!(
            allocations.validate(&limits).unwrap(),
            4 * padded + 3 * pixels
        );
        assert_eq!(
            allocations.validate(&limits).unwrap() > 1024 * 1024 * 1024,
            width == 8192
        );
    }
}

#[test]
fn native_only_resize_refreshes_inventory_without_reallocating_render_targets() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let first = tiny_extents([16, 16]);
    let next = tiny_extents([24, 16]);
    assert_eq!(first.render, next.render);
    let mut presentation = Presentation::new(
        &context,
        COLOR,
        [first.render, first.surface],
        crate::tests::CLAMP,
        None,
        &PresentationPolicy {
            game: crate::GameRendering::default(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
            capture_pool: crate::CapturePoolPolicy::default(),
            recipes: false,
        },
    )
    .unwrap();
    let before = additional_bytes(&presentation, &context);
    presentation
        .resize(&context, next.render, next.surface)
        .unwrap();
    assert_eq!(presentation.capture_size, next.surface);
    assert_eq!(
        presentation.scheduler.configuration().frame.output_extent(),
        [8, 8]
    );
    let after = additional_bytes(&presentation, &context);
    assert!(after > before);
    assert_eq!(
        after,
        capture_allocations(next.surface)
            .validate(&context.device().limits())
            .unwrap()
    );
    assert_resize_census_refusal(&mut presentation, &context, next, after);
}

fn assert_resize_census_refusal(
    presentation: &mut Presentation,
    context: &worldrunner_render_scene::device::GpuContext,
    previous: Extents,
    previous_bytes: u64,
) {
    let too_large = Extents::new([8192, 8192], 8192).unwrap().unwrap();
    context.submission().census().set_capacity(50_000);
    let result = presentation.resize(context, too_large.render, too_large.surface);
    assert!(
        matches!(&result,
            Err(crate::ViewerError::Configuration(
                worldrunner_render_gpu::configuration::ConfigurationError::Memory(refusal)
            )) if refusal.bytes > 50_000 && refusal.free <= 50_000),
        "resize was not a census refusal"
    );
    assert_eq!(presentation.capture_size, previous.surface);
    assert_eq!(additional_bytes(presentation, context), previous_bytes);
}

fn tiny_extents([width, height]: [u32; 2]) -> Extents {
    Extents {
        render: Viewport {
            width: 8,
            height: 8,
        },
        surface: Viewport { width, height },
    }
}

fn additional_bytes(
    presentation: &Presentation,
    context: &worldrunner_render_scene::device::GpuContext,
) -> u64 {
    presentation
        .scheduler
        .configuration()
        .additional
        .validate(&context.device().limits())
        .unwrap()
}

#[test]
fn timing_and_recipe_resize_obeys_exact_census_capacity_with_rollback() {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    use worldrunner_render_gpu::configuration::ConfigurationError;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test_with_features(
        wgpu::Features::TIMESTAMP_QUERY,
    )
    .unwrap();
    let census = context.submission().census();
    census.set_capacity(u64::MAX);
    let first = tiny_extents([16, 16]);
    let next = tiny_extents([24, 16]);
    let mut presentation = timing_recipe_presentation(&context, first);
    let before = census.snapshot();
    let fresh = 768 + 3 * 256 * 16;
    let peak = u64::try_from(before.total()).unwrap() + fresh;
    census.set_capacity(peak - 1);
    let error = presentation
        .resize(&context, next.render, next.surface)
        .unwrap_err();
    assert!(matches!(
        error,
        ViewerError::Configuration(ConfigurationError::Memory(refusal))
            if refusal == (MemoryRefusal {
                owner: "renderer generation".into(),
                class: ResourceClass::RenderTarget,
                bytes: fresh,
                free: fresh - 1,
                cause: None,
            })
    ));
    assert_eq!(presentation.capture_size, first.surface);
    assert_eq!(presentation.scheduler.generation(), 0);
    assert_eq!(census.snapshot(), before);

    census.set_capacity(peak);
    presentation
        .resize(&context, next.render, next.surface)
        .unwrap();
    assert_eq!(presentation.capture_size, next.surface);
    assert_eq!(presentation.scheduler.generation(), 1);
    assert_eq!(census.snapshot(), before);
    drop(presentation);
    assert_eq!(census.snapshot().total(), 0);
}

#[test]
fn timing_and_recipe_resize_obeys_exact_device_capacity_with_rollback() {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    use worldrunner_render_gpu::configuration::ConfigurationError;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test_with_features(
        wgpu::Features::TIMESTAMP_QUERY,
    )
    .unwrap();
    let first = tiny_extents([16, 16]);
    let next = tiny_extents([24, 16]);
    let census = context.submission().census();
    census.set_capacity(u64::MAX);
    let mut presentation = timing_recipe_presentation(&context, first);
    let before = census.snapshot();
    assert_eq!(before.total(), 344_888);
    // Replacement attachments and three staging slots of 16 padded rows each.
    let fresh = 768 + 3 * 256 * 16;
    let peak = 344_888 + fresh;
    census.set_capacity(peak - 1);
    let error = presentation
        .resize(&context, next.render, next.surface)
        .unwrap_err();
    let ViewerError::Configuration(reason) = error else {
        panic!("{error:?}")
    };
    assert_eq!(
        reason,
        ConfigurationError::Memory(MemoryRefusal {
            owner: "renderer generation".into(),
            class: ResourceClass::RenderTarget,
            bytes: fresh,
            free: fresh - 1,
            cause: None,
        })
    );
    assert_eq!(presentation.capture_size, first.surface);
    assert_eq!(presentation.scheduler.generation(), 0);
    assert_eq!(census.snapshot(), before);
    census.set_capacity(peak);
    presentation
        .resize(&context, next.render, next.surface)
        .unwrap();
    assert_eq!(presentation.capture_size, next.surface);
    assert_eq!(presentation.scheduler.generation(), 1);
    assert_eq!(census.snapshot(), before);
    drop(presentation);
    assert_eq!(census.snapshot().total(), 0);
    assert_eq!(census.free(), Some(peak));
}

fn timing_recipe_presentation(
    context: &worldrunner_render_scene::device::GpuContext,
    extents: Extents,
) -> Presentation {
    Presentation::new(
        context,
        COLOR,
        [extents.render, extents.surface],
        crate::tests::CLAMP,
        None,
        &PresentationPolicy {
            game: crate::GameRendering::default(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
            capture_pool: crate::CapturePoolPolicy::default(),
            recipes: true,
        },
    )
    .unwrap()
}
