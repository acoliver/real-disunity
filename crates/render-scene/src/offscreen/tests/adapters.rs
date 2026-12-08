use super::*;
use crate::test_support::upload_scene;

#[test]
fn gpu_scene_capture_matches_a_retained_target_render_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = required_context();
    let scene = fixture::scene(false);
    let view = fixture::view(&scene, viewport(65, 47));
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    gpu.set_frame(
        context.submission(),
        FrameUniform::new(&view, scene.effects()).unwrap(),
    );
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    let rendered = target.render(&context, &mut gpu, &pipelines).unwrap();
    assert_eq!(capture_scene(&context, &scene, &view).unwrap(), rendered);
}

#[test]
fn gpu_render_refuses_pipelines_built_for_the_target_colour_format() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = required_context();
    let scene = fixture::scene(false);
    let view = fixture::view(&scene, viewport(8, 8));
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    gpu.set_frame(
        context.submission(),
        FrameUniform::new(&view, scene.effects()).unwrap(),
    );
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    assert!(matches!(
        target.render(&context, &mut gpu, &pipelines),
        Err(OffscreenError::SceneFormat {
            expected: OffscreenTarget::SCENE_FORMAT,
            actual: OffscreenTarget::COLOR_FORMAT,
        })
    ));
}
