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
    let actual = encode_with_auxiliary_opaque(&context, &source, &maps, &[true], |_| {});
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

#[test]
fn ssr_blend_water_keeps_stock_color_and_depth_with_auxiliary_opaque_first() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = make_scene(Some((0, false)), true);
    let maps = environment(&context);
    let reference = encode_with_auxiliary_opaque(&context, &source, &maps, &[false], |_| {});
    let (normal, _, _) = reference.water_receivers().expect("stock water receivers");
    let coverage = channel(&context, normal.texture(), 0, 3);
    let (reference_color, reference_depth) = stock_outputs(&context, &reference);
    let water_pixels = coverage
        .iter()
        .enumerate()
        .filter(|&(i, &covered)| covered > 0.0 && reference_depth[i] < 1.0)
        .count();
    assert!(
        water_pixels >= 32,
        "only {water_pixels} pixels contain stock water depth"
    );

    let mut frames = 0;
    let actual = encode_with_auxiliary_opaque(&context, &source, &maps, &[true, true], |actual| {
        let (color, depth) = stock_outputs(&context, actual);
        let color_mismatches = color
            .iter()
            .zip(&reference_color)
            .filter(|&(a, b)| (a - b).abs() > 0.000_244_140_63)
            .count();
        let depth_mismatches = depth
            .iter()
            .zip(&reference_depth)
            .filter(|(a, b)| a.to_bits() != b.to_bits())
            .count();
        assert_eq!(
            (color_mismatches, depth_mismatches),
            (0, 0),
            "auxiliary-first frame {frames} changed stock water color/depth"
        );
        frames += 1;
    });
    assert_eq!(frames, 2);
    assert!(actual.stock_plan_statistics().reuses > 0);
}

fn stock_outputs(context: &GpuContext, renderer: &FrameRenderer) -> (Vec<f32>, Vec<f32>) {
    (
        channel(context, renderer.targets().scene().texture(), 0, 0),
        channel(context, renderer.targets().depth().texture(), 0, 0),
    )
}

#[test]
fn ssr_blend_depth_prefix_leaves_blend_variants_to_the_suffix() {
    use crate::blend_work_tests::BLEND_VARIANT_REQUESTS;
    use crate::compositor::{ColorDepth, PrefixContribution};
    use worldrunner_render_post::{FrameEntries, FramePlan, PassSlot};

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = opaque_reflector_scene(false);
    let (mut renderer, pipelines, mut gpu) = composition_scene(&context, &source);
    let device = context.device();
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
    let uniform = frame(&source);
    for index in 0..2 {
        let mut encoder = context.submission().begin(device).unwrap();
        let prefix = renderer
            .stock_depth_prefix(
                device,
                PrefixScene {
                    gpu: &mut gpu,
                    pipelines: &pipelines,
                },
            )
            .unwrap();
        BLEND_VARIANT_REQUESTS.take();
        crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(std::mem::take);
        prefix
            .encode(
                &mut renderer,
                device,
                &mut encoder,
                PrefixScene {
                    gpu: &mut gpu,
                    pipelines: &pipelines,
                },
                uniform,
                PrefixContribution {
                    plan: &FramePlan {
                        entries: FrameEntries::Declared(&[]),
                        views: &[],
                        requested: &[],
                    },
                    features: &mut [],
                },
            )
            .unwrap();
        assert_eq!(
            crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(std::mem::take),
            [PassSlot::DepthNormalPrepass, PassSlot::DepthPyramid(0)]
        );
        assert_eq!(
            BLEND_VARIANT_REQUESTS.take(),
            0,
            "metadata-only prefix requested blend color variants on frame {index}"
        );
        renderer
            .encoding()
            .encode_scene(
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
                uniform,
            )
            .unwrap();
        assert!(
            BLEND_VARIANT_REQUESTS.take() > 0,
            "suffix did not prepare blend color variants"
        );
        assert!(
            crate::scene_metadata::EXECUTED_PASSES
                .with_borrow_mut(std::mem::take)
                .contains(&PassSlot::TransparentAlpha)
        );
        encoder.finish().submit().unwrap().index().unwrap();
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
    auxiliary_first: &[bool],
    mut inspect: impl FnMut(&FrameRenderer),
) -> FrameRenderer {
    let (mut renderer, pipelines, mut gpu) = composition_scene(context, source);
    let device = context.device();
    renderer.set_reflection_environment(device, maps).unwrap();
    let mut views = Vec::new();
    let (auxiliary, declaration) = auxiliary_opaque(device, [32; 2], &mut views);
    for &first in auxiliary_first {
        encode_auxiliary_frame(
            context,
            &mut renderer,
            PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines,
            },
            &frame(source),
            (&auxiliary, &declaration, &views),
            first,
        )
        .unwrap_or_else(|error| {
            let plans = crate::compositor::plan_trace::take();
            panic!("authored auxiliary-first={first}: {error:?}; submitted plans: {plans:#?}");
        });
        inspect(&renderer);
    }
    renderer
}

fn composition_scene(
    context: &GpuContext,
    source: &RenderScene,
) -> (FrameRenderer, ScenePipelines, SceneGpu) {
    let device = context.device();
    let renderer = FrameRenderer::hdr(
        context,
        [32, 32],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let gpu = upload_scene(device, context.submission(), source, &pipelines).unwrap();
    (renderer, pipelines, gpu)
}

pub(in crate::draw::tests) fn encode_auxiliary_frame(
    context: &GpuContext,
    renderer: &mut FrameRenderer,
    scene: PrefixScene<'_>,
    uniform: &FrameUniform,
    auxiliary: (
        &worldrunner_render_post::PassDeclaration,
        &worldrunner_render_post::FeatureDeclaration,
        &[AttachmentView],
    ),
    first: bool,
) -> Result<(), worldrunner_render_post::FrameError> {
    use crate::compositor::{ColorDepth, FrameInput, PassPlan, prepare_stock_scene};
    use worldrunner_render_post::BorrowedFeature;

    let device = context.device();
    crate::compositor::plan_trace::take();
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
        renderer,
        device,
        &mut encoder,
        scene,
        ColorDepth {
            color: &color,
            depth: &depth,
        },
        *uniform,
    )
    .unwrap();
    let plan = stock.plan();
    let (mut passes, mut views) = (plan.entries.declared().into_owned(), plan.views.to_vec());
    let position = if first { 0 } else { passes.len() };
    passes.insert(position, auxiliary.0.clone());
    views.extend_from_slice(auxiliary.2);
    let (stock_declaration, uniform) = (stock.declaration(), stock.frame());
    let offscreen = stock.take_offscreen_operations();
    renderer.encode_frame(
        device,
        &mut encoder,
        PassPlan {
            passes: &passes,
            views: &views,
        },
        offscreen.as_deref(),
        &mut [
            BorrowedFeature {
                declaration: stock_declaration,
                prepared: &mut stock,
            },
            BorrowedFeature {
                declaration: auxiliary.1.clone(),
                prepared: &mut AuxiliaryOpaque,
            },
        ],
        FrameInput {
            uniform,
            shadow: None,
        },
    )?;
    renderer.encode_resolve(&mut encoder);
    encoder.finish().submit().unwrap().index().unwrap();
    Ok(())
}

pub(in crate::draw::tests) fn auxiliary_opaque(
    device: &wgpu::Device,
    size: [u32; 2],
    views: &mut Vec<AttachmentView>,
) -> (
    worldrunner_render_post::PassDeclaration,
    worldrunner_render_post::FeatureDeclaration,
) {
    use worldrunner_render_post::{FeatureDeclaration, FeaturePass, PassDeclaration, PassSlot};
    let view = |name, format| {
        let texture = crate::ssao::passes::texture(device, size, format);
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
    fn draw(
        &self,
        _: &worldrunner_render_post::DrawContext,
        _: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}
