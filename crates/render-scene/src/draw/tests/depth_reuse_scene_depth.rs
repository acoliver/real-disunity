//! Reads scene depth back and compares it with the surfaces that supply it.
use super::*;

pub(super) fn read_scene_depth(context: &GpuContext, texture: &wgpu::Texture) -> Vec<u8> {
    let row = texture.width() * 4;
    let stride = row.div_ceil(256) * 256;
    let buffer = context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("scene depth readback"),
        size: u64::from(stride * texture.height()),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = context
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::DepthOnly,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(texture.height()),
            },
        },
        texture.size(),
    );
    context
        .submission()
        .submit_commands([encoder.finish()])
        .unwrap()
        .index()
        .unwrap();
    crate::draw::tests::map_pixels(context.device(), &buffer)
        .chunks_exact(stride as usize)
        .flat_map(|line| line[..row as usize].iter().copied())
        .collect()
}

pub(super) fn depths(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|pixel| f32::from_le_bytes(pixel.try_into().unwrap()))
        .collect()
}

/// Without a route no camera pass draws the declared quad, so the baseline holds only the relief
/// card. The lit frame must hold the nearer of that card and the G-buffer at every pixel.
pub(super) fn assert_scene_depth_is_the_nearer_surface(
    baseline: &[f32],
    gbuffer: &[f32],
    lit: &[f32],
) {
    assert_eq!(baseline.len(), lit.len());
    assert_eq!(gbuffer.len(), lit.len());
    let (mut from_gbuffer, mut forward_only, mut background) = (0, 0, 0);
    for (index, ((&card, &quad), &depth)) in baseline.iter().zip(gbuffer).zip(lit).enumerate() {
        let (x, y) = (index % SIZE[0] as usize, index / SIZE[0] as usize);
        let (count, name) = if quad < card {
            (&mut from_gbuffer, "G-buffer")
        } else if card < 1.0 {
            (&mut forward_only, "forward")
        } else {
            (&mut background, "background")
        };
        if *count == 0 {
            println!("{name} ({x}, {y}): baseline {card}, G-buffer {quad}, lit {depth}");
        }
        *count += 1;
        assert_eq!(
            depth.to_bits(),
            quad.min(card).to_bits(),
            "{name} depth at ({x}, {y}): baseline {card}, G-buffer {quad}, lit {depth}"
        );
    }
    println!("depths: {from_gbuffer} G-buffer, {forward_only} forward, {background} background");
    assert!(from_gbuffer > 0, "the G-buffer must supply scene depth");
    assert!(forward_only > 0, "the relief card must supply scene depth");
    assert!(background > 0, "the frame must keep cleared depth");
}
