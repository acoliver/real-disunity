use super::super::deferred_depth_pixels::{Members, make_renderer, mixed_scene_at};
use super::super::deferred_gbuffer::{ALBEDO, read_rgba8, route};
use super::super::impostor::camera;
use super::super::*;
use crate::compositor::{ColorDepth, FrameRenderer};
use worldrunner_render_post::{AttachmentView, ResourceRef};

#[test]
fn frame_depth_combined_format() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::DEPTH32FLOAT_STENCIL8)
        .expect("combined frame depth requires DEPTH32FLOAT_STENCIL8");
    let (mut renderer, frame, result) = draw(&context, Members::NO_CARD);
    assert!(
        result.is_ok(),
        "combined-format shared draw must succeed: {result:?}"
    );
    let depth = &frame.ssao.as_ref().unwrap().depth;
    assert_eq!(
        depth.format(),
        wgpu::TextureFormat::Depth32FloatStencil8,
        "combined frame must use combined depth-stencil format"
    );
    let no_card_albedo = read_rgba8(&context, &renderer.scene_mut().gbuffer_texture(0).unwrap());
    let no_card_depth = read_aspect(&context, depth, wgpu::TextureAspect::DepthOnly, 4);
    let no_card_stencil = read_aspect(&context, depth, wgpu::TextureAspect::StencilOnly, 1);

    let (mut alone_renderer, alone_frame, alone_result) = draw(&context, Members::ALONE);
    assert!(
        alone_result.is_ok(),
        "combined-format declared-only draw must succeed: {alone_result:?}"
    );
    let alone_albedo = read_rgba8(
        &context,
        &alone_renderer.scene_mut().gbuffer_texture(0).unwrap(),
    );
    let alone_depth = read_aspect(
        &context,
        &alone_frame.ssao.as_ref().unwrap().depth,
        wgpu::TextureAspect::DepthOnly,
        4,
    );
    compare_pixels(
        &no_card_albedo,
        &no_card_depth,
        &no_card_stencil,
        &alone_albedo,
        &alone_depth,
    );
}

fn compare_pixels(
    no_card_albedo: &[[u8; 4]],
    no_card_depth_bytes: &[u8],
    no_card_stencil: &[u8],
    alone_albedo: &[[u8; 4]],
    alone_depth_bytes: &[u8],
) {
    let depth_values = |bytes: &[u8]| {
        bytes
            .chunks_exact(4)
            .map(|texel| f32::from_le_bytes(texel.try_into().unwrap()))
            .collect::<Vec<_>>()
    };
    let no_card_depth = depth_values(no_card_depth_bytes);
    let alone_depth = depth_values(alone_depth_bytes);
    let mut visible = 0;
    let mut occluded = 0;
    for (index, albedo) in no_card_albedo.iter().enumerate() {
        if *albedo == ALBEDO {
            visible += 1;
            assert!(
                (no_card_depth[index] - alone_depth[index]).abs() <= 1.0e-6,
                "visible G-buffer depth must match the declared surface"
            );
            assert_ne!(
                no_card_stencil[index] & 2,
                0,
                "visible G-buffer pixel must carry deferred stencil bit 2"
            );
        }
        if alone_albedo[index] == ALBEDO && *albedo == [0; 4] {
            occluded += 1;
            assert!(
                no_card_depth[index] < alone_depth[index],
                "stock geometry must be nearer than the occluded declared surface"
            );
            assert_eq!(
                no_card_stencil[index] & 2,
                0,
                "occluded G-buffer pixel must not carry deferred stencil bit 2"
            );
        }
    }
    assert!(
        visible > 0,
        "combined-format draw must contain visible declared pixels"
    );
    assert!(
        occluded > 0,
        "combined-format draw must contain occluded declared pixels"
    );
}

fn draw(
    context: &GpuContext,
    members: Members,
) -> (
    ShadowedScene,
    FrameRenderer,
    Result<(), super::super::ShadowError>,
) {
    let scene = mixed_scene_at(members, [-457, 0, 2000]);
    let view = camera();
    let mut renderer = make_renderer(context, &scene);
    renderer.set_depth_fitting(context, None).unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_frame_depth()));
    let mut frame = FrameRenderer::hdr(
        context,
        [view.viewport().width, view.viewport().height],
        crate::offscreen::OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    renderer.scene_mut().register_deferred_route(&mut frame);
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
    let result = super::super::render_views(
        &mut renderer,
        &mut frame,
        context,
        &view,
        ColorDepth {
            color: &color,
            depth: &depth,
        },
    );
    (renderer, frame, result)
}

pub(super) fn read_aspect(
    context: &GpuContext,
    texture: &wgpu::Texture,
    aspect: wgpu::TextureAspect,
    bytes_per_texel: u32,
) -> Vec<u8> {
    assert!(texture.usage().contains(wgpu::TextureUsages::COPY_SRC));
    let width = texture.width();
    let height = texture.height();
    let row_bytes = (width * bytes_per_texel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("combined frame depth aspect readback"),
        size: u64::from(row_bytes * height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let mut source = texture.as_image_copy();
    source.aspect = aspect;
    encoder.copy_texture_to_buffer(
        source,
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    encoder.finish().submit().unwrap().index().unwrap();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let mapped = buffer.slice(..).get_mapped_range().unwrap();
    (0..height)
        .flat_map(|y| {
            let start = usize::try_from(y * row_bytes).unwrap();
            let row_len = usize::try_from(width * bytes_per_texel).unwrap();
            mapped[start..start + row_len].to_vec()
        })
        .collect()
}
