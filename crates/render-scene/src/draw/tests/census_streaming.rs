use super::*;
use crate::offscreen::OffscreenTarget;
use worldrunner_render_plan::TerrainStreamingPolicy;

fn streamed_census_scene() -> RenderScene {
    let base = terrain_scene(1);
    let terrain = base
        .terrain()
        .unwrap()
        .clone()
        .with_streaming_policy(Some(TerrainStreamingPolicy::new(1, 9, 4, 1000).unwrap()));
    base.with_terrain(Some(std::sync::Arc::new(terrain)))
        .unwrap()
}

fn prepare_streamed_frame(context: &GpuContext, gpu: &SceneGpu, frame: &FrameUniform) {
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            gpu.prepare_terrain_geometry(context.device(), encoder, frame, [TARGET; 2])
        })
        .unwrap()
        .cancel();
}

fn streamed_gpu(context: &GpuContext) -> (SceneGpu, FrameUniform) {
    let scene = streamed_census_scene();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    (gpu, frame_from(pose()))
}

#[test]
fn streamed_terrain_uploads_are_counted_by_owner() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (gpu, frame) = streamed_gpu(&context);
    prepare_streamed_frame(&context, &gpu, &frame);
    let owners = context.submission().census().snapshot().owners().to_vec();
    assert!(
        owners
            .iter()
            .any(|(owner, bytes)| owner == "terrain chunks" && *bytes > 0),
        "{owners:?}"
    );
}

#[test]
fn streamed_terrain_memory_refusal_keeps_frame_successful_and_chunk_unuploaded() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (gpu, frame) = streamed_gpu(&context);
    let census = context.submission().census();
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    prepare_streamed_frame(&context, &gpu, &frame);
    assert!(
        !census
            .snapshot()
            .owners()
            .iter()
            .any(|(owner, _)| owner == "terrain chunks")
    );
}
