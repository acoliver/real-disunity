use super::*;

fn make_scene(pane: Option<(u32, bool)>, enabled: bool) -> RenderScene {
    use worldrunner_render_plan::{SceneBlend, SceneBlendKind};
    let base = source(true, false);
    let mut meshes = base.geometry().meshes().to_vec();
    let mut objects = base.geometry().objects().to_vec();
    let mut materials = base.resources().materials().to_vec();
    if let Some((alpha, depth_write)) = pane {
        meshes.push(quad());
        materials.push(
            SceneMaterial::new(SceneMaterialParts {
                albedo: TextureHandle::from_raw(0),
                normal: None,
                roughness_metallic: None,
                ambient_occlusion: None,
                self_illumination: None,
                roughness_micro: 800_000,
                metalness_micro: 0,
                alpha_mode: SceneAlphaMode::Blend(SceneBlend {
                    depth_write,
                    ..SceneBlend::new(SceneBlendKind::Straight)
                }),
                double_sided: true,
            })
            .unwrap()
            .with_alpha_factor(alpha)
            .unwrap(),
        );
        objects.push(SceneObject::new(
            SceneTransform::from_uniform_scale([0, -300, 700], 4_000_000),
            MeshHandle::from_raw(1),
            MaterialHandle::from_raw(1),
        ));
    }
    RenderScene::new(SceneParts {
        resources: SceneResources::new(base.resources().textures().to_vec(), materials).unwrap(),
        geometry: SceneGeometry::new(meshes, objects).unwrap(),
        terrain: None,
        effects: Some(
            base.effects()
                .unwrap()
                .clone()
                .with_ssr(SceneSsr {
                    enabled,
                    ..request()
                })
                .unwrap(),
        ),
    })
    .unwrap()
}

pub(super) fn check_blended_reflections() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let bare = make_scene(None, true);
    let covered = make_scene(Some((1_000_000, false)), true);
    let maps = environment(&context);
    let render_r = |source: &RenderScene| {
        let consumers = if source
            .effects()
            .unwrap()
            .ssr()
            .is_some_and(|ssr| ssr.enabled)
        {
            SceneEnvironmentConsumers::Both
        } else {
            SceneEnvironmentConsumers::Water
        };
        let frame =
            render_selected_environment(&context, source, 1, &maps, &frame(source), consumers);
        channel(&context, frame.targets().texture(), 0, 0)
    };
    let bare = render_r(&bare);
    let covered = render_r(&covered);
    let mut inside = 0;
    for y in 12..20 {
        for x in 12..20 {
            let i = y * 32 + x;
            if (covered[i] - covered[16 * 32 + 16]).abs() < 0.002
                && (bare[i] - covered[i]).abs() > 0.02
            {
                inside += 1;
            }
        }
    }
    assert!(
        inside > 30,
        "water showed through the opaque pane on {inside} covered pixels"
    );

    let disabled = render_r(&make_scene(None, false));
    let hits: Vec<_> = (16 * 32..30 * 32)
        .filter(|&i| {
            (13..19).contains(&(i % 32))
                && bare[i] - disabled[i] > 0.005
                && (covered[i] - covered[16 * 32 + 16]).abs() < 0.002
        })
        .collect();
    assert!(
        hits.len() >= 4,
        "SSR-on must brighten water under the pane: {hits:?}"
    );
    // Disabling SSR also removes its environment from the pane shader. Measure the
    // pane colour separately so its lighting does not count as a water reflection.
    let covered_off = render_r(&make_scene(Some((1_000_000, false)), false));
    for depth_write in [false, true] {
        let on = render_r(&make_scene(Some((500_000, depth_write)), true));
        let off = render_r(&make_scene(Some((500_000, depth_write)), false));
        for &i in &hits {
            let expected = 0.5 * (bare[i] + covered[i]);
            assert!(
                (on[i] - expected).abs() < 0.002,
                "{i}, depth write {depth_write}: {} != {expected}",
                on[i]
            );
            let reflection = 0.5 * (bare[i] - disabled[i]);
            let pane_lighting = 0.5 * (covered[i] - covered_off[i]);
            let observed = on[i] - off[i] - pane_lighting;
            assert!(
                (observed - reflection).abs() < 0.002,
                "{i}, depth write {depth_write}: partial reflection {observed} != {reflection}"
            );
        }
    }
}

#[test]
fn ssr_blend_reflected_pixels_survive_an_auxiliary_opaque_first() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = opaque_reflector_scene(false);
    let maps = environment(&context);
    let reference = render_with_environment(&context, &source, 1, &maps, &frame(&source));
    let reference_color = channel(&context, reference.targets().scene().texture(), 0, 0);
    let miss = opaque_reflector_scene(true);
    let miss = render_with_environment(&context, &miss, 1, &maps, &frame(&miss));
    let without_hit = channel(&context, miss.targets().scene().texture(), 0, 0);
    let actual = encode_with_auxiliary_opaque(&context, &source, &maps);
    let actual_color = channel(&context, actual.targets().scene().texture(), 0, 0);
    let hits: Vec<_> = (16 * 32..30 * 32)
        .filter(|&i| (13..19).contains(&(i % 32)) && reference_color[i] > without_hit[i] + 0.005)
        .collect();
    assert!(
        hits.len() >= 4,
        "fixture must contain reflected pixels: {hits:?}"
    );
    for i in hits {
        assert!(
            (actual_color[i] - reference_color[i]).abs() <= 0.000_244_140_63,
            "reflection at {i} is {}, expected {}",
            actual_color[i],
            reference_color[i],
        );
    }
}

fn opaque_reflector_scene(miss: bool) -> RenderScene {
    let base = make_scene(Some((0, false)), true);
    let mut materials = base.resources().materials().to_vec();
    materials.push(
        SceneMaterial::new(SceneMaterialParts {
            albedo: TextureHandle::from_raw(0),
            normal: None,
            roughness_metallic: None,
            ambient_occlusion: None,
            self_illumination: None,
            roughness_micro: 100_000,
            metalness_micro: 1_000_000,
            alpha_mode: SceneAlphaMode::Opaque,
            double_sided: true,
        })
        .unwrap(),
    );
    let mut objects = base.geometry().objects().to_vec();
    if miss {
        objects[0] = objects[0].with_transform(SceneTransform::from_uniform_scale(
            [20000, 2000, 100],
            3_000_000,
        ));
    }
    objects.push(SceneObject::new(
        SceneTransform::from_uniform_scale([0; 3], 16_000_000),
        MeshHandle::from_raw(1),
        MaterialHandle::from_raw(2),
    ));
    RenderScene::new(SceneParts {
        resources: SceneResources::new(base.resources().textures().to_vec(), materials).unwrap(),
        geometry: SceneGeometry::new(base.geometry().meshes().to_vec(), objects).unwrap(),
        terrain: None,
        effects: Some(
            base.effects()
                .unwrap()
                .clone()
                .with_water_bodies(vec![])
                .unwrap(),
        ),
    })
    .unwrap()
}

fn encode_with_auxiliary_opaque(
    context: &GpuContext,
    source: &RenderScene,
    maps: &crate::sky::preparation::PreparedEnvironmentMaps,
) -> FrameRenderer {
    use crate::compositor::{ColorDepth, FrameInput, PassPlan, prepare_stock_scene};
    use worldrunner_render_post::BorrowedFeature;

    let device = context.device();
    let mut renderer = FrameRenderer::hdr(
        context,
        [32, 32],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    renderer.set_reflection_environment(device, maps).unwrap();
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(device, context.submission(), source, &pipelines).unwrap();
    let color = AttachmentView::new(
        ResourceRef::new("stock color"),
        renderer.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("stock depth"),
        renderer.targets().depth().texture(),
    )
    .unwrap();
    let mut encoder = context.submission().begin(device).unwrap();
    let mut stock = prepare_stock_scene(
        &mut renderer,
        device,
        &mut encoder,
        PrefixScene {
            gpu: &mut gpu,
            pipelines: &pipelines,
        },
        ColorDepth {
            color: &color,
            depth: &depth,
        },
        frame(source),
    )
    .unwrap();
    let plan = stock.plan();
    let (mut passes, mut views) = (plan.entries.declared().into_owned(), plan.views.to_vec());
    let (auxiliary, declaration) = auxiliary_opaque(device, &mut views);
    passes.insert(0, auxiliary);
    let (stock_declaration, uniform) = (stock.declaration(), stock.frame());
    let offscreen = stock.take_offscreen_operations();
    renderer
        .encode_frame(
            device,
            &mut encoder,
            PassPlan {
                passes: &passes,
                views: &views,
            },
            offscreen.as_ref(),
            &mut [
                BorrowedFeature {
                    declaration: stock_declaration,
                    prepared: &mut stock,
                },
                BorrowedFeature {
                    declaration,
                    prepared: &mut AuxiliaryOpaque,
                },
            ],
            FrameInput {
                uniform,
                shadow: None,
            },
        )
        .unwrap();
    renderer.encode_resolve(&mut encoder);
    encoder.finish().submit().unwrap().index().unwrap();
    renderer
}

fn auxiliary_opaque(
    device: &wgpu::Device,
    views: &mut Vec<AttachmentView>,
) -> (
    worldrunner_render_post::PassDeclaration,
    worldrunner_render_post::FeatureDeclaration,
) {
    use worldrunner_render_post::{FeatureDeclaration, FeaturePass, PassDeclaration, PassSlot};
    let view = |name, format| {
        let texture = crate::ssao::passes::texture(device, [32, 32], format);
        AttachmentView::new(ResourceRef::new(name), &texture).unwrap()
    };
    let color = view("auxiliary opaque color", TextureFormat::Rgba16Float);
    let depth = view("auxiliary opaque depth", TextureFormat::Depth32Float);
    let mut pass = PassDeclaration::nth(PassSlot::Opaque, 1);
    pass.color = Some(crate::compositor::attachment(
        color.resource(),
        &color,
        false,
    ));
    pass.depth = Some(crate::compositor::attachment(
        depth.resource(),
        &depth,
        true,
    ));
    let mut feature = FeaturePass::nth(pass.slot, pass.occurrence);
    feature.color_format = Some(color.format());
    feature.depth_format = Some(depth.format());
    views.extend([color, depth]);
    (
        pass,
        FeatureDeclaration {
            passes: vec![feature],
            effects: vec![],
        },
    )
}

struct AuxiliaryOpaque;
impl worldrunner_render_post::PreparedFeature for AuxiliaryOpaque {
    fn prepare(
        &mut self,
        _: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        Ok(())
    }
    fn draw(&self, _: &worldrunner_render_post::DrawContext, _: &mut wgpu::RenderPass<'_>) {}
}
