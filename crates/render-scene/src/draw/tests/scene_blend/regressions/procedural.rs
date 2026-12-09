use super::*;

#[test]
fn scene_blend_draws_resident_mesh_over_world_procedural_triangles() {
    use std::sync::Arc;
    use worldrunner_render_plan::world_procedural::{
        WorldProceduralFrame, WorldProceduralMaterial, WorldProceduralVertex,
    };

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = fixture(&[blend(BLUE, 1000, SceneBlendKind::Straight)], false);
    let mut renderer = FrameRenderer::hdr(
        &context,
        [TARGET; 2],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    renderer.set_clear_color(wgpu::Color::TRANSPARENT).unwrap();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let mut procedural = WorldProceduralFrame::default();
    let quad = [
        [-1., -1., 1.],
        [1., -1., 1.],
        [-1., 1., 1.],
        [-1., 1., 1.],
        [1., -1., 1.],
        [1., 1., 1.],
    ]
    .map(|position_m| WorldProceduralVertex {
        position_m,
        srgb_rgba: [255, 0, 0, 128],
        uv: [0; 2],
    });
    procedural
        .submit(&quad, WorldProceduralMaterial::AlphaDepthTested)
        .unwrap();
    renderer.set_world_procedural_frame(Some(Arc::new(procedural)));
    encode_linear(&context, &scene, &mut renderer, &pipelines);
    let [red, green, blue, _] = read_center(&context, renderer.targets().texture());
    assert!(
        (red - 0.5 * 128.0 / 255.0).abs() < 0.002
            && green.abs() < 0.002
            && (blue - 0.5).abs() < 0.002,
        "expected stock blue over procedural red, got {red:?}, {green:?}, {blue:?}"
    );
}
