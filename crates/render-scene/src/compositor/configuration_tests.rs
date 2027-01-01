#[test]
fn startup_admission_counts_only_gpu_bytes_after_budget_validation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let mut settings =
        RendererConfiguration::new([8, 8], wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    settings.additional.cpu("host capture", 7_168);
    settings
        .additional
        .shared_cpu("host pool", 256 * 1024 * 1024);
    let mut staging = AllocationSet::default();
    staging.readback("startup staging", [16, 16], 4, 3);
    settings.additional.extend(staging.counted_at_creation());
    let required = settings
        .allocations()
        .validate(&context.device().limits())
        .unwrap();
    assert_eq!(required, 256 * 1024 * 1024 + 20_224);
    let gpu = 13_056;
    let census = context.submission().census();
    let baseline = census.snapshot();
    assert_short_device_is_typed_and_releases(&context, &settings, required, gpu, &baseline);

    census.set_capacity(gpu);
    let renderer = ConfiguredFrameRenderer::new_with(
        &context,
        settings.clone(),
        AllocationBudget(required),
        None,
        |settings, carried| allocate(&context, settings, carried),
    )
    .unwrap();
    assert_eq!(census.snapshot().total(), 768);
    assert_eq!(
        renderer.state.resident_bytes(&context.device().limits()),
        Ok(required)
    );
    drop(renderer);
    assert_eq!(census.snapshot(), baseline);
    assert_budget_failure_precedes_device_failure(&context, settings, required, gpu, &baseline);
}

fn assert_short_device_is_typed_and_releases(
    context: &GpuContext,
    settings: &RendererConfiguration,
    required: u64,
    gpu: u64,
    baseline: &worldrunner_render_gpu::census::CensusSnapshot,
) {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    let census = context.submission().census();
    census.set_capacity(gpu - 1);
    let result = ConfiguredFrameRenderer::new_with(
        context,
        settings.clone(),
        AllocationBudget(required),
        None,
        |_, _| panic!("device preflight must precede allocation"),
    );
    assert_eq!(
        result.err(),
        Some(ConfigurationError::Memory(MemoryRefusal {
            owner: "renderer generation".into(),
            class: ResourceClass::RenderTarget,
            bytes: gpu,
            free: gpu - 1,
            cause: None,
        }))
    );
    assert_eq!(&census.snapshot(), baseline);
}

fn assert_budget_failure_precedes_device_failure(
    context: &GpuContext,
    settings: RendererConfiguration,
    required: u64,
    gpu: u64,
    baseline: &worldrunner_render_gpu::census::CensusSnapshot,
) {
    let census = context.submission().census();
    let short_budget = required - 1;
    census.set_capacity(gpu - 1);
    let result = ConfiguredFrameRenderer::new_with(
        context,
        settings,
        AllocationBudget(short_budget),
        None,
        |_, _| panic!("budget preflight must precede device admission"),
    );
    assert_eq!(
        result.err(),
        Some(ConfigurationError::Budget {
            required,
            budget: short_budget,
        })
    );
    assert_eq!(&census.snapshot(), baseline);
}

fn uploaded_reflection_maps(
    context: &GpuContext,
) -> crate::sky::preparation::PreparedEnvironmentMaps {
    let maps = reflection_maps(
        context,
        crate::sky::preparation::EnvironmentPreparation {
            convention: worldrunner_render_plan::SceneSpecularConvention::default(),
            cube_size: 2,
            source_lod_tail: 1,
            mip_count: 2,
            specular_intensity_micro: 1_000_000,
            lut_size: 1,
            samples: 8,
        },
    );
    let (cube, lut) = maps.views().unwrap();
    crate::sky::preparation::PreparedEnvironmentMaps::from_uploaded(
        cube.texture(),
        lut.texture(),
        maps.convention(),
        2_000_000,
    )
    .unwrap()
}

#[test]
fn scene_environment_consumers_isolate_water_and_reflections() {
    use worldrunner_render_plan::SceneEnvironmentConsumers::{Both, Reflections, Water};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let maps = uploaded_reflection_maps(&context);
    let mut settings = RendererConfiguration::new(
        [5, 3],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        ToneMap::Reinhard,
    );
    settings.ssr = Some(worldrunner_render_plan::SceneSsr::default());
    settings.water = vec![environment_water_body()];
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(1_000_000)).unwrap();
    for consumers in [Water, Reflections, Both, Reflections, Water] {
        renderer.clear_environment(context.device());
        renderer
            .set_scene_environment(context.device(), &maps, consumers)
            .unwrap();
        let current = renderer.state.current();
        let ssr = &current.ssr.as_ref().unwrap().environment;
        let water = &current.water.as_ref().unwrap().environment;
        let (cube, lut) = maps.views().unwrap();
        assert_eq!(
            ssr_intensity(current),
            if consumers.reflections() {
                2_000_000
            } else {
                1_000_000
            }
        );
        assert_eq!(
            current.water.as_ref().unwrap().environment_intensity_micro,
            if consumers.water() {
                2_000_000
            } else {
                1_000_000
            }
        );
        for (actual, expected) in [(ssr, consumers.reflections()), (water, consumers.water())] {
            assert_eq!(actual[0].texture() == cube.texture(), expected);
            assert_eq!(actual[1].texture() == lut.texture(), expected);
        }
        assert_eq!(
            current.environment_conventions[0].is_some(),
            consumers.reflections()
        );
        assert_eq!(
            current.environment_conventions[1].is_some(),
            consumers.water()
        );
    }
}

fn environment_water_body() -> worldrunner_render_plan::SceneWaterBody {
    worldrunner_render_plan::SceneWaterBody {
        material: worldrunner_render_plan::SceneWaterSettings::STOCK,
        surface: worldrunner_render_plan::SceneWaterSurface::Rectangle,
        flow_millimeters_per_second: [0; 2],
        height_millimeters: 0,
        east_min_millimeters: -10000,
        north_min_millimeters: -10000,
        east_extent_millimeters: 20000,
        north_extent_millimeters: 20000,
        color_micro: [50000, 200_000, 250_000],
        absorption_micro: [300_000, 100_000, 50000],
        roughness_micro: 200_000,
    }
}

#[test]
fn reflection_mip_inventory_counts_physical_storage_once() {
    use worldrunner_render_plan::{SceneSsr, SceneSsrPyramid};
    let _session = crate::test_support::SceneTestSession::acquire();
    let limits = wgpu::Limits::default();
    for (size, samples) in [([257, 5], 1), ([257, 5], 4), ([5, 257], 4), ([1, 1], 1)] {
        let config = FrameConfig::new(size, wgpu::TextureFormat::Rgba16Float, samples);
        let policy = SceneSsr {
            radiance_pyramid: SceneSsrPyramid::Full,
            ..Default::default()
        };
        let mut set = AllocationSet::default();
        radiance_allocations(config, &policy, &mut set);
        let logical = policy.radiance_extents(size);
        let [width, height] = crate::ssr::pyramid::storage_extent(config, &policy).unwrap();
        let mut bytes = 0u64;
        for level in 0..logical.len() {
            bytes += u64::from((width >> level).max(1)) * u64::from((height >> level).max(1)) * 8;
        }
        bytes += u64::try_from(logical.len() - 1).unwrap() * 16;
        assert_eq!(set.validate(&limits).unwrap(), bytes);
    }
}

use super::*;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{AdaptiveExposure, BufferReadback, Readback};

#[test]
fn initial_allocation_reports_loss_before_success_or_validation_failure() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for fail in [false, true] {
        let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
        let settings = RendererConfiguration::new(
            [5, 3],
            wgpu::TextureFormat::Rgba8UnormSrgb,
            worldrunner_render_post::ToneMap::Clamp,
        );
        let result = ConfiguredFrameRenderer::new_with(
            &context,
            settings,
            AllocationBudget(4096),
            None,
            |settings, carried| {
                let renderer = allocate(&context, settings, carried);
                context
                    .submission()
                    .report_device_loss("injected allocation loss".into());
                if fail {
                    Err(
                        worldrunner_render_gpu::configuration::DriverAllocationError::Validation(
                            "invalid handle after loss".into(),
                        )
                        .into(),
                    )
                } else {
                    renderer
                }
            },
        );
        assert!(matches!(
            result,
            Err(ConfigurationError::Submission(
                worldrunner_render_gpu::submission::SubmitError::DeviceLost(_)
            ))
        ));
        assert!(context.submission().is_idle());
    }
}

#[test]
fn required_timing_preserves_marker_memory_refusal_and_releases_failed_inventory() {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context =
        GpuContext::shared_for_test_with_features(wgpu::Features::TIMESTAMP_QUERY).unwrap();
    let mut settings =
        RendererConfiguration::new([5, 3], wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    settings.timing = TimingMode::Required;
    let required = settings
        .allocations()
        .validate(&context.device().limits())
        .unwrap();
    let census = context.submission().census();
    let baseline = census.snapshot();

    assert_timing_preflight(&context, &settings, required);
    census.set_capacity(required);
    let mut competing = None;
    let result = ConfiguredFrameRenderer::new_with(
        &context,
        settings.clone(),
        AllocationBudget(required),
        None,
        |settings, carried| {
            // Admission has succeeded. Leave only the last marker one byte short.
            competing = Some(census.reserve(ResourceClass::Staging, "peer", 1).unwrap());
            allocate(&context, settings, carried)
        },
    );
    let expected = MemoryRefusal {
        owner: "timestamp submission marker".into(),
        class: ResourceClass::Staging,
        bytes: wgpu::MAP_ALIGNMENT,
        free: wgpu::MAP_ALIGNMENT - 1,
        cause: None,
    };
    assert_eq!(
        result.err(),
        Some(ConfigurationError::Allocation(PostError::Memory(expected)))
    );
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(required - 1));
    assert!(context.submission().is_idle());
    drop(competing);
    assert_eq!(census.free(), Some(required));

    let renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(required)).unwrap();
    assert_eq!(census.free(), Some(0));
    assert_eq!(census.snapshot().total(), u128::from(required));
    drop(renderer);
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(required));
    assert!(context.submission().is_idle());
}

fn assert_timing_preflight(context: &GpuContext, settings: &RendererConfiguration, required: u64) {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    let census = context.submission().census();
    census.set_capacity(required - 1);
    let result = ConfiguredFrameRenderer::new_with(
        context,
        settings.clone(),
        AllocationBudget(required),
        None,
        |_, _| panic!("preflight must reject before allocation"),
    );
    assert_eq!(
        result.err(),
        Some(ConfigurationError::Memory(MemoryRefusal {
            owner: "renderer generation".into(),
            class: ResourceClass::RenderTarget,
            bytes: required,
            free: required - 1,
            cause: None,
        }))
    );
    assert!(context.submission().is_idle());
}

#[test]
fn foreign_device_is_rejected_before_validation_or_allocation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let owner = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let foreign = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let settings = RendererConfiguration::new(
        [5, 3],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    let mut renderer =
        ConfiguredFrameRenderer::new(&owner, settings.clone(), AllocationBudget(4096)).unwrap();
    let before = renderer.targets().texture().clone();
    let prepared = foreign
        .submission()
        .prepare(foreign.device(), |_, _| Ok::<_, ()>(()))
        .unwrap();
    let mut invalid = settings.clone();
    invalid.frame.size = [0, 0];
    assert!(matches!(
        renderer.reconfigure(&foreign, invalid),
        Err(ConfigurationError::ForeignDevice)
    ));
    assert!(matches!(
        renderer.reconfigure(&foreign, settings.clone()),
        Err(ConfigurationError::ForeignDevice)
    ));
    assert_eq!(renderer.targets().texture(), &before);
    assert_eq!(renderer.generation(), 0);
    assert_eq!(renderer.configuration().frame.size, [5, 3]);
    assert!(owner.submission().is_idle());
    prepared.cancel();
    renderer.reconfigure(&owner, settings).unwrap();
    assert_eq!(renderer.generation(), 1);
}

#[test]
fn timing_changes_are_rejected_without_changing_inventory() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let settings = RendererConfiguration::new(
        [5, 3],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(4096)).unwrap();
    let before = renderer.targets().texture().clone();
    let mut timing = settings;
    timing.timing = TimingMode::Required;
    assert!(matches!(
        renderer.reconfigure(&context, timing),
        Err(ConfigurationError::Invalid(_))
    ));
    assert_eq!(renderer.configuration().timing, TimingMode::Disabled);
    assert_eq!(renderer.targets().texture(), &before);
    assert_eq!(renderer.generation(), 0);
}

#[test]
fn stock_inventory_matches_hand_computed_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let settings = RendererConfiguration::new(
        [5, 3],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Reinhard,
    );
    // One resolved Rgba16Float target and one depth32 target.
    assert_eq!(
        settings
            .allocations()
            .validate(&wgpu::Limits::default())
            .unwrap(),
        5 * 3 * (8 + 4)
    );
    let mut hdr = settings;
    hdr.frame.samples = 4;
    assert_eq!(
        hdr.allocations()
            .validate(&wgpu::Limits::default())
            .unwrap(),
        5 * 3 * (8 + 8 * 4 + 4 * 4)
    );
}
#[test]
fn replacement_preserves_history_and_rejection_preserves_targets() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let mut settings = RendererConfiguration::new(
        [5, 3],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(4096)).unwrap();
    let before = renderer.targets().texture().clone();
    settings.frame.size = [100, 100];
    assert!(matches!(
        renderer.reconfigure(&context, settings),
        Err(ConfigurationError::Budget { .. })
    ));
    assert_eq!(renderer.targets().texture(), &before);
    assert_eq!(renderer.generation(), 0);
    let mut settings = renderer.configuration().clone();
    settings.frame.size = [7, 3];
    renderer.reconfigure(&context, settings).unwrap();
    assert_eq!(renderer.targets().config().size, [7, 3]);
    assert_eq!(renderer.generation(), 1);
}

#[test]
fn exposure_history_and_stock_output_survive_replacement() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let mut settings = RendererConfiguration::new(
        [5, 3],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        ToneMap::Reinhard,
    );
    settings.post.adaptive = Some(adaptive_settings());
    let mut control =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(100_000))
            .unwrap();
    let mut candidate =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(100_000))
            .unwrap();
    candidate.reset_exposure();
    control.reset_exposure();
    assert_eq!(
        capture(&context, &mut control),
        capture(&context, &mut candidate)
    );
    let mut rejected = settings.clone();
    rejected.frame.size = [1000, 1000];
    assert!(matches!(
        candidate.reconfigure(&context, rejected),
        Err(ConfigurationError::Budget { .. })
    ));
    assert_eq!(
        capture(&context, &mut control),
        capture(&context, &mut candidate)
    );
    let old_exposure = candidate.history.exposure_buffer(0).unwrap().clone();
    candidate.reconfigure(&context, settings.clone()).unwrap();
    assert_eq!(candidate.history.exposure_buffer(0).unwrap(), &old_exposure);
    let expected = capture(&context, &mut control);
    assert_eq!(expected, capture(&context, &mut candidate));
    settings.frame.size = [9, 7];
    candidate.reconfigure(&context, settings).unwrap();
    let (control_bytes, exposure) = capture(&context, &mut control);
    let (candidate_bytes, resized_exposure) = capture(&context, &mut candidate);
    assert_eq!(exposure, resized_exposure);
    assert_eq!(&control_bytes[..4], &candidate_bytes[..4]);
}
fn capture(context: &GpuContext, renderer: &mut ConfiguredFrameRenderer) -> (Vec<u8>, Vec<u8>) {
    let device = context.device();
    let frame = renderer.configuration().frame;
    let output_config = FrameConfig::new(frame.size, wgpu::TextureFormat::Rgba8UnormSrgb, 1);
    let output = worldrunner_render_post::color_texture(
        device,
        "configuration output",
        frame.size,
        output_config.format,
    );
    let mut image = Readback::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        output_config,
        100_000,
    )
    .unwrap();
    let mut exposure = BufferReadback::new(device, 16, 16).unwrap();
    renderer.set_frame_delta(0.25).unwrap();
    let prepared = context
        .submission()
        .prepare(device, |encoder, _| {
            clear_scene(encoder, renderer);
            renderer
                .encode_output(
                    encoder,
                    &output.create_view(&wgpu::TextureViewDescriptor::default()),
                )
                .unwrap();
            image.encode(encoder, &output).unwrap();
            exposure
                .encode(encoder, renderer.history.exposure_buffer(0).unwrap())
                .unwrap();
            Ok::<_, ()>(())
        })
        .unwrap();
    let submission = prepared.submit().unwrap();
    device.poll(wgpu::PollType::Poll).unwrap();
    (
        image
            .read_encoded(device, Some(submission.clone().index().unwrap()))
            .unwrap(),
        exposure
            .read_encoded(device, Some(submission.index().unwrap()))
            .unwrap(),
    )
}

fn clear_scene(encoder: &mut wgpu::CommandEncoder, renderer: &ConfiguredFrameRenderer) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: renderer.targets().scene(),
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 0.1875,
                    g: 0.1875,
                    b: 0.1875,
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
}

#[test]
fn reflection_maps_and_composition_survive_both_replacement_paths() {
    use crate::sky::preparation::EnvironmentPreparation;
    use worldrunner_render_lighting::reflections::Composition;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let preparation = EnvironmentPreparation {
        convention: worldrunner_render_plan::SceneSpecularConvention::default(),
        cube_size: 2,
        source_lod_tail: 1,
        mip_count: 2,
        specular_intensity_micro: 1_000_000,
        lut_size: 1,
        samples: 8,
    };
    let maps = reflection_maps(&context, preparation);
    let views = maps.views().unwrap();
    let mut settings = RendererConfiguration::new(
        [5, 3],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        ToneMap::Reinhard,
    );
    settings.ssr = Some(worldrunner_render_plan::SceneSsr {
        enabled: true,
        max_steps: 64,
        thickness_millimeters: 100,
        roughness_cutoff_micro: 600_000,
        resolution_scale_micro: 1_000_000,
        ..Default::default()
    });
    let base = settings
        .allocations()
        .validate(&context.device().limits())
        .unwrap();
    let external = preparation
        .allocations()
        .unwrap()
        .validate(&context.device().limits())
        .unwrap();
    settings.additional = preparation.allocations().unwrap();
    assert_eq!(
        settings
            .allocations()
            .validate(&context.device().limits())
            .unwrap(),
        base + external
    );
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(100_000))
            .unwrap();
    renderer
        .set_reflection_environment(context.device(), &maps)
        .unwrap();
    let current = renderer.state.current_mut();
    current.resize(context.device(), [7, 5]).unwrap();
    let ssr = current.ssr.as_ref().unwrap();
    assert_eq!(ssr.environment[0].texture(), views.0.texture());
    assert_eq!(ssr.environment[1].texture(), views.1.texture());
    assert_eq!(ssr.composition, Composition::ReplaceEnvironment);
    settings.frame.size = [9, 7];
    renderer.reconfigure(&context, settings).unwrap();
    let ssr = renderer.state.current().ssr.as_ref().unwrap();
    assert_eq!(ssr.environment[0].texture(), views.0.texture());
    assert_eq!(ssr.environment[1].texture(), views.1.texture());
    assert_eq!(ssr.composition, Composition::ReplaceEnvironment);
}

fn reflection_maps(
    context: &GpuContext,
    preparation: crate::sky::preparation::EnvironmentPreparation,
) -> crate::sky::preparation::PreparedEnvironmentMaps {
    use crate::sky::preparation::encode;
    let source = crate::water::receivers::empty_environment(context.device());
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let maps = encode(
        context.device(),
        context.submission().census(),
        &mut encoder,
        &source[0],
        preparation,
        AllocationBudget(4096),
    )
    .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    maps
}

fn adaptive_settings() -> AdaptiveExposure {
    AdaptiveExposure {
        metering: worldrunner_render_post::ExposureMetering::TrimmedMean,
        log_range: [-8.0, 8.0],
        percentiles: [0.0, 1.0],
        key: 0.5,
        exposure_range: [0.1, 8.0],
        speeds: [2.0, 1.0],
        fixed_delta: Some(0.25),
        fixed_exposure: None,
    }
}

#[test]
fn authored_reflection_composition_changes_override_retained_service_selection() {
    use worldrunner_render_lighting::reflections::Composition;
    use worldrunner_render_plan::{SceneSsr, SceneSsrComposition};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let mut settings = RendererConfiguration::new(
        [5, 3],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        ToneMap::Reinhard,
    );
    settings.ssr = Some(SceneSsr::default());
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(100_000))
            .unwrap();
    assert_eq!(
        renderer.state.current().ssr.as_ref().unwrap().composition,
        Composition::Additive
    );
    for (selected, expected) in [
        (
            SceneSsrComposition::ReplaceEnvironment,
            Composition::ReplaceEnvironment,
        ),
        (SceneSsrComposition::Additive, Composition::Additive),
    ] {
        settings.ssr.as_mut().unwrap().composition = selected;
        renderer.reconfigure(&context, settings.clone()).unwrap();
        assert_eq!(
            renderer.state.current().ssr.as_ref().unwrap().composition,
            expected
        );
        renderer
            .state
            .current_mut()
            .resize(context.device(), [7, 5])
            .unwrap();
        assert_eq!(
            renderer.state.current().ssr.as_ref().unwrap().composition,
            expected
        );
    }
}

fn ssr_intensity(renderer: &FrameRenderer) -> u32 {
    renderer.ssr.as_ref().unwrap().environment_intensity_micro
}

#[test]
fn contour_reservation_counts_three_slots_of_ids_and_composite_resources() {
    let limits = wgpu::Limits::default();
    for samples in [1, 4] {
        let mut settings = RendererConfiguration::new(
            [32, 24],
            wgpu::TextureFormat::Rgba8UnormSrgb,
            worldrunner_render_post::ToneMap::Clamp,
        );
        settings.frame.samples = samples;
        assert!(!settings.contour_ids);
        let disabled = settings.allocations().validate(&limits).unwrap();
        settings.contour_ids = true;
        let enabled = settings.allocations().validate(&limits).unwrap();
        let ids = 32 * 24 * u64::from(samples) * 3;
        let composite = (32 * 24 * 16 + 96 * 256 + 32 + 32 + 16) * 3;
        assert_eq!(enabled - disabled, ids + composite);
        settings.contour_ids = false;
        assert_eq!(settings.allocations().validate(&limits).unwrap(), disabled);
    }
}

#[test]
fn frame_targets_count_as_render_targets_through_a_resize_until_the_renderer_drops() {
    use worldrunner_render_gpu::census::ResourceClass;
    let _session = crate::test_support::SceneTestSession::acquire();
    // Each test context has its own authority, so only this renderer counts here.
    let context = GpuContext::shared_for_test().unwrap();
    let census = context.submission().census().clone();
    let mut settings = RendererConfiguration::new(
        [64, 32],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        ToneMap::Reinhard,
    );
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(64 << 20))
            .unwrap();
    let small = census.snapshot().get(ResourceClass::RenderTarget);
    assert!(small > 0, "the census should report live render targets");
    settings.frame.size = [128, 64];
    renderer.reconfigure(&context, settings).unwrap();
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    renderer.collect();
    let large = census.snapshot().get(ResourceClass::RenderTarget);
    assert!(large > small, "{large} after a 4x resize, {small} before");
    drop(renderer);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 0);
}

#[test]
fn lent_environment_is_the_installed_reflection_cube_else_water() {
    use crate::compositor::EnvironmentConsumer;
    use worldrunner_render_plan::SceneEnvironmentConsumers::{Both, Reflections, Water};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let maps = uploaded_reflection_maps(&context);
    let mut settings = RendererConfiguration::new(
        [5, 3],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        ToneMap::Reinhard,
    );
    settings.ssr = Some(worldrunner_render_plan::SceneSsr::default());
    settings.water = vec![environment_water_body()];
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(1_000_000)).unwrap();
    assert!(renderer.state.current().lend_environment().is_none());
    let (cube, _) = maps.views().unwrap();
    for (consumers, expected) in [
        (Water, EnvironmentConsumer::Water),
        (Reflections, EnvironmentConsumer::Reflections),
        (Both, EnvironmentConsumer::Reflections),
    ] {
        renderer.clear_environment(context.device());
        renderer
            .set_scene_environment(context.device(), &maps, consumers)
            .unwrap();
        let lent = renderer.state.current().lend_environment().unwrap();
        assert_eq!(lent.consumer, expected);
        assert_eq!(&lent.texture, cube.texture());
        assert_eq!(lent.cube.texture(), cube.texture());
        assert_eq!(lent.mip_count, 2);
        assert!((lent.radiance_scale - 2.0).abs() < f32::EPSILON);
        assert_eq!(lent.convention, maps.convention());
        // The level the consumers sample for a roughness is the level filtered for it.
        for mip in 0..lent.mip_count {
            #[expect(clippy::cast_precision_loss, reason = "two levels")]
            let level = mip as f32;
            assert!((lent.level(lent.level_roughness(mip)) - level).abs() < 1e-6);
        }
    }
    renderer.clear_environment(context.device());
    assert!(renderer.state.current().lend_environment().is_none());
}

#[test]
fn frame_targets_count_once_and_a_replacement_needs_room_for_one_more_set() {
    use worldrunner_render_gpu::census::ResourceClass;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let census = context.submission().census().clone();
    let mut settings = RendererConfiguration::new(
        [64, 32],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        ToneMap::Reinhard,
    );
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(64 << 20))
            .unwrap();
    // One Rgba16Float colour target and one Depth32Float target.
    let targets = 64 * 32 * (8 + 4);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), targets);
    // Room for the second set and its small buffers, but not for a third set.
    let held = u64::try_from(census.snapshot().total()).unwrap();
    census.set_capacity(held + targets + 4096);
    settings.frame.size = [32, 64];
    renderer.reconfigure(&context, settings).unwrap();
    renderer.collect();
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), targets);
}

#[test]
fn retained_timing_ring_is_reserved_once_across_replacements() {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context =
        GpuContext::shared_for_test_with_features(wgpu::Features::TIMESTAMP_QUERY).unwrap();
    let census = context.submission().census();
    let mut first =
        RendererConfiguration::new([5, 3], wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
    first.timing = TimingMode::Required;
    let ring = worldrunner_render_post::allocation::timing_allocations()
        .validate(&context.device().limits())
        .unwrap();
    assert_eq!(ring, 344_120);
    let initial = first
        .allocations()
        .validate(&context.device().limits())
        .unwrap();
    assert_eq!(initial, 344_300);
    assert_eq!(initial + 336, 344_636);
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, first.clone(), AllocationBudget(initial + 336))
            .unwrap();
    let live = census.snapshot();
    assert_eq!(live.get(ResourceClass::Staging), ring);
    assert_eq!(live.total(), u128::from(initial));
    let original = renderer.targets().texture().clone();
    census.set_capacity(initial + 335);
    first.frame.size = [7, 4];
    assert_eq!(
        renderer.reconfigure(&context, first.clone()),
        Err(ConfigurationError::Memory(MemoryRefusal {
            owner: "renderer generation".into(),
            class: ResourceClass::RenderTarget,
            bytes: 336,
            free: 335,
            cause: None,
        }))
    );
    assert_eq!(renderer.generation(), 0);
    assert_eq!(renderer.targets().texture(), &original);
    assert_eq!(renderer.configuration().frame.size, [5, 3]);
    assert_eq!(census.snapshot(), live);
    assert_eq!(census.free(), Some(335));
    drop(original);
    census.set_capacity(initial + 336);
    renderer.reconfigure(&context, first).unwrap();
    assert_eq!(renderer.generation(), 1);
    renderer.collect();
    assert_eq!(census.snapshot().get(ResourceClass::Staging), ring);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 336);
    drop(renderer);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 0);
    assert_eq!(census.snapshot().get(ResourceClass::Staging), 0);
    assert_eq!(census.free(), Some(initial + 336));
}

#[test]
fn scene_replacement_counts_one_optional_ring_in_the_derived_budget() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for (features, ring) in [
        (wgpu::Features::empty(), 0),
        (wgpu::Features::TIMESTAMP_QUERY, 344_120),
    ] {
        let context = GpuContext::shared_for_test_with_features(features).unwrap();
        let census = context.submission().census();
        let limits = context.device().limits();
        let mut settings =
            RendererConfiguration::new([5, 3], wgpu::TextureFormat::Rgba8UnormSrgb, ToneMap::Clamp);
        settings.timing = TimingMode::Optional;
        let policy = |cap_bytes| AllocationBudgetPolicy::Derived {
            headroom_bytes: 0,
            granularity_bytes: 1,
            cap_bytes,
        };
        let mut renderer =
            ConfiguredFrameRenderer::new(&context, settings.clone(), policy(None)).unwrap();
        assert_eq!(renderer.budget(), AllocationBudget(ring + 180));
        assert_eq!(renderer.resident_bytes(&limits), Ok(ring + 180));
        let live = census.snapshot();
        let peak = ring + 180 + 336;
        let scene = |cap| SceneFrameConfiguration {
            budget: policy(Some(cap)),
            environment: None,
            route: None,
            scene: None,
        };
        settings.frame.size = [7, 4];
        assert_eq!(
            renderer.replace_scene(&context, settings.clone(), scene(peak - 1)),
            Err(ConfigurationError::Budget {
                required: peak,
                budget: peak - 1
            })
        );
        assert_eq!(renderer.generation(), 0);
        assert_eq!(renderer.budget(), AllocationBudget(ring + 180));
        assert_eq!(renderer.configuration().frame.size, [5, 3]);
        assert_eq!(census.snapshot(), live);
        renderer
            .replace_scene(&context, settings, scene(peak))
            .unwrap();
        assert_eq!(renderer.budget(), AllocationBudget(peak));
        assert_eq!(renderer.generation(), 1);
        assert_eq!(renderer.resident_bytes(&limits), Ok(ring + 336));
        assert_eq!(census.snapshot().total(), u128::from(ring + 336));
        drop(renderer);
        assert_eq!(census.snapshot().total(), 0);
    }
}
