//! The stock terrain page pool is admitted against the device's memory before any page exists.
use super::capture_tests::scenes;
use crate::dynamic::capture_tests::context;
use crate::renderer::{ScenePipelineOptions, ScenePipelines};
use crate::test_support::upload_scene;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_gpu::configuration::ConfigurationError;

#[test]
fn a_page_pool_the_device_cannot_hold_is_refused_before_any_page_exists() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = scenes::plain();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let census = context.submission().census().clone();
    let held = u64::try_from(census.snapshot().total()).unwrap();
    // One byte beyond what the scene holds: no page array fits.
    census.set_capacity(held + 1);
    let refused = gpu.enable_terrain_pages(
        context.device(),
        context.submission(),
        scenes::page_source(false),
    );
    assert!(
        matches!(&refused, Err(ConfigurationError::Memory(refusal))
            if refusal.owner == "terrain material pages" && refusal.free == 1),
        "{refused:?}"
    );
    assert_eq!(census.snapshot().get(ResourceClass::TerrainPage), 0);
    census.set_capacity(held + (64 << 20));
    gpu.enable_terrain_pages(
        context.device(),
        context.submission(),
        scenes::page_source(false),
    )
    .expect("the pool fits once the device has room");
    assert!(census.snapshot().get(ResourceClass::TerrainPage) > 0);
}
