//! Frame targets and TAA histories count in the census while held and release on drop.

use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass};
use worldrunner_render_gpu::device::DeviceRequirements;
use worldrunner_render_gpu::test_support::TestGpu;

fn test_gpu() -> (wgpu::Device, wgpu::Queue) {
    let gpu = TestGpu::shared(&DeviceRequirements::default()).unwrap();
    (gpu.device, gpu.queue)
}

#[test]
fn frame_targets_are_counted_until_they_drop() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let config = crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1);
    let before = census.snapshot().get(ResourceClass::RenderTarget);
    let targets = crate::FrameTargets::new(
        &device,
        &census,
        config,
        crate::TargetOptions::default(),
        crate::SceneDepth::Independent,
    )
    .unwrap();
    let held = census.snapshot().get(ResourceClass::RenderTarget);
    assert!(held > before);
    assert!(
        census
            .snapshot()
            .owners()
            .iter()
            .any(|(owner, bytes)| owner == "post resolved scene" && *bytes > 0)
    );
    drop(targets);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), before);
}

#[test]
fn a_census_below_the_target_request_refuses_without_panicking() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    census.set_capacity(4);
    let config = crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1);
    let refused = crate::FrameTargets::new(
        &device,
        &census,
        config,
        crate::TargetOptions::default(),
        crate::SceneDepth::Independent,
    );
    assert!(matches!(refused, Err(crate::PostError::Memory(_))));
    assert_eq!(census.snapshot().total(), 0);
}

#[test]
fn query_sets_are_counted_and_refused_by_the_submission_census() {
    let (device, _) = test_gpu();
    if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
        return;
    }
    let census = MemoryCensus::new();
    let descriptor = wgpu::QuerySetDescriptor {
        label: Some("census query test"),
        ty: wgpu::QueryType::Timestamp,
        count: 4,
    };
    let queries = census
        .create_query_set(&device, "census query test", &descriptor)
        .unwrap();
    assert_eq!(census.snapshot().get(ResourceClass::Staging), 32);
    drop(queries);
    assert_eq!(census.snapshot().get(ResourceClass::Staging), 0);

    census.set_capacity(1);
    assert!(
        census
            .create_query_set(&device, "refused query set", &descriptor)
            .is_err()
    );
    assert_eq!(census.snapshot().total(), 0);
}

#[test]
fn frame_targets_new_counts_through_the_caller_census() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let config = crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1);
    let before = census.snapshot().get(ResourceClass::RenderTarget);
    let targets = crate::FrameTargets::new(
        &device,
        &census,
        config,
        crate::TargetOptions::default(),
        crate::SceneDepth::Independent,
    )
    .unwrap();
    assert!(census.snapshot().get(ResourceClass::RenderTarget) > before);
    drop(targets);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), before);
}

#[test]
fn post_chain_counts_its_targets_until_the_chain_drops() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let before = census.snapshot().get(ResourceClass::RenderTarget);
    let chain = crate::PostChain::new(
        &device,
        &census,
        crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1),
        crate::Resources::default(),
        crate::CopyOutput::new(&device, wgpu::TextureFormat::Rgba8Unorm),
        crate::SceneDepth::Independent,
    )
    .unwrap();
    assert!(census.snapshot().get(ResourceClass::RenderTarget) > before);
    drop(chain);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), before);
}

fn refuse_at(census: &MemoryCensus, additional: u64) {
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + additional - 1);
}

fn assert_render_target_refusal(
    result: Result<crate::StageSet, crate::PostError>,
    owner: &str,
    bytes: u64,
) {
    match result {
        Err(crate::PostError::Memory(worldrunner_render_gpu::census::MemoryRefusal {
            owner: actual_owner,
            class,
            bytes: actual_bytes,
            free,
            cause: None,
        })) => {
            assert_eq!(actual_owner, owner);
            assert_eq!(class, ResourceClass::RenderTarget);
            assert_eq!(actual_bytes, bytes);
            assert_eq!(free, bytes - 1);
        }
        other => panic!("expected refusal for {owner}, got {other:?}"),
    }
}

fn effects_factory(
    device: &wgpu::Device,
    census: &MemoryCensus,
    settings: &crate::HdrPostSettings,
) -> crate::ToneMapOutput {
    crate::ToneMapOutput::new(
        wgpu::TextureFormat::Rgba8UnormSrgb,
        1.0,
        crate::ToneMap::Reinhard,
    )
    .unwrap()
    .with_effects(device, census, *settings)
    .unwrap()
}

fn targets_for(
    device: &wgpu::Device,
    census: &MemoryCensus,
    factory: &impl crate::StageFactory,
    config: crate::FrameConfig,
) -> crate::FrameTargets {
    crate::FrameTargets::new(
        device,
        census,
        config,
        crate::TargetOptions {
            velocity: factory.needs_velocity(),
            temporal_mask: factory.needs_temporal_masks(),
        },
        crate::SceneDepth::Independent,
    )
    .unwrap()
}

fn build_slot(
    device: &wgpu::Device,
    census: &MemoryCensus,
    factory: &impl crate::StageFactory,
    targets: &crate::FrameTargets,
) -> Result<crate::StageSet, crate::PostError> {
    factory.build_for_slot(device, census, targets, &crate::Resources::default(), 0)
}

#[test]
fn gaussian_chain_resource_refusal_returns_owner_and_bytes() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let settings = crate::HdrPostSettings {
        bloom: Some(crate::Bloom {
            policies: crate::BloomPolicies::default(),
            threshold: 0.0,
            knee: 0.0,
            intensity: 1.0,
            levels: 1,
        }),
        bloom_kernel: crate::BloomKernel::SeparablePyramid(
            [crate::GaussianLevel {
                radius: 0,
                tint: [1.0; 3],
                weight: 1.0,
            }; 8],
        ),
        ..crate::HdrPostSettings::default()
    };
    let factory = effects_factory(&device, &census, &settings);
    let config = crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1);
    let targets = targets_for(&device, &census, &factory, config);
    refuse_at(&census, 128);

    assert_render_target_refusal(
        build_slot(&device, &census, &factory, &targets),
        "Gaussian level",
        128,
    );
}

#[test]
fn taa_candidate_history_refusal_can_retry_with_capacity() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let factory = effects_factory(
        &device,
        &census,
        &crate::HdrPostSettings {
            resolve: crate::PostResolve::taa(0.9),
            ..crate::HdrPostSettings::default()
        },
    );
    let config = crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1);
    let targets = targets_for(&device, &census, &factory, config);
    refuse_at(&census, 512);
    let refused = build_slot(&device, &census, &factory, &targets);
    assert_render_target_refusal(refused, "taa history", 512);

    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1_000_000);
    assert!(build_slot(&device, &census, &factory, &targets).is_ok());
}

#[test]
fn display_texture_refusal_returns_owner_and_bytes() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let factory = effects_factory(
        &device,
        &census,
        &crate::HdrPostSettings {
            resolve: crate::PostResolve::fxaa(0.5, crate::FxaaQuality::default()),
            ..crate::HdrPostSettings::default()
        },
    );
    let config = crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1);
    let targets = targets_for(&device, &census, &factory, config);
    refuse_at(&census, 512);

    assert_render_target_refusal(
        build_slot(&device, &census, &factory, &targets),
        "display-linear post input",
        512,
    );
}

#[test]
fn smaa_edges_refusal_returns_owner_and_bytes() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let factory = effects_factory(
        &device,
        &census,
        &crate::HdrPostSettings {
            resolve: crate::PostResolve::smaa(crate::SmaaPreset::High),
            ..crate::HdrPostSettings::default()
        },
    );
    let config = crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1);
    let targets = targets_for(&device, &census, &factory, config);
    refuse_at(&census, 640);

    assert_render_target_refusal(
        build_slot(&device, &census, &factory, &targets),
        "SMAA edges",
        128,
    );
}

#[test]
fn upscale_rcas_intermediate_refusal_returns_owner_and_bytes() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let config = crate::FrameConfig::new([16, 16], wgpu::TextureFormat::Rgba16Float, 1)
        .with_render_extent([8, 8]);
    let targets = crate::FrameTargets::new(
        &device,
        &census,
        config,
        crate::TargetOptions::default(),
        crate::SceneDepth::Independent,
    )
    .unwrap();
    let factory = crate::SpatialUpscale {
        settings: crate::UpscaleSettings {
            mode: crate::UpscaleMode::Easu,
            sharpness: Some(0.2),
        },
        output_format: wgpu::TextureFormat::Rgba16Float,
    };
    refuse_at(&census, 2048);

    assert_render_target_refusal(
        build_slot(&device, &census, &factory, &targets),
        "RCAS input",
        2048,
    );
}

#[test]
fn frame_targets_count_every_attachment_while_held() {
    use worldrunner_render_gpu::census::texture_bytes;
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let targets = crate::FrameTargets::new(
        &device,
        &census,
        crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1),
        crate::TargetOptions {
            velocity: true,
            temporal_mask: true,
        },
        crate::SceneDepth::Independent,
    )
    .unwrap();
    let depth = texture_bytes(targets.depth().texture());
    let snapshot = census.snapshot();
    assert!(
        snapshot
            .owners()
            .contains(&("frame depth".to_owned(), depth)),
        "{:?}",
        snapshot.owners()
    );
    assert_eq!(
        snapshot.get(ResourceClass::RenderTarget),
        depth
            + texture_bytes(targets.texture())
            + texture_bytes(targets.velocity_texture().unwrap())
            + texture_bytes(targets.temporal_mask_texture().unwrap())
    );
    drop(targets);
    assert_eq!(census.snapshot().total(), 0);
}

#[test]
fn taa_zero_velocity_counts_while_its_stages_live() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let factory = effects_factory(
        &device,
        &census,
        &crate::HdrPostSettings {
            resolve: crate::PostResolve::taa(0.9),
            ..crate::HdrPostSettings::default()
        },
    );
    let targets = crate::FrameTargets::new(
        &device,
        &census,
        crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1),
        crate::TargetOptions::default(),
        crate::SceneDepth::Independent,
    )
    .unwrap();
    let zero = ("taa zero velocity".to_owned(), 4);
    let set = build_slot(&device, &census, &factory, &targets).unwrap();
    assert!(
        census.snapshot().owners().contains(&zero),
        "{:?}",
        census.snapshot().owners()
    );
    drop(set);
    assert!(!census.snapshot().owners().contains(&zero));
}

#[test]
fn temporal_zero_mask_counts_while_its_stages_live() {
    let (device, _) = test_gpu();
    let census = MemoryCensus::new();
    let factory = effects_factory(
        &device,
        &census,
        &crate::HdrPostSettings {
            resolve: crate::PostResolve::taa(0.9),
            upscale: Some(crate::UpscaleSettings {
                mode: crate::UpscaleMode::Temporal,
                sharpness: None,
            }),
            ..crate::HdrPostSettings::default()
        },
    );
    let config = crate::FrameConfig::new([16, 16], wgpu::TextureFormat::Rgba16Float, 1)
        .with_render_extent([8, 8]);
    let targets = targets_for(&device, &census, &factory, config);
    let held = || {
        let snapshot = census.snapshot();
        let mut owners = snapshot.owners().iter();
        owners
            .find(|(owner, _)| owner == "temporal zero mask")
            .map_or(0, |(_, bytes)| *bytes)
    };
    let set = build_slot(&device, &census, &factory, &targets).unwrap();
    assert!(held() > 0, "the bind group still reads the mask");
    drop(set);
    assert_eq!(held(), 0);
}

#[test]
fn frame_and_timer_share_capacity_and_release_partial_allocations() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TIMESTAMP_QUERY,
        ..wgpu::DeviceDescriptor::default()
    });
    let authority = crate::test_authority(&queue);
    let census = authority.census();
    let frame = || velocity_frame(&device, census);
    let timer = || crate::PassTimer::new(&device, &authority, crate::TimingMode::Required);
    let frame_bytes = 8 * 8 * (8 + 4 + 4);
    let queries = u64::from(crate::timing::MAX_PASSES) * 2 * 8;
    let buffers = 2 * crate::timing::BUFFER_BYTES + wgpu::MAP_ALIGNMENT;
    let ring = u64::try_from(crate::TIMING_RING_SIZE).unwrap() * (queries + buffers);
    census.set_capacity(frame_bytes + ring);
    let targets = frame().unwrap();
    let before = census.snapshot();
    assert_eq!(before.get(ResourceClass::RenderTarget), frame_bytes);
    // Leave the final slot one byte short of its query set after the earlier slots.
    let hold = |bytes| census.reserve(ResourceClass::Mesh, "peer", bytes).unwrap();
    let peer = hold(buffers + 1);
    let Err(crate::TimingError::Memory(error)) = timer() else {
        panic!("expected a query-set capacity refusal");
    };
    assert_eq!(error.owner, "frame timestamps");
    assert_eq!(error.class, ResourceClass::Staging);
    assert_eq!((error.bytes, error.free), (queries, queries - 1));
    assert!(error.cause.is_none());
    assert_eq!(census.snapshot(), before);
    assert_eq!(census.free(), Some(ring - buffers - 1));
    drop(peer);
    let timing = timer().unwrap();
    assert_eq!(census.free(), Some(0));
    drop(targets);
    let before = census.snapshot();
    assert_eq!(before.get(ResourceClass::Staging), ring);
    let peer = hold(1);
    let Err(crate::PostError::Memory(error)) = frame() else {
        panic!("expected a velocity capacity refusal");
    };
    assert_eq!(error.owner, "frame velocity");
    assert_eq!(error.class, ResourceClass::RenderTarget);
    assert_eq!((error.bytes, error.free), (256, 255));
    assert!(error.cause.is_none());
    assert_eq!(census.snapshot(), before);
    assert_eq!(census.free(), Some(frame_bytes - 1));
    drop(peer);
    let replacement = frame().unwrap();
    assert_eq!(census.free(), Some(0));
    drop((replacement, timing));
    assert_eq!(census.snapshot().total(), 0);
    assert_eq!(census.free(), Some(frame_bytes + ring));
}

fn velocity_frame(
    device: &wgpu::Device,
    census: &MemoryCensus,
) -> Result<crate::FrameTargets, crate::PostError> {
    crate::FrameTargets::new(
        device,
        census,
        crate::FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1),
        crate::TargetOptions {
            velocity: true,
            temporal_mask: false,
        },
        crate::SceneDepth::Independent,
    )
}
