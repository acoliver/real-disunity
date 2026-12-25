//! The xBR compute service equals [`xbr_scale`](super::xbr_scale) byte for byte.

use super::*;

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        u32::try_from(self.0 >> 33).expect("31 bits")
    }

    fn byte(&mut self) -> u8 {
        self.next().to_le_bytes()[0]
    }

    fn below(&mut self, bound: usize) -> usize {
        self.next() as usize % bound
    }
}

fn draw_stroke(
    pixels: &mut [[u8; 4]],
    [width, height]: [usize; 2],
    points: impl Iterator<Item = (usize, usize)>,
    colour: [u8; 4],
) {
    for (x, y) in points {
        if x < width && y < height {
            pixels[y * width + x] = colour;
        }
    }
}

fn draw_mark(
    pixels: &mut [[u8; 4]],
    width: usize,
    height: usize,
    random: &mut Lcg,
    colour: [u8; 4],
) {
    let x = random.below(width);
    let y = random.below(height);
    match random.next() % 4 {
        0 => {
            let (w, h) = (1 + random.below(6), 1 + random.below(6));
            for yy in y..(y + h).min(height) {
                for xx in x..(x + w).min(width) {
                    pixels[yy * width + xx] = colour;
                }
            }
        }
        1 => {
            let points = (0..=random.below(9)).map(|step| (x + step, y + step / 2));
            draw_stroke(pixels, [width, height], points, colour);
        }
        2 => {
            let points = (0..=random.below(9)).map(|step| (x + step / 3, y + step));
            draw_stroke(pixels, [width, height], points, colour);
        }
        _ => pixels[y * width + x] = colour,
    }
}

/// Opaque pixel art: a small palette with rectangles, shallow and steep
/// lines and single pixels, touching every border.
fn pixel_art(width: usize, height: usize, seed: u64) -> Vec<u8> {
    let mut random = Lcg(seed);
    let palette: Vec<[u8; 4]> = (0..7)
        .map(|_| {
            let [r, g, b, _] = random.next().to_le_bytes();
            [r, g, b, 255]
        })
        .collect();
    let mut pixels = vec![palette[0]; width * height];
    for _ in 0..(width * height / 24).max(4) {
        let colour = palette[random.below(palette.len())];
        draw_mark(&mut pixels, width, height, &mut random, colour);
    }
    pixels.into_iter().flatten().collect()
}

/// Noise in every channel, alpha included (alpha must be ignored).
fn noise(width: usize, height: usize, seed: u64) -> Vec<u8> {
    let mut random = Lcg(seed);
    (0..width * height * 4).map(|_| random.byte()).collect()
}

fn flip(rgba: &[u8], width: usize) -> Vec<u8> {
    rgba.chunks_exact(width * 4)
        .rev()
        .flatten()
        .copied()
        .collect()
}

fn test_texture(
    device: &wgpu::Device,
    size: [u32; 2],
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("xbr gpu test"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage,
        view_formats: &[],
    })
}

/// Submits `encoder` with a copy of `destination` and returns the tightly packed rows.
fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mut encoder: wgpu::CommandEncoder,
    destination: &wgpu::Texture,
) -> Vec<u8> {
    let [ow, oh] = [destination.width(), destination.height()];
    let pitch = (ow * 4).next_multiple_of(256);
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("xbr gpu test readback"),
        size: u64::from(pitch) * u64::from(oh),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        destination.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: Some(oh),
            },
        },
        destination.size(),
    );
    let submission = queue.submit([encoder.finish()]);
    staging.slice(..).map_async(wgpu::MapMode::Read, |result| {
        result.unwrap_or_else(|error| panic!("readback map failed: {error}"));
    });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
    let padded = staging.slice(..).get_mapped_range().unwrap().to_vec();
    staging.unmap();
    crate::unpad_rows(pitch, ow as usize * 4, oh, &padded).unwrap()
}

fn gpu_scale(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    service: &XbrUpscale,
    rgba: &[u8],
    frame: XbrFrame,
) -> Vec<u8> {
    let [w, h] = frame.extent;
    let source = test_texture(
        device,
        frame.extent,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    let stored = if frame.bottom_first {
        flip(rgba, w as usize)
    } else {
        rgba.to_vec()
    };
    queue.write_texture(
        source.as_image_copy(),
        &stored,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        source.size(),
    );
    let [ow, oh] = frame.output_extent();
    let destination = test_texture(
        device,
        [ow, oh],
        wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
    );
    let uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("xbr gpu test uniform"),
        size: XBR_UNIFORM_BYTES,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&uniform, 0, &XbrUpscale::uniform_bytes(&frame));
    let group = service
        .bind_group(
            device,
            &source.create_view(&wgpu::TextureViewDescriptor::default()),
            &uniform,
            &destination.create_view(&wgpu::TextureViewDescriptor::default()),
        )
        .unwrap();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    service.record(&mut encoder, &group, &frame).unwrap();
    let read = read_texture(device, queue, encoder, &destination);
    if frame.bottom_first {
        flip(&read, ow as usize)
    } else {
        read
    }
}

#[test]
fn gpu_xbr_equals_the_cpu_implementation_byte_for_byte() {
    let (device, queue) = crate::gpu_tests::gpu();
    let service = XbrUpscale::new(&device);
    let cases = [
        ("pixel art 320x240", [320, 240], pixel_art(320, 240, 7)),
        ("pixel art 37x23", [37, 23], pixel_art(37, 23, 11)),
        ("noise 41x29", [41, 29], noise(41, 29, 3)),
        ("single pixel", [1, 1], vec![9, 200, 30, 255]),
    ];
    for (name, extent, rgba) in &cases {
        // The full frame runs at the presenter's default factor only: the
        // CPU reference is slow in unoptimized test builds.
        let factors = if extent[0] > 64 { 3..=3 } else { XBR_FACTORS };
        for factor in factors {
            let expected = xbr_scale(rgba, extent[0] as usize, extent[1] as usize, factor);
            for bottom_first in [false, true] {
                let frame = XbrFrame {
                    extent: *extent,
                    factor,
                    bottom_first,
                };
                let actual = gpu_scale(&device, &queue, &service, rgba, frame);
                let first = expected
                    .chunks_exact(4)
                    .zip(actual.chunks_exact(4))
                    .position(|(a, b)| a != b);
                assert!(
                    first.is_none(),
                    "{name} {factor}x bottom_first={bottom_first}: first difference at pixel {first:?}"
                );
            }
        }
    }
}
