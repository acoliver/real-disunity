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
