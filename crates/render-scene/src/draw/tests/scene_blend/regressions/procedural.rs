use super::*;
use std::sync::Arc;
use worldrunner_render_plan::world_procedural::{
    WorldProceduralFrame, WorldProceduralMaterial, WorldProceduralVertex,
};

#[test]
fn scene_blend_draws_resident_mesh_over_world_procedural_triangles() {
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
    renderer.set_world_procedural_frame(Some(red_triangles()));
    encode_linear(&context, &scene, &mut renderer, &pipelines);
    let [red, green, blue, _] = read_center(&context, renderer.targets().texture());
    assert!(
        (red - 0.5 * 128.0 / 255.0).abs() < 0.002
            && green.abs() < 0.002
            && (blue - 0.5).abs() < 0.002,
        "expected stock blue over procedural red, got {red:?}, {green:?}, {blue:?}"
    );
}

fn red_triangles() -> Arc<WorldProceduralFrame> {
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
    Arc::new(procedural)
}

#[test]
fn procedural_alpha_uses_stock_color_and_depth_with_an_auxiliary_opaque_first() {
    use crate::draw::tests::ssr_acceptance::blend::{auxiliary_opaque, encode_auxiliary_frame};
    use worldrunner_render_post::AttachmentLoad;

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let pipelines =
        ScenePipelines::new(device, ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let green = wgpu::Color::GREEN;
    for (mesh_alpha, with_depth) in [(true, true), (true, false), (false, true)] {
        let surfaces = [
            opaque(BLUE, 0),
            blend(BLUE, 2_000, SceneBlendKind::Straight),
        ];
        let scene = fixture(&surfaces[..if mesh_alpha { 2 } else { 1 }], false);
        let mut gpu = upload_scene(device, context.submission(), &scene, &pipelines).unwrap();
        let mut renderer = FrameRenderer::hdr(
            &context,
            [TARGET; 2],
            COLOR_FORMAT,
            1,
            ToneMap::Reinhard,
            scene.effects(),
        )
        .unwrap();
        renderer.set_world_procedural_frame(Some(red_triangles()));
        let mut views = Vec::new();
        let (mut aux, mut declaration) = auxiliary_opaque(device, [TARGET; 2], &mut views);
        aux.color.as_mut().unwrap().load = AttachmentLoad::ClearColor(green);
        if !with_depth {
            aux.depth = None;
            declaration.passes[0].depth_format = None;
            views.pop();
        }
        encode_auxiliary_frame(
            &context,
            &mut renderer,
            PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines,
            },
            &FrameUniform::new(&view(overhead_pose(), TARGET), scene.effects()).unwrap(),
            (&aux, &declaration, &views),
            true,
        )
        .unwrap();
        let stock = read_center(&context, renderer.targets().texture());
        let auxiliary = read_center(&context, views[0].texture());
        let alpha = 128.0 / 255.0;
        let (stock_expected, aux_expected) = if mesh_alpha {
            (
                [alpha * 0.5, 0.0, 1.0 - alpha * 0.5, 1.0],
                [0.0, 1.0, 0.0, 1.0],
            )
        } else {
            ([0.0, 0.0, 1.0, 1.0], [alpha, 1.0 - alpha, 0.0, 1.0])
        };
        for (label, pixel, expected) in [
            ("stock", stock, stock_expected),
            ("auxiliary", auxiliary, aux_expected),
        ] {
            assert!(
                pixel
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() < 0.002),
                "{label} color (mesh alpha={mesh_alpha}, auxiliary depth={with_depth}): {pixel:?} expected {expected:?}"
            );
        }
    }
}
