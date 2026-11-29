use super::*;
use crate::compositor::PrefixScene;
use crate::test_support::upload_scene;

#[test]
fn gpu_capture_adapters_and_copy_output_match_direct_capture_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = required_context();
    let scene = fixture::scene(false);
    let view = fixture::view(&scene, viewport(65, 47));
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    gpu.set_frame(
        context.queue(),
        FrameUniform::new(&view, scene.effects()).unwrap(),
    );
    let expected = direct_capture(&context, &gpu, &pipelines, view.viewport());
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    assert_eq!(
        target.render(&context, &mut gpu, &pipelines).unwrap(),
        expected
    );
    assert_eq!(capture_scene(&context, &scene, &view).unwrap(), expected);
    assert_eq!(
        composed_capture(&context, &mut gpu, &pipelines, view.viewport()),
        expected
    );
}
fn direct_capture(
    context: &GpuContext,
    scene: &SceneGpu,
    pipelines: &ScenePipelines,
    viewport: Viewport,
) -> RgbaImage {
    let mut target = OffscreenTarget::new(context.device(), viewport).unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    {
        let pass = worldrunner_render_gpu::submission::RecordingRenderPass::begin(
            &mut encoder,
            &wgpu::RenderPassDescriptor {
                label: Some("offscreen scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target.color_view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: target.depth_view(),
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        scene.draw(pass, pipelines).unwrap();
    }
    target.encode_readback(&mut encoder).unwrap();
    let submitted = encoder.finish().submit().unwrap();
    target.read_encoded(context, submitted).unwrap()
}
fn composed_capture(
    context: &GpuContext,
    scene: &mut SceneGpu,
    pipelines: &ScenePipelines,
    viewport: Viewport,
) -> RgbaImage {
    use worldrunner_render_post::{AttachmentView, ResourceRef};
    let mut renderer = crate::compositor::FrameRenderer::with_output(
        context.device(),
        FrameConfig::new(
            [viewport.width, viewport.height],
            OffscreenTarget::COLOR_FORMAT,
            1,
        ),
        OffscreenTarget::COLOR_FORMAT,
    )
    .unwrap();
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        renderer.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        renderer.targets().depth().texture(),
    )
    .unwrap();
    let mut target = OffscreenTarget::new(context.device(), viewport).unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let frame = scene.resident_frame();
    renderer
        .encoding()
        .encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene {
                gpu: scene,
                pipelines,
            },
            crate::compositor::ColorDepth {
                color: &color,
                depth: &depth,
            },
            frame,
        )
        .unwrap();
    renderer
        .encode_output(&mut encoder, target.color_view())
        .unwrap();
    target.encode_readback(&mut encoder).unwrap();
    let submitted = encoder.finish().submit().unwrap();
    target.read_encoded(context, submitted).unwrap()
}
