use super::*;
use worldrunner_render_plan::{SceneShadowSampling, SceneSsr, SceneTint};

#[test]
fn mesh_instance_tint_scales_blend_rgb_without_changing_alpha_or_opt_in_depth() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let draw = |tint, depth_write| {
        let pane = Surface {
            mode: SceneAlphaMode::Blend(SceneBlend {
                depth_write,
                ..SceneBlend::new(SceneBlendKind::Straight)
            }),
            ..blend([255, 0, 0, 128], 1_000, SceneBlendKind::Straight)
        };
        let base = fixture(&[pane], false);
        let scene = RenderScene::new(SceneParts {
            resources: base.resources().clone(),
            geometry: SceneGeometry::new(
                base.geometry().meshes().to_vec(),
                vec![base.geometry().objects()[0].with_tint(SceneTint::new([tint; 3]).unwrap())],
            )
            .unwrap(),
            terrain: None,
            effects: Some(
                base.effects()
                    .unwrap()
                    .clone()
                    .with_ssr(SceneSsr {
                        enabled: true,
                        ..Default::default()
                    })
                    .unwrap(),
            ),
        })
        .unwrap();
        let renderer = render_linear(&context, &scene, 1);
        let snapshot = renderer.post_water_depth().unwrap();
        let texture = snapshot.texture();
        let depth = Readback::new(
            context.device(),
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new([TARGET; 2], texture.format(), 1),
            1_000_000,
        )
        .unwrap()
        .read(context.device(), context.submission(), texture)
        .unwrap();
        (read_center(&context, renderer.targets().texture()), depth)
    };
    let (white, depth) = draw(1_000_000, true);
    let (fraction, fractional_depth) = draw(250_000, true);
    let (black, black_depth) = draw(0, true);
    let (_, unwritten) = draw(0, false);
    let alpha = 0.5 * 128.0 / 255.0;
    for (actual, red) in [(white, alpha), (fraction, 0.25 * alpha), (black, 0.0)] {
        let expected = [red, 0.0, 0.0, alpha];
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 0.002),
            "tinted RGBA {actual:?} != {expected:?}"
        );
    }
    assert!(
        depth == fractional_depth && depth == black_depth,
        "RGB tint changed written depth"
    );
    let center = ((TARGET * TARGET / 2 + TARGET / 2) * 4) as usize;
    let at_center =
        |pixels: &[u8]| f32::from_le_bytes(pixels[center..center + 4].try_into().unwrap());
    let (with, without) = (at_center(&black_depth), at_center(&unwritten));
    assert!(
        with.is_finite() && with > 0.0 && with < without - 0.5,
        "{with} vs {without}"
    );
}

#[test]
fn zero_alpha_blend_casts_the_same_shadow_depth_as_opaque_only_when_opted_in() {
    use crate::draw::ShadowCascade;
    use crate::shadows::{DirectionalShadowSettings, light_frame, object_casters};

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let pipelines =
        ScenePipelines::new(device, ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let settings = DirectionalShadowSettings {
        focus_meters: glam::Vec3::ZERO,
        half_extent_meters: 4.0,
        depth_half_extent_meters: 4.0,
        resolution: TARGET,
        depth_bias: 0.0,
        normal_bias_meters: 0.0,
        refresh_policy: worldrunner_render_shadow::CascadeRefreshPolicy::default(),
    };
    let caster = object_casters(&pipelines, settings, SceneShadowSampling::default());
    let frame = view(overhead_pose(), TARGET);
    let read = |surface| {
        let scene = fixture(&[surface], false);
        let gpu = upload_scene(device, context.submission(), &scene, &pipelines).unwrap();
        let uniform = FrameUniform::new(&frame, scene.effects()).unwrap();
        let matrix = uniform.view_projection;
        gpu.set_frame(context.submission(), uniform);
        gpu.prepare_object_context(&caster).unwrap();
        let buffer = worldrunner_render_gpu::resource::upload_buffer(
            device,
            context.submission().census(),
            "blend cascade frame",
            wgpu::BufferUsages::UNIFORM,
            &light_frame(&uniform, matrix).to_bytes(),
        )
        .unwrap();
        let group = crate::draw::decals::empty_group(device, pipelines.frame_layout(), &buffer);
        crate::draw::tests::curved_wind::read_depth_by(&context, (None, None), |pass| {
            drop(gpu.draw_casters_prepared(
                pass,
                &group,
                &caster,
                ShadowCascade { index: 0, matrix },
            ));
        })
    };
    let transparent = |cast_shadows| Surface {
        mode: SceneAlphaMode::Blend(SceneBlend {
            cast_shadows,
            ..SceneBlend::new(SceneBlendKind::Straight)
        }),
        ..blend([255, 0, 0, 0], 0, SceneBlendKind::Straight)
    };
    let reference = read(opaque(RED, 0));
    let enabled = read(transparent(true));
    let disabled = read(transparent(false));
    let clear = 1.0_f32.to_le_bytes();
    assert!(
        reference.chunks_exact(4).any(|texel| texel != clear),
        "opaque reference covered no shadow texels"
    );
    assert!(
        enabled == reference,
        "opt-in zero-alpha blend did not cast a solid geometric shadow"
    );
    assert!(
        disabled.chunks_exact(4).all(|texel| texel == clear),
        "default zero-alpha blend wrote shadow depth"
    );
}
