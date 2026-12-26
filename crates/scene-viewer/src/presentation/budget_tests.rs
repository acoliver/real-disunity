use super::*;
use worldrunner_render_gpu::configuration::ConfigurationError;

#[test]
fn receiver_inventory_reserves_only_the_configured_shadow_bias_domain() {
    use worldrunner_render_scene::{
        compositor::ReceiverGradientReservation, shadows::DirectionalShadowSettings,
    };
    let shadow = DirectionalShadowSettings {
        resolution: 32,
        focus_meters: glam::Vec3::ZERO,
        half_extent_meters: 10.0,
        depth_half_extent_meters: 10.0,
        depth_bias: 0.0,
        normal_bias_meters: 0.0,
        refresh_policy: worldrunner_render_scene::shadows::CascadeRefreshPolicy::default(),
    };
    let mut settings = RendererConfiguration::new([65, 49], COLOR, crate::ToneMap::Reinhard);
    settings.ssr = Some(worldrunner_render_plan::SceneSsr {
        enabled: true,
        ..Default::default()
    });
    let mut base = None;
    for (shadows, expected, bytes) in [
        (None, ReceiverGradientReservation::None, 0),
        (Some(shadow), ReceiverGradientReservation::Front, 24),
        (
            Some(DirectionalShadowSettings {
                normal_bias_meters: 0.012,
                ..shadow
            }),
            ReceiverGradientReservation::Opposing,
            48,
        ),
    ] {
        let reservation = receiver_reservation(shadows);
        assert_eq!(reservation, expected);
        let policy = PresentationPolicy {
            game: crate::GameRendering::default(),
            receiver_gradients: reservation,
            presentation_cap_bytes: None,
            capture_pool: crate::CapturePoolPolicy::default(),
            recipes: false,
        };
        let (inventory, _) = policy
            .inventory(
                settings.clone(),
                Viewport {
                    width: 65,
                    height: 49,
                },
                &wgpu::Limits::default(),
                None,
            )
            .unwrap();
        assert_eq!(inventory.receiver_gradients, reservation);
        let total = inventory
            .allocations()
            .validate(&wgpu::Limits::default())
            .unwrap();
        let empty = *base.get_or_insert(total);
        assert_eq!(total - empty, bytes * 65 * 49);
    }
}

#[test]
fn inventory_validates_descriptor_bytes_without_a_byte_admission() {
    let mut settings =
        RendererConfiguration::new([800, 600], COLOR, worldrunner_render_post::ToneMap::Clamp);
    settings.additional = capture_allocations(Viewport {
        width: 800,
        height: 600,
    });
    settings
        .additional
        .extend(recipe_allocations(256 * 1024 * 1024));
    assert!(
        settings
            .allocations()
            .validate(&wgpu::Limits::default())
            .is_ok()
    );
}

#[test]
fn retained_recipe_reservation_fits_issue_sized_water_msaa_inventory() {
    let size = Viewport {
        width: 1360,
        height: 768,
    };
    let reserved = synthetic_inventory(size, None).unwrap();
    assert_eq!(reserved, expected_water_inventory(size));
    // Texture, capture, snapshot and recipe storage, plus layout-dependent water frames.
    assert_eq!(reserved, 707_708_496 + water_frame_storage());
    let ordinary = reserved - 256 * 1024 * 1024;
    assert!(ordinary + reserved > 1024 * 1024 * 1024);
    assert!(reserved < 1024 * 1024 * 1024);
}

#[test]
fn default_cap_admits_an_ordinary_scene() {
    let options = crate::tests::options();
    assert_eq!(options.presentation_cap_bytes, None);
    assert_eq!(cap_budget(None).0, 1024 * 1024 * 1024);
    let size = Viewport {
        width: 800,
        height: 600,
    };
    assert_eq!(
        synthetic_inventory(size, None).unwrap(),
        expected_water_inventory(size)
    );
}

#[test]
fn raised_cap_admits_an_inventory_above_the_default() {
    let size = Viewport {
        width: 2400,
        height: 1600,
    };
    let required = expected_water_inventory(size);
    assert!(required > crate::DEFAULT_PRESENTATION_CAP_BYTES);
    assert!(matches!(synthetic_inventory(size, None),
        Err(ViewerError::Configuration(ConfigurationError::Budget { required: bytes, budget }))
            if bytes == required && budget == crate::DEFAULT_PRESENTATION_CAP_BYTES));
    assert_eq!(synthetic_inventory(size, Some(2 << 30)).unwrap(), required);
}

fn synthetic_inventory(size: Viewport, cap: Option<u64>) -> Result<u64, ViewerError> {
    let scene = crate::tests::scene(true);
    let (settings, _) = setup::configuration(
        wgpu::Features::empty(),
        COLOR,
        size,
        crate::FrameProfile::Hdr {
            samples: 4,
            tone_map: crate::ToneMap::Reinhard,
        },
        scene.effects(),
    )?;
    let policy = PresentationPolicy {
        game: crate::GameRendering::default(),
        receiver_gradients:
            worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
        presentation_cap_bytes: cap,
        capture_pool: crate::CapturePoolPolicy::default(),
        recipes: true,
    };
    let limits = wgpu::Limits::default();
    let (settings, _) = policy.inventory(settings, size, &limits, None)?;
    Ok(settings.allocations().validate(&limits).unwrap())
}

fn expected_water_inventory(size: Viewport) -> u64 {
    let pixels = u64::from(size.width) * u64::from(size.height);
    // HDR resolve + 4x color/depth; three color/two-depth snapshots;
    // nine 4x HDR water receivers; three staging slots and one padded CPU read.
    let targets = pixels * (8 + 4 * 8 + 4 * 4);
    let snapshots = pixels * (3 * 8 + 6 * 4) + 3 * (304 + 192);
    let water = pixels * 9 * 4 * 8 + 6 * 8 + 8 + water_frame_storage() + 6 * 12;
    let padded = (u64::from(size.width) * 4).next_multiple_of(256) * u64::from(size.height);
    targets + snapshots + water + 4 * padded + 3 * pixels * 4 + 256 * 1024 * 1024
}

fn water_frame_storage() -> u64 {
    let frame = u64::try_from(worldrunner_render_scene::frame::FRAME_UNIFORM_BYTES).unwrap();
    // Each of three slots owns staging and body blocks, both ending in the scene frame.
    3 * ((560 + frame) + (768 + frame))
}

#[test]
fn retained_startup_and_resize_keep_recipe_reservation() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let size = Viewport {
        width: 8,
        height: 8,
    };
    let mut presentation = Presentation::new(
        &context,
        COLOR,
        [size, size],
        crate::tests::CLAMP,
        None,
        &PresentationPolicy {
            presentation_cap_bytes: None,
            game: crate::GameRendering::default(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
            capture_pool: crate::CapturePoolPolicy::default(),
            recipes: true,
        },
    )
    .unwrap();
    assert_eq!(presentation.scheduler.generation(), 0);
    let next = Viewport {
        width: 16,
        height: 8,
    };
    presentation.resize(&context, next, next).unwrap();
    assert!(presentation.capture_pool.is_some());
    let mut expected = capture_allocations(next);
    expected.extend(recipe_allocations(256 * 1024 * 1024));
    assert_eq!(
        presentation
            .scheduler
            .configuration()
            .additional
            .validate(&context.device().limits())
            .unwrap(),
        expected.validate(&context.device().limits()).unwrap()
    );
}

#[test]
fn presentation_creation_and_resize_refuse_above_census_capacity() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = worldrunner_render_scene::device::GpuContext::shared_for_test().unwrap();
    let census = context.submission().census().clone();
    census.set_capacity(1);
    let size = Viewport {
        width: 8,
        height: 8,
    };
    let policy = PresentationPolicy {
        game: crate::GameRendering::default(),
        receiver_gradients:
            worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
        presentation_cap_bytes: None,
        capture_pool: crate::CapturePoolPolicy::default(),
        recipes: false,
    };
    let result = Presentation::new(
        &context,
        COLOR,
        [size, size],
        crate::tests::CLAMP,
        None,
        &policy,
    );
    assert!(
        matches!(&result,
            Err(ViewerError::Configuration(ConfigurationError::Memory(refusal)))
                if refusal.bytes > 1 && refusal.free <= 1),
        "creation was not a census refusal"
    );
    census.set_capacity(50_000);
    let mut presentation = Presentation::new(
        &context,
        COLOR,
        [size, size],
        crate::tests::CLAMP,
        None,
        &policy,
    )
    .unwrap();
    let large = Viewport {
        width: 128,
        height: 128,
    };
    let result = presentation.resize(&context, large, large);
    assert!(
        matches!(&result,
            Err(ViewerError::Configuration(ConfigurationError::Memory(refusal)))
                if refusal.bytes > 50_000 && refusal.free <= 50_000),
        "resize was not a census refusal"
    );
    assert_eq!(presentation.capture_size, size);
}

/// Shadow depth fitting draws the depth and normal prepass, so an HDR frame that fits shadows
/// owns and budgets that prepass even without SSAO or SSR.
#[test]
fn hdr_depth_fitting_reserves_the_prepass_it_draws() {
    use worldrunner_render_plan::{
        SceneDepthAdoption, SceneDepthFitting, SceneDepthMinimumSpan, SceneDepthSplits,
    };
    let plain = crate::tests::scene(false).effects().unwrap().clone();
    assert!(plain.ssao().is_none() && plain.ssr().is_none());
    let fitted = plain
        .clone()
        .with_depth_fitting(SceneDepthFitting {
            near_step_mm: 100,
            far_step_mm: 1000,
            minimum_span_mm: 1000,
            minimum_span_policy: SceneDepthMinimumSpan::ExtendNear,
            active_maximum_mm: None,
            splits: SceneDepthSplits::Practical {
                lambda_micro: 500_000,
            },
            adoption: SceneDepthAdoption::FrameIndexed {
                latency_frames: 2,
                contraction_frames: 0,
            },
        })
        .unwrap();
    let hdr = crate::FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let (without, without_bytes) = fitting_inventory(hdr, &plain);
    let (with, with_bytes) = fitting_inventory(hdr, &fitted);
    assert_eq!(without, None);
    assert_eq!(with, fitted.depth_fitting().copied());
    // At least the prepass normals (Rgba16Float) and their float depth.
    assert!(with_bytes >= without_bytes + 65 * 49 * (8 + 4));
}

fn fitting_inventory(
    profile: crate::FrameProfile,
    effects: &worldrunner_render_plan::SceneEffects,
) -> (Option<worldrunner_render_plan::SceneDepthFitting>, u64) {
    let (settings, _) = setup::configuration(
        wgpu::Features::empty(),
        COLOR,
        Viewport {
            width: 65,
            height: 49,
        },
        profile,
        Some(effects),
    )
    .unwrap();
    let bytes = settings
        .allocations()
        .validate(&wgpu::Limits::default())
        .unwrap();
    (settings.depth_fitting, bytes)
}
