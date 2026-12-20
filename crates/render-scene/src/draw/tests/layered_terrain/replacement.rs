//! A layered terrain whose stock surface a game replaces. The stock page pool and the layered
//! source's GPU copies exist only while the camera passes draw the terrain, and come back when a
//! game stops replacing it. The census counts both under `TerrainPage`.

use super::*;
use crate::draw::PreparedScene;
use worldrunner_render_gpu::census::ResourceClass;

/// Bytes the census counts under `TerrainPage` on the context's device.
fn terrain_pages(context: &GpuContext) -> u64 {
    context
        .submission()
        .census()
        .snapshot()
        .get(ResourceClass::TerrainPage)
}

/// Prepares the stock pages of `gpu` for the test frame until every selected page is resident,
/// as a camera that has drawn for a few frames would find them.
fn settle_pages(context: &GpuContext, gpu: &SceneGpu) {
    let frame = matching_frame();
    gpu.set_frame(context.submission(), frame);
    let request = gpu
        .terrain_residency_request(&frame, [TARGET; 2])
        .unwrap()
        .unwrap();
    while !gpu.terrain_residency_ready(&request).unwrap() {
        let mut transaction = context.submission().begin(context.device()).unwrap();
        gpu.prepare_terrain_pages(context.device(), &mut transaction, &frame, [TARGET; 2])
            .unwrap();
        transaction.finish().submit().unwrap().index().unwrap();
        context.submission().wait_submitted().unwrap();
        context
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
    }
}

/// Uploads `scene` with its stock terrain surface replaced or not, and returns the scene with the
/// bytes its upload counted under `TerrainPage`.
fn upload_counting(context: &GpuContext, scene: &RenderScene, replaced: bool) -> (SceneGpu, u64) {
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let before = terrain_pages(context);
    let prepared = PreparedScene::new(scene)
        .unwrap()
        .with_terrain_surface_replaced(replaced);
    let gpu = SceneGpu::upload(
        context.device(),
        context.submission(),
        prepared,
        &pipelines,
        None,
    )
    .unwrap();
    (gpu, terrain_pages(context) - before)
}

#[test]
fn a_replaced_terrain_surface_allocates_no_stock_page_pool_at_upload() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (gpu, bytes) = upload_counting(&context, &paged(TerrainSplatFilter::Bilinear), true);
    assert_eq!(
        bytes, 0,
        "a replaced terrain counts no page bytes at upload"
    );
    assert!(!gpu.has_terrain_pages());
}

#[test]
fn the_stock_pool_is_created_only_after_the_game_declares_its_surface() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (gpu, bytes) = upload_counting(&context, &paged(TerrainSplatFilter::Bilinear), true);
    assert_eq!(bytes, 0, "upload has no stock surface decision");
    assert!(!gpu.has_terrain_pages());

    gpu.set_terrain_surface_replaced(context.device(), false)
        .unwrap();
    assert!(terrain_pages(&context) > 0, "the stock pool is counted");
    assert!(gpu.has_terrain_pages());
}

#[test]
fn layered_source_gpu_bytes_follow_the_stock_surface_declaration() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = layered_scene(TerrainSplatFilter::Bilinear);
    let (stock, stock_bytes) = upload_counting(&context, &scene, true);
    assert_eq!(stock_bytes, 0, "the source is kept on the CPU at upload");
    stock
        .set_terrain_surface_replaced(context.device(), false)
        .unwrap();
    assert!(
        terrain_pages(&context) > 0,
        "stock layered copies are counted"
    );
    drop(stock);

    let (_replaced, replaced_bytes) = upload_counting(&context, &scene, true);
    assert_eq!(
        replaced_bytes, 0,
        "replacement never uploads layered copies"
    );
}

#[test]
fn a_replaced_terrain_frame_draws_no_stock_terrain_over_a_pool_it_never_made() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = paged(TerrainSplatFilter::Bilinear);
    let (gpu, bytes) = upload_counting(&context, &scene, true);
    assert_eq!(bytes, 0, "no pool exists to draw from");
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    gpu.set_frame(context.submission(), matching_frame());
    let replaced = draw_pixels(&context, context.submission(), &gpu, &pipelines);
    assert_ne!(
        replaced,
        render_prepared(&context, &layered_scene(TerrainSplatFilter::Bilinear), true),
        "the stock frame draws the terrain"
    );
}

#[test]
fn a_game_that_stops_replacing_the_terrain_gets_its_stock_pool_back() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = paged(TerrainSplatFilter::Bilinear);
    let base = terrain_pages(&context);
    let (gpu, bytes) = upload_counting(&context, &scene, true);
    assert_eq!(bytes, 0, "replaced at upload");

    gpu.set_terrain_surface_replaced(context.device(), false)
        .unwrap();
    assert!(gpu.has_terrain_pages(), "the stock pool is created");
    assert!(terrain_pages(&context) > base, "its bytes are counted");
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    settle_pages(&context, &gpu);
    assert_eq!(
        draw_pixels(&context, context.submission(), &gpu, &pipelines),
        render_prepared(&context, &layered_scene(TerrainSplatFilter::Bilinear), true),
        "the stock terrain draws again"
    );

    gpu.set_terrain_surface_replaced(context.device(), true)
        .unwrap();
    assert!(!gpu.has_terrain_pages(), "the pool is released");
    assert_eq!(terrain_pages(&context), base, "its bytes leave the census");
}
