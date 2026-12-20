//! End-to-end shadowed frame draw proving the real draw path satisfies every R-2b constructor
//! assert (gather order on receiver siblings, alpha shadow-layout agreement, diagnostics option
//! agreement, context entry class, and blend/contour parent variants).

use super::*;
use crate::compositor::{ColorDepth, FrameRenderer};
use crate::draw::PreparedScene;
use crate::object::contexts::{ForwardInputs, ForwardOrigin, ObjectContextInputs};
use crate::renderer::depth::DepthMode;
use crate::shadows::ShadowedTarget;
use worldrunner_render_post::ToneMap;

fn draw_source() -> RenderScene {
    let base = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut parts = fixture::effects_parts(600_000);
    parts.ssao = Some(SceneSsao {
        receiver: SceneSsaoReceiver::DepthAwareGather,
        depth_footprint: SceneSsaoDepthFootprint::default(),
        kernel: SceneSsaoKernel::Hemisphere,
        filter: SceneSsaoFilter::DepthAwareBox,
        radius_millimeters: 2000,
        intensity_micro: 1_000_000,
        sample_count: 16,
        bias_millimeters: 10,
        horizon_angle_millidegrees: 90_000,
    });
    let mut styles = vec![None; 256];
    styles[7] = Some(SceneContourStyle::default());
    let effects = SceneEffects::new(parts)
        .unwrap()
        .with_ssr(SceneSsr {
            enabled: true,
            ..Default::default()
        })
        .unwrap()
        .with_contours(SceneContours::new([1920, 1080], styles).unwrap())
        .unwrap();

    let mut materials = base.resources().materials().to_vec();
    materials.push(
        SceneMaterial::new(SceneMaterialParts {
            albedo: TextureHandle::from_raw(0),
            normal: None,
            roughness_metallic: None,
            ambient_occlusion: None,
            self_illumination: None,
            roughness_micro: 1_000_000,
            metalness_micro: 0,
            alpha_mode: SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
            double_sided: false,
        })
        .unwrap(),
    );
    let mut objects = base.geometry().objects().to_vec();
    objects[1] = objects[1].with_contour_id(7);
    objects.push(fixture::object([0, 0, 500], 1, 2));

    RenderScene::new(SceneParts {
        resources: SceneResources::new(base.resources().textures().to_vec(), materials).unwrap(),
        geometry: SceneGeometry::new(base.geometry().meshes().to_vec(), objects).unwrap(),
        terrain: None,
        effects: Some(effects),
    })
    .unwrap()
}

#[test]
fn shadowed_frame_with_gather_ssr_blend_contours_and_diagnostics_records_its_contexts() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = draw_source();
    let size = [view().viewport().width, view().viewport().height];
    let mut frame = FrameRenderer::hdr(
        &context,
        size,
        OffscreenTarget::COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    let mut resident = ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        settings(),
        ShadowedTarget::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();

    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        frame.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let mut capture =
        crate::renderer::local_light_diagnostics::supported(context.device(), context.adapter())
            .then(|| {
                resident
                    .gpu
                    .begin_local_light_diagnostics(
                        context.device(),
                        context.adapter(),
                        &mut encoder,
                        1,
                    )
                    .unwrap()
            });
    resident
        .encode_with(
            &context,
            &view(),
            ColorDepth {
                color: &color,
                depth: &depth,
            },
            &mut encoder,
            &mut frame,
        )
        .unwrap();
    if let Some(token) = capture.as_mut() {
        let _ = resident
            .gpu
            .finish_local_light_diagnostics(context.device(), &mut encoder, token)
            .unwrap();
    }
    encoder.finish().submit().unwrap().index().unwrap();
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();

    let selected = frame
        .receiver_pipelines(resident.receiver_pipelines_for_test(), DepthMode::Reuse)
        .for_depth(DepthMode::Reuse)
        .for_receiver(SceneSsaoReceiver::DepthAwareGather);
    assert!(
        matches!(
            selected.object_context().inputs(),
            ObjectContextInputs::Forward(ForwardInputs {
                origin: ForwardOrigin::Shadowed {
                    ssao: true,
                    reflection: true,
                    velocity: false,
                },
                receiver: Some(_),
                gather: Some(SceneSsaoReceiver::DepthAwareGather),
                diagnostics: false,
            })
        ),
        "unexpected selected context record: {:?}",
        selected.object_context().inputs()
    );
}
