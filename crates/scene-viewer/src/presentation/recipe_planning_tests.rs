use crate::{
    CaptureJitter, CaptureOutput, PresentationCapture, RetainedCaptureRecipe, RetainedUpdate,
};
use worldrunner_render_gpu::configuration::{AllocationBudgetPolicy, ConfigurationError};

#[test]
fn endpoint_seed_storage_reaches_presentation_plan_and_derived_budget() {
    use SceneWaterSeedCoordinates::{EndpointClamped, Repeat};
    use SceneWaterSeedSampling::{Fragment, Vertex};
    use worldrunner_render_plan::{
        SceneWaterFlowCoordinates, SceneWaterSeedCoordinates, SceneWaterSeedSampling, TextureHandle,
    };
    let scene = crate::tests::scene(true);
    let effects = scene.effects().unwrap();
    let mut body = effects.water().unwrap().clone();
    body.material.flow = Some(TextureHandle::from_raw(0));
    let limits = wgpu::Limits::default();
    let options = crate::ViewerOptions {
        frame_profile: crate::FrameProfile::Hdr {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
        },
        ..crate::tests::options()
    };
    let policy = AllocationBudgetPolicy::Derived {
        headroom_bytes: 0,
        granularity_bytes: 1,
        cap_bytes: None,
    };
    let mut totals = Vec::new();
    for (mode, stage) in [
        (Repeat, Fragment),
        (EndpointClamped, Fragment),
        (Repeat, Vertex),
        (EndpointClamped, Vertex),
    ] {
        body.material.flow_seed_sampling = stage;
        body.material.flow_coordinates = Some(SceneWaterFlowCoordinates {
            origin_millimeters: [0; 2],
            tile_millimeters: [1000; 2],
            mode,
        });
        let effects = effects
            .clone()
            .with_water_bodies(vec![body.clone()])
            .unwrap();
        let plan = crate::plan_presentation(
            [32, 24],
            &options,
            Some(&effects),
            &limits,
            wgpu::Features::empty(),
            crate::PresentationPlanning {
                capture: PresentationCapture::Ordinary,
                retained_effect_history: false,
            },
        )
        .unwrap();
        let required = plan.validate(&limits).unwrap();
        assert_eq!(policy.resolve::<()>(required).unwrap().0, required);
        totals.push(required);
    }
    assert_eq!(totals[1], totals[0] + 48);
    assert_eq!(&totals[..2], &totals[2..]);
}

#[test]
fn water_recipe_plans_match_host_descriptors_at_both_backing_scales() {
    let limits = wgpu::Limits::default();
    let scene = crate::tests::scene(true);
    for samples in [1, 4] {
        let options = crate::ViewerOptions {
            frame_profile: crate::FrameProfile::Hdr {
                samples,
                tone_map: crate::ToneMap::Reinhard,
            },
            ..crate::tests::options()
        };
        for size in [[320, 240], [640, 480]] {
            for (supersample, temporal) in [(1, 1), (2, 1), (1, 4)] {
                let recipe = RetainedCaptureRecipe::new(
                    supersample,
                    temporal,
                    CaptureJitter::None,
                    false,
                    vec![CaptureOutput::Srgb8],
                    256 * 1024 * 1024,
                )
                .unwrap();
                verify_recipe_plan(size, &options, scene.effects(), &recipe, &limits);
            }
        }
    }
}

fn assert_native_readback_limit(
    options: &crate::ViewerOptions,
    effects: Option<&worldrunner_render_plan::SceneEffects>,
    recipe: &RetainedCaptureRecipe,
    required: u64,
) {
    let plan = |capture, max_buffer_size| {
        crate::plan_presentation(
            [513, 256],
            options,
            effects,
            &wgpu::Limits {
                max_buffer_size,
                ..wgpu::Limits::default()
            },
            wgpu::Features::empty(),
            crate::PresentationPlanning {
                capture,
                retained_effect_history: false,
            },
        )
    };
    plan(PresentationCapture::Retained, required - 1).unwrap();
    plan(PresentationCapture::Recipe(recipe), required).unwrap();
    match plan(PresentationCapture::Recipe(recipe), required - 1) {
        Err(crate::ViewerError::Configuration(ConfigurationError::Invalid(reason))) => {
            assert_eq!(reason, "readback buffer limit");
        }
        Err(error) => panic!("unexpected recipe refusal: {error:?}"),
        Ok(_) => panic!("admitted a {required}-byte readback one byte over the buffer limit"),
    }
}

#[test]
fn hdr_recipe_readback_respects_its_padded_buffer_limit() {
    let options = crate::ViewerOptions {
        frame_profile: crate::FrameProfile::Hdr {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
        },
        ..crate::tests::options()
    };
    let recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::LinearHdr],
        u64::MAX,
    )
    .unwrap();
    // 513 RGBA16F pixels need 4,104 bytes before row alignment.
    assert_native_readback_limit(&options, None, &recipe, 4_352 * 256);
}

#[test]
fn confidence_readback_packs_sample_lanes_at_the_rounded_trace_extent() {
    let (_, effects, options) = pending_ssr(true);
    let effects = effects
        .with_ssr(worldrunner_render_plan::SceneSsr {
            enabled: true,
            resolution_scale_micro: 500_000,
            ..Default::default()
        })
        .unwrap();
    // Half-resolution trace: four 257-pixel lanes per row, 128 rows.
    assert_native_readback_limit(
        &options,
        Some(&effects),
        &ssr_recipe(1, u64::MAX),
        8_448 * 128,
    );
}

fn verify_recipe_plan(
    size: [u32; 2],
    options: &crate::ViewerOptions,
    effects: Option<&worldrunner_render_plan::SceneEffects>,
    recipe: &RetainedCaptureRecipe,
    limits: &wgpu::Limits,
) {
    let planned = crate::plan_presentation(
        size,
        options,
        effects,
        limits,
        wgpu::Features::empty(),
        crate::PresentationPlanning {
            capture: PresentationCapture::Recipe(recipe),
            retained_effect_history: false,
        },
    )
    .unwrap();
    let raster = recipe.render_size(size).unwrap();
    let viewport = worldrunner_render_scene::Viewport {
        width: raster[0],
        height: raster[1],
    };
    let (mut settings, _) = super::setup::configuration(
        wgpu::Features::empty(),
        super::COLOR,
        viewport,
        options.frame_profile,
        effects,
    )
    .unwrap();
    settings.additional = super::planning::additional(viewport, Some(256 * 1024 * 1024));
    assert_eq!(
        planned.validate(limits),
        settings.allocations().validate(limits)
    );
    let mut peak = crate::plan_presentation(
        size,
        options,
        effects,
        limits,
        wgpu::Features::empty(),
        crate::PresentationPlanning {
            capture: PresentationCapture::Retained,
            retained_effect_history: false,
        },
    )
    .unwrap();
    let ordinary = peak.validate(limits).unwrap();
    peak.extend(planned);
    let required = peak.validate(limits).unwrap();
    assert!(required > ordinary);
    let policy = AllocationBudgetPolicy::Derived {
        headroom_bytes: 1024,
        granularity_bytes: 4096,
        cap_bytes: None,
    };
    assert!(policy.resolve::<()>(required).unwrap().0 >= required + 1024);
}

#[test]
fn opaque_capture_planning_uses_the_shared_pool_and_checks_term_storage() {
    let options = crate::tests::options();
    let limits = wgpu::Limits::default();
    let recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![
            CaptureOutput::Albedo,
            CaptureOutput::SunVisibility,
            CaptureOutput::DirectDiffuse,
            CaptureOutput::AmbientDiffuse,
            CaptureOutput::EnvironmentSpecular,
            CaptureOutput::SunSpecular,
        ],
        1024 * 1024,
    )
    .unwrap();
    verify_recipe_plan([32, 32], &options, None, &recipe, &limits);
    let too_small = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::Albedo],
        1,
    )
    .unwrap();
    assert!(
        crate::plan_presentation(
            [32, 32],
            &options,
            None,
            &limits,
            wgpu::Features::empty(),
            crate::PresentationPlanning {
                capture: PresentationCapture::Recipe(&too_small),
                retained_effect_history: false,
            }
        )
        .is_err()
    );
}

#[test]
fn term_recipe_exceeding_empty_pool_is_rejected_by_planning_and_admission() {
    let options = crate::ViewerOptions {
        size: [2048, 2048],
        ..crate::tests::options()
    };
    let recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::Albedo, CaptureOutput::SunVisibility],
        512 * 1024 * 1024,
    )
    .unwrap();
    let expected = crate::CaptureRequestError::RecipeBudget {
        required: 436_207_616,
        limit: 268_435_456,
    };
    let mut host =
        crate::RetainedHost::new(crate::renderer::retained_tests::source(), options.clone())
            .unwrap();
    assert_eq!(
        host.request_capture_recipe(0, recipe.clone()),
        Err(expected)
    );
    let planned = crate::plan_presentation(
        options.size,
        &options,
        None,
        &wgpu::Limits::default(),
        wgpu::Features::empty(),
        crate::PresentationPlanning {
            capture: PresentationCapture::Recipe(&recipe),
            retained_effect_history: false,
        },
    );
    assert!(matches!(planned, Err(crate::ViewerError::Capture(error)) if error == expected));
}

fn pending_ssr(
    enabled: bool,
) -> (
    crate::RetainedHost,
    worldrunner_render_plan::SceneEffects,
    crate::ViewerOptions,
) {
    let mut options = crate::tests::options();
    options.frame_profile = crate::FrameProfile::Hdr {
        samples: 4,
        tone_map: crate::ToneMap::Reinhard,
    };
    let mut host = crate::RetainedHost::new(crate::tests::scene(false), options.clone()).unwrap();
    let effects = host
        .scene()
        .effects()
        .unwrap()
        .clone()
        .with_ssr(worldrunner_render_plan::SceneSsr {
            enabled,
            ..Default::default()
        })
        .unwrap();
    host.apply(crate::RetainedUpdate::Settings(Box::new(effects.clone())))
        .unwrap();
    (host, effects, options)
}

fn planner_result(
    options: &crate::ViewerOptions,
    effects: &worldrunner_render_plan::SceneEffects,
    recipe: &RetainedCaptureRecipe,
) -> Result<(), crate::CaptureRequestError> {
    match crate::plan_presentation(
        options.size,
        options,
        Some(effects),
        &wgpu::Limits::default(),
        wgpu::Features::empty(),
        crate::PresentationPlanning {
            capture: PresentationCapture::Recipe(recipe),
            retained_effect_history: false,
        },
    ) {
        Ok(_) => Ok(()),
        Err(crate::ViewerError::Capture(error)) => Err(error),
        Err(error) => panic!("unexpected presentation error: {error:?}"),
    }
}

fn ssr_recipe(samples: u32, max_bytes: u64) -> RetainedCaptureRecipe {
    RetainedCaptureRecipe::new(
        1,
        samples,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::SsrConfidence],
        max_bytes,
    )
    .unwrap()
}

fn assert_refusal(
    enabled: bool,
    recipe: &RetainedCaptureRecipe,
    expected: crate::CaptureRequestError,
) {
    let (mut host, effects, options) = pending_ssr(enabled);
    assert_eq!(
        host.request_capture_recipe(1, recipe.clone()),
        Err(expected)
    );
    assert_eq!(host.request_capture(1), Ok(0), "refusal consumed an ID");
    assert_eq!(planner_result(&options, &effects, recipe), Err(expected));
}

#[test]
fn recipe_plan_rejects_unavailable_output() {
    assert_refusal(
        false,
        &ssr_recipe(1, u64::MAX),
        crate::CaptureRequestError::FeatureUnavailable {
            output: CaptureOutput::SsrConfidence,
        },
    );
}

#[test]
fn recipe_plan_checks_availability_before_storage() {
    assert_refusal(
        false,
        &ssr_recipe(1, 1),
        crate::CaptureRequestError::FeatureUnavailable {
            output: CaptureOutput::SsrConfidence,
        },
    );
}

#[test]
fn recipe_plan_rejects_accumulated_feature_capture() {
    assert_refusal(
        true,
        &ssr_recipe(2, u64::MAX),
        crate::CaptureRequestError::UnsupportedRecipe,
    );
}

#[test]
fn recipe_plan_accepts_available_single_sample_feature() {
    let (mut host, effects, options) = pending_ssr(true);
    let recipe = ssr_recipe(1, u64::MAX);
    assert_eq!(host.request_capture_recipe(1, recipe.clone()), Ok(0));
    assert_eq!(planner_result(&options, &effects, &recipe), Ok(()));
}

fn check_fitted_output(output: CaptureOutput, available: bool) {
    use crate::renderer::{retained_tests, sdsm_tests};
    let fitted = sdsm_tests::fitted_scene();
    let effects = fitted.effects().unwrap();
    assert!(effects.ssao().is_none() && effects.ssr().is_none());
    let options = crate::ViewerOptions {
        shadows: Some(retained_tests::shadow_settings()),
        frame_profile: crate::FrameProfile::Hdr {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
        },
        ..crate::tests::options()
    };
    let mut host = crate::RetainedHost::new(retained_tests::source(), options.clone()).unwrap();
    let recipe =
        RetainedCaptureRecipe::new(1, 1, CaptureJitter::None, false, vec![output], u64::MAX)
            .unwrap();
    let unavailable = crate::CaptureRequestError::FeatureUnavailable { output };
    assert_eq!(
        host.request_capture_recipe(0, recipe.clone()),
        Err(unavailable)
    );
    host.apply(RetainedUpdate::Settings(Box::new(effects.clone())))
        .unwrap();
    let planned = planner_result(&options, effects, &recipe);
    let requested = host.request_capture_recipe(1, recipe);
    if available {
        assert_eq!((planned, requested), (Ok(()), Ok(0)));
        assert_eq!(host.request_capture(1), Ok(1));
    } else {
        assert_eq!((planned, requested), (Err(unavailable), Err(unavailable)));
        assert_eq!(host.request_capture(1), Ok(0));
    }
}

#[test]
fn fitted_prepass_exposes_depth_without_ssao_or_ssr() {
    check_fitted_output(CaptureOutput::Depth, true);
}

#[test]
fn fitted_prepass_exposes_normals_without_ssao_or_ssr() {
    check_fitted_output(CaptureOutput::Normals, true);
}

#[test]
fn fitted_prepass_keeps_neutral_occlusion_unavailable() {
    check_fitted_output(CaptureOutput::AmbientOcclusion, false);
}

fn reflection_capture_inventory(
    stock: worldrunner_render_scene::compositor::StockReplacement,
    effects: &worldrunner_render_plan::SceneEffects,
    expected: &[(CaptureOutput, bool)],
) {
    let options = crate::ViewerOptions {
        game: super::game_tests::replacing(stock),
        shadows: Some(crate::renderer::retained_tests::shadow_settings()),
        ..crate::tests::options()
    };
    let mut host = crate::RetainedHost::new(crate::tests::scene(true), options.clone()).unwrap();
    host.apply(RetainedUpdate::Settings(Box::new(effects.clone())))
        .unwrap();
    let mut next = 0;
    for &(output, available) in expected {
        let recipe =
            RetainedCaptureRecipe::new(1, 1, CaptureJitter::None, false, vec![output], u64::MAX)
                .unwrap();
        let planned = planner_result(&options, effects, &recipe);
        let requested = host.request_capture_recipe(1, recipe);
        if available {
            assert_eq!((planned, requested), (Ok(()), Ok(next)), "{output:?}");
            next += 1;
        } else {
            let error = crate::CaptureRequestError::FeatureUnavailable { output };
            assert_eq!((planned, requested), (Err(error), Err(error)), "{output:?}");
        }
    }
    assert_eq!(host.request_capture(1), Ok(next));
}

fn water_reflections() -> worldrunner_render_plan::SceneEffects {
    crate::tests::scene(true)
        .effects()
        .unwrap()
        .clone()
        .with_ssr(worldrunner_render_plan::SceneSsr {
            enabled: true,
            hit_facing: worldrunner_render_plan::SceneSsrHitFacing::AnyForWaterReceivers,
            ..Default::default()
        })
        .unwrap()
}

#[test]
fn replacing_reflections_removes_stock_products_and_their_sole_prepass() {
    use CaptureOutput::{
        AmbientOcclusion, Depth, Normals, Specular, SsrConfidence, SsrConfidenceWater,
    };
    reflection_capture_inventory(
        worldrunner_render_scene::compositor::StockReplacement::REFLECTIONS,
        &water_reflections(),
        &[
            (SsrConfidence, false),
            (Specular, false),
            (SsrConfidenceWater, false),
            (Depth, false),
            (Normals, false),
            (AmbientOcclusion, false),
        ],
    );
}

#[test]
fn replacing_water_removes_only_the_water_confidence_bank() {
    reflection_capture_inventory(
        worldrunner_render_scene::compositor::StockReplacement::WATER,
        &water_reflections(),
        &[
            (CaptureOutput::SsrConfidence, true),
            (CaptureOutput::Specular, true),
            (CaptureOutput::SsrConfidenceWater, false),
        ],
    );
}

#[test]
fn independent_prepasses_survive_reflection_replacement() {
    use worldrunner_render_scene::compositor::StockReplacement;
    let fitted = crate::renderer::sdsm_tests::fitted_scene();
    reflection_capture_inventory(
        StockReplacement::REFLECTIONS,
        fitted.effects().unwrap(),
        &[
            (CaptureOutput::Depth, true),
            (CaptureOutput::Normals, true),
            (CaptureOutput::AmbientOcclusion, false),
        ],
    );
    let mut parts = crate::tests::effects_parts(true);
    parts.ssao = Some(super::capture_pool_tests::gather());
    let effects = worldrunner_render_plan::SceneEffects::new(parts).unwrap();
    reflection_capture_inventory(
        StockReplacement::REFLECTIONS,
        &effects,
        &[(CaptureOutput::AmbientOcclusion, true)],
    );
}

#[test]
fn intact_reflections_supply_both_stock_confidence_banks() {
    reflection_capture_inventory(
        worldrunner_render_scene::compositor::StockReplacement::NONE,
        &water_reflections(),
        &[
            (CaptureOutput::SsrConfidence, true),
            (CaptureOutput::SsrConfidenceWater, true),
        ],
    );
}

fn mixed_resolution_options() -> crate::ViewerOptions {
    crate::ViewerOptions {
        size: [64, 64],
        frame_profile: crate::FrameProfile::HdrUpscaled {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
            scale: worldrunner_render_plan::post::RenderScale::new(500_000).unwrap(),
            upscale: worldrunner_render_plan::post::UpscaleSettings {
                mode: worldrunner_render_plan::post::UpscaleMode::Easu,
                sharpness: None,
            },
        },
        capture_pool: crate::CapturePoolPolicy::Fixed(1_000_000),
        ..crate::tests::options()
    }
}

// Both rows are already aligned: 64 RGBA8 texels and 32 RGBA16Float texels.
const MIXED_BYTES: u64 = 64 * 64 * 12 + 32 * 32 * 40;
const ACCUMULATED_BYTES: u64 = 64 * 64 * (12 + 40 + 2 * 48 + 4);

fn check_mixed_budget(temporal_samples: u32, limit: u64, required: u64) {
    let options = mixed_resolution_options();
    let mut host = crate::RetainedHost::new(crate::tests::scene(false), options.clone()).unwrap();
    let recipe = RetainedCaptureRecipe::new(
        1,
        temporal_samples,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::Srgb8, CaptureOutput::LinearHdr],
        limit,
    )
    .unwrap();
    let planned = planner_result(&options, host.scene().effects().unwrap(), &recipe);
    let admitted = host.request_capture_recipe(0, recipe);
    if limit < required {
        let error = crate::CaptureRequestError::RecipeBudget { required, limit };
        assert_eq!((planned, admitted), (Err(error), Err(error)));
        assert_eq!(host.request_capture(0), Ok(0));
    } else {
        assert_eq!((planned, admitted), (Ok(()), Ok(0)));
        assert_eq!(host.request_capture(0), Ok(1));
    }
}

#[test]
fn ordinary_mixed_resolution_recipe_fits_its_exact_product_budget() {
    check_mixed_budget(1, MIXED_BYTES, MIXED_BYTES);
}

#[test]
fn ordinary_mixed_resolution_recipe_rejects_one_byte_below_and_preserves_id() {
    check_mixed_budget(1, MIXED_BYTES - 1, MIXED_BYTES);
}

#[test]
fn accumulated_mixed_resolution_recipe_keeps_full_extent_storage_charges() {
    check_mixed_budget(2, ACCUMULATED_BYTES - 1, ACCUMULATED_BYTES);
    check_mixed_budget(2, ACCUMULATED_BYTES, ACCUMULATED_BYTES);
}

fn check_wide_surface(temporal_samples: u32, required: u64) {
    let surface = [5120, 80];
    let mut options = mixed_resolution_options();
    options.capture_pool = crate::CapturePoolPolicy::Fixed(required);
    let mut host = crate::RetainedHost::new(crate::tests::scene(false), options.clone()).unwrap();
    let _ = host.input(crate::RetainedInput::Resized(surface));
    let recipe = |limit| {
        RetainedCaptureRecipe::new(
            1,
            temporal_samples,
            CaptureJitter::None,
            false,
            vec![CaptureOutput::Srgb8, CaptureOutput::LinearHdr],
            limit,
        )
        .unwrap()
    };
    let exact = recipe(required);
    crate::plan_presentation(
        surface,
        &options,
        host.scene().effects(),
        &wgpu::Limits::default(),
        wgpu::Features::empty(),
        crate::PresentationPlanning {
            capture: PresentationCapture::Recipe(&exact),
            retained_effect_history: false,
        },
    )
    .unwrap();
    let limit = required - 1;
    let short = host.request_capture_recipe(0, recipe(limit));
    let fit = host.request_capture_recipe(0, exact);
    assert_eq!(
        (short, fit),
        (
            Err(crate::CaptureRequestError::RecipeBudget { required, limit }),
            Ok(0)
        )
    );
    assert_eq!(host.size(), surface);
}

#[test]
fn wide_surface_bounds_the_scene_before_applying_render_scale() {
    // The ordinary 4096 x 64 raster is halved by EASU. The display stays native.
    check_wide_surface(1, 5120 * 80 * 12 + 2048 * 32 * 40);
}

#[test]
fn wide_surface_accumulation_keeps_the_full_recipe_raster() {
    check_wide_surface(2, 5120 * 80 * (12 + 40 + 2 * 48 + 4));
}
