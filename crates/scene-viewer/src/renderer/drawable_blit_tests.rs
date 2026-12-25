//! A presenting frame's output reaches the drawable byte for byte, by copy or by blit.

use super::GpuContext;
use super::drawable_blit::DrawableBlit;
use worldrunner_render_scene::device::DeviceRequest;

const SIZE: [u32; 2] = [7, 5];

fn context() -> GpuContext {
    let instance = worldrunner_render_gpu::test_support::test_instance();
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .unwrap();
    pollster::block_on(GpuContext::from_adapter(adapter, &DeviceRequest::default())).unwrap()
}

fn texture(
    context: &GpuContext,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    context.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("drawable blit test"),
        size: wgpu::Extent3d {
            width: SIZE[0],
            height: SIZE[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: usage | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// A gradient with every channel distinct, so a swizzle or an off-by-one texel shows.
fn gradient() -> Vec<u8> {
    let mut bytes = Vec::new();
    for y in 0..SIZE[1] {
        for x in 0..SIZE[0] {
            let base = u8::try_from(y * SIZE[0] + x).unwrap();
            bytes.extend([base * 7, base * 5 + 1, 255 - base * 3, 17 + base]);
        }
    }
    bytes
}

fn read(context: &GpuContext, texture: &wgpu::Texture) -> Vec<u8> {
    worldrunner_render_post::Readback::new(
        context.device(),
        context.submission().census(),
        worldrunner_render_post::FrameConfig::new(SIZE, texture.format(), 1),
        8192,
    )
    .unwrap()
    .read(context.device(), context.submission(), texture)
    .unwrap()
}

/// Draws `source` into `target` the way submit does, in one frame's submission.
fn present(context: &GpuContext, source: &wgpu::Texture, target: &wgpu::Texture, blit: bool) {
    let mut prepared = context
        .submission()
        .prepare(context.device(), |_, _| Ok::<_, ()>(()))
        .unwrap();
    if blit {
        DrawableBlit::new(context.device()).record(context.device(), &mut prepared, source, target);
    } else {
        prepared.record_after(|encoder| {
            encoder.copy_texture_to_texture(
                source.as_image_copy(),
                target.as_image_copy(),
                source.size(),
            );
        });
    }
    prepared.submit().unwrap().index().unwrap();
}

#[test]
fn copy_and_blit_both_give_the_drawable_the_output_bytes() {
    let context = context();
    for format in [
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        let source = texture(
            &context,
            format,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let bytes = gradient();
        context.submission().write_texture(
            source.as_image_copy(),
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE[0] * 4),
                rows_per_image: None,
            },
            source.size(),
        );
        let copied = texture(&context, format, wgpu::TextureUsages::COPY_DST);
        present(&context, &source, &copied, false);
        assert_eq!(
            read(&context, &copied),
            bytes,
            "copy into a {format:?} drawable"
        );
        let drawn = texture(&context, format, wgpu::TextureUsages::RENDER_ATTACHMENT);
        present(&context, &source, &drawn, true);
        assert_eq!(
            read(&context, &drawn),
            bytes,
            "blit into a {format:?} drawable"
        );
    }
}
