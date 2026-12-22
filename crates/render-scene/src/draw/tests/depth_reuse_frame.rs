//! Stock scheduling, temporal identity and immutable products across water, resize and slots.
use super::*;
use crate::compositor::ColorDepth;
use crate::compositor::PrefixScene;
use crate::draw::PreparedScene;
use crate::shadows::ShadowedTarget;
use crate::test_support::upload_scene;
use worldrunner_render_post::{AttachmentView, ResourceRef, ToneMap};
#[path = "receiver_gradients.rs"]
mod receiver_gradients;
#[path = "depth_reuse_transitions.rs"]
mod transitions;

pub(super) fn source() -> RenderScene {
    let base = terrain_scene(1);
    let mut parts = effect_parts();
    parts.anti_alias = SceneAntiAlias::taa(900_000);
    parts.ssao = Some(crate::ssr::neutral_ao());
    let mut atmosphere = crate::sky::scene_tests::atmosphere(0);
    atmosphere.meshes[0].material = MaterialHandle::from_raw(0);
    let effects = SceneEffects::new(parts)
        .unwrap()
        .with_ssr(worldrunner_render_plan::SceneSsr {
            enabled: true,
            ..Default::default()
        })
        .unwrap()
        .with_atmosphere(atmosphere)
        .unwrap()
        .with_water_bodies(vec![worldrunner_render_plan::SceneWaterBody {
            material: worldrunner_render_plan::SceneWaterSettings::STOCK,
            surface: worldrunner_render_plan::SceneWaterSurface::Rectangle,
            flow_millimeters_per_second: [0; 2],
            height_millimeters: -100,
            east_min_millimeters: -4000,
            north_min_millimeters: -4000,
            east_extent_millimeters: 8000,
            north_extent_millimeters: 8000,
            color_micro: [50_000, 200_000, 250_000],
            absorption_micro: [300_000, 100_000, 50_000],
            roughness_micro: 200_000,
        }])
        .unwrap();
    base.with_objects_and_effects(base.geometry().objects().to_vec(), Some(effects))
        .unwrap()
}

fn sequence(context: &GpuContext, independent: bool, shadows: bool) -> Vec<Vec<Vec<u8>>> {
    let source = source();
    let device = context.device();
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions {
            ssao: true,
            taa_velocity: true,
            ..ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1)
        },
    )
    .unwrap();
    let mut renderer = FrameRenderer::hdr(
        context,
        SIZE,
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    if independent {
        renderer.independent_depth_for_test(device);
    }
    let mut gpu = upload_scene(device, context.submission(), &source, &pipelines).unwrap();
    stage_quad(context, &mut gpu, &pipelines);
    let mut shadowed = shadows.then(|| {
        crate::shadows::ShadowedScene::new(
            context,
            PreparedScene::new(&source).unwrap(),
            shadow_settings(),
            ShadowedTarget {
                velocity: true,
                ..ShadowedTarget::new(TextureFormat::Rgba16Float, 1)
            },
        )
        .unwrap()
    });
    if let Some(shadowed) = &mut shadowed {
        let (gpu, pipelines) = shadowed.scene_and_pipelines_mut();
        stage_quad(context, gpu, pipelines);
    }
    [0.0, 0.125, 0.25, 0.375]
        .into_iter()
        .enumerate()
        .map(|(index, time)| {
            draw_frame(
                context,
                &mut renderer,
                (&mut gpu, &pipelines),
                shadowed.as_mut(),
                &source,
                index,
                time,
            )
        })
        .collect()
}

fn stage_quad(context: &GpuContext, gpu: &mut SceneGpu, pipelines: &ScenePipelines) {
    gpu.set_dynamic_contribution(
        context.device(),
        context.submission(),
        pipelines,
        &[],
        &[crate::dynamic::DynamicQuad {
            position: [0.0, -0.5, 0.7],
            tint: [0.3, 0.8, 0.2, 0.5],
            ..Default::default()
        }],
    )
    .unwrap();
}

pub(super) fn draw_frame(
    context: &GpuContext,
    renderer: &mut FrameRenderer,
    gpu: (&mut SceneGpu, &ScenePipelines),
    shadowed: Option<&mut crate::shadows::ShadowedScene>,
    source: &RenderScene,
    index: usize,
    time: f32,
) -> Vec<Vec<u8>> {
    draw_frame_at(
        context,
        renderer,
        gpu,
        shadowed,
        (source, index, time),
        pose(),
        worldrunner_camera::ViewConvention::RIGHT_HANDED,
    )
}

fn draw_frame_at(
    context: &GpuContext,
    renderer: &mut FrameRenderer,
    gpu: (&mut SceneGpu, &ScenePipelines),
    shadowed: Option<&mut crate::shadows::ShadowedScene>,
    source_frame: (&RenderScene, usize, f32),
    pose: CameraPose,
    convention: worldrunner_camera::ViewConvention,
) -> Vec<Vec<u8>> {
    draw_frame_with_view(context, renderer, gpu, shadowed, source_frame, |viewport| {
        SceneView::with_convention(pose, camera(), viewport, convention).unwrap()
    })
}

fn draw_frame_with_view(
    context: &GpuContext,
    renderer: &mut FrameRenderer,
    gpu: (&mut SceneGpu, &ScenePipelines),
    mut shadowed: Option<&mut crate::shadows::ShadowedScene>,
    source_frame: (&RenderScene, usize, f32),
    camera: impl FnOnce(Viewport) -> SceneView,
) -> Vec<Vec<u8>> {
    let (source, index, time) = source_frame;
    let device = context.device();
    let (gpu, pipelines) = gpu;
    assert_eq!(
        renderer.water.is_some(),
        !source.effects().unwrap().water_bodies().is_empty()
    );
    if index == 2 {
        renderer.resize(device, [67, 51]).unwrap();
    }
    if index == 3 {
        renderer.resize(device, SIZE).unwrap();
    }
    renderer.set_frame_time(std::time::Duration::from_secs_f32(time));
    renderer.select_frame_slot(index % 3);
    if let Some(shadowed) = &mut shadowed {
        shadowed.select_frame_slot(index % 3);
    }
    let size = renderer.targets().config().size;
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        renderer.targets().scene().texture(),
    )
    .unwrap();
    let independent = renderer
        .receiver_reference
        .filter(|mode| mode.depth() != crate::renderer::depth::DepthMode::Reuse)
        .map(|mode| crate::ssao::passes::texture(device, size, mode.depth().format()));
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        independent
            .as_ref()
            .unwrap_or(renderer.targets().depth().texture()),
    )
    .unwrap();
    let output =
        worldrunner_render_post::color_texture(device, "temporal differential", size, COLOR_FORMAT);
    let view = camera(Viewport {
        width: size[0],
        height: size[1],
    });
    let frame = FrameUniform::new(&view, source.effects()).unwrap();
    context
        .submission()
        .prepare(device, |encoder, _| {
            if let Some(shadowed) = &mut shadowed {
                shadowed
                    .encode_with(
                        context,
                        &view,
                        ColorDepth {
                            color: &color,
                            depth: &depth,
                        },
                        encoder,
                        renderer,
                    )
                    .unwrap();
            } else {
                renderer
                    .encoding()
                    .encode_scene(
                        device,
                        encoder,
                        PrefixScene { gpu, pipelines },
                        crate::compositor::ColorDepth {
                            color: &color,
                            depth: &depth,
                        },
                        frame,
                    )
                    .unwrap();
            }
            renderer
                .encode_output(
                    encoder,
                    &output.create_view(&TextureViewDescriptor::default()),
                )
                .unwrap();
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    let mut products = frame_products(context, renderer, index % 3, Some(depth.texture()));
    products.push(capture::read(context, &output));
    products
}

fn frame_products(
    context: &GpuContext,
    renderer: &FrameRenderer,
    slot: usize,
    depth: Option<&wgpu::Texture>,
) -> Vec<Vec<u8>> {
    let screen = renderer.ssao.as_ref().unwrap();
    if renderer.ssr.is_none() {
        return [
            renderer.targets().scene().texture(),
            depth.unwrap_or(renderer.targets().depth().texture()),
            &screen.normals,
            screen.passes.depth_levels()[0],
        ]
        .map(|texture| capture::read(context, texture))
        .to_vec();
    }
    let reflections = renderer.ssr.as_ref().unwrap();
    let snapshots = &renderer.snapshots.as_ref().unwrap()[slot];
    let mut textures = vec![
        renderer.targets().scene().texture(),
        depth.unwrap_or(renderer.targets().depth().texture()),
        &screen.normals,
        reflections.material_target(),
        screen.passes.depth_levels()[0],
        renderer.targets().velocity_texture().unwrap(),
    ];
    if renderer.water.is_some() {
        assert_ne!(
            capture::read(context, snapshots.depth()),
            capture::read(context, snapshots.final_depth()),
            "water fixture must write depth in front of opaque receivers"
        );
    }
    textures.extend([&snapshots.color, snapshots.depth(), snapshots.final_depth()]);
    textures.extend(reflections.textures());
    if let Some(water) = &renderer.water {
        textures.extend(water.receivers()[slot].iter());
    }
    textures
        .iter()
        .map(|texture| capture::read(context, texture))
        .collect()
}

#[test]
fn gpu_paired_depth_preserves_water_sky_temporal_slots_resize_and_shadows() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for shadows in [false, true] {
        assert_eq!(
            sequence(&context, true, shadows),
            sequence(&context, false, shadows),
            "shadows={shadows}"
        );
    }
}

pub(super) fn shadow_settings() -> crate::shadows::DirectionalShadowSettings {
    crate::shadows::DirectionalShadowSettings {
        resolution: 32,
        focus_meters: glam::Vec3::ZERO,
        half_extent_meters: 10.0,
        depth_half_extent_meters: 10.0,
        depth_bias: 0.0,
        normal_bias_meters: 0.0,
        refresh_policy: crate::shadows::CascadeRefreshPolicy::default(),
    }
}

fn sdsm_frame(context: &GpuContext, independent: bool) -> Vec<Vec<u8>> {
    use crate::shadows::sdsm::{AdoptionPolicy, SdsmSettings};
    let source = source();
    let device = context.device();
    let mut scheduler = FrameRenderer::hdr(
        context,
        SIZE,
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    if independent {
        scheduler.independent_depth_for_test(device);
    }
    scheduler.set_frame_time(std::time::Duration::from_secs_f32(0.125));
    let mut shadowed = crate::shadows::ShadowedScene::new(
        context,
        PreparedScene::new(&source).unwrap(),
        shadow_settings(),
        ShadowedTarget {
            velocity: true,
            ..ShadowedTarget::new(TextureFormat::Rgba16Float, 1)
        },
    )
    .unwrap();
    shadowed
        .set_depth_fitting(
            context,
            Some(SdsmSettings {
                policy: AdoptionPolicy::SameFrameCapture,
                range: worldrunner_render_shadow::RangeFit {
                    near_step: 0.1,
                    far_step: 1.0,
                    minimum_span: 1.0,
                    minimum_span_policy: worldrunner_render_shadow::MinimumSpanPolicy::ExtendNear,
                    active_maximum: None,
                    split_lambda: 0.5,
                    split_policy: worldrunner_render_shadow::SplitPolicy::Practical,
                },
            }),
        )
        .unwrap();
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        scheduler.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        scheduler.targets().depth().texture(),
    )
    .unwrap();
    assert_eq!(
        scheduler.ssao.as_ref().unwrap().depth == *depth.texture(),
        !independent
    );
    let view = SceneView::new(
        pose(),
        camera(),
        Viewport {
            width: SIZE[0],
            height: SIZE[1],
        },
    )
    .unwrap();
    let fit = shadowed
        .render_depth_fitted_host(
            context,
            &view,
            crate::compositor::ColorDepth {
                color: &color,
                depth: &depth,
            },
            crate::shadows::sdsm::HostFrame {
                source_frame: Some(0),
                same_frame_capture: false,
                terms: &[],
            },
            &mut scheduler,
        )
        .unwrap()
        .fit
        .unwrap();
    assert_eq!((fit.source_frame, fit.adopted_frame), (0, 0));
    assert_eq!(shadowed.last_depth_fit(), Some(fit));
    // Reading all products requires the suffix to have completed Opaque, snapshots and water.
    let products = frame_products(context, &scheduler, 0, None);
    assert!(
        products[1]
            .chunks_exact(4)
            .any(|pixel| pixel != 1.0_f32.to_le_bytes())
    );
    products
}

#[test]
fn gpu_same_frame_sdsm_shared_depth_completes_opaque_snapshots_and_water_suffix() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    assert_eq!(sdsm_frame(&context, true), sdsm_frame(&context, false));
}
