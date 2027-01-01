use super::*;
use crate::{
    CaptureJitter, CaptureOutput, RetainedCaptureOutcome, RetainedCaptureProducts,
    RetainedCaptureRecipe, RetainedEvent,
};
use worldrunner_render_scene::{
    compositor::FeatureTarget,
    offscreen::{LinearRgbaImage, ScalarImage},
};

pub(super) fn setup(samples: u32, half_resolution: bool) -> (RetainedHost, Renderer) {
    setup_policy(samples, half_resolution, false)
}
fn setup_policy(samples: u32, half_resolution: bool, full: bool) -> (RetainedHost, Renderer) {
    let mut host = RetainedHost::new(
        crate::renderer::retained_tests::source(),
        crate::ViewerOptions {
            size: if full { [65, 49] } else { [64, 64] },
            frame_profile: crate::FrameProfile::Hdr {
                samples,
                tone_map: crate::ToneMap::Reinhard,
            },
            ssr: Some(worldrunner_render_plan::SceneSsr {
                enabled: true,
                radiance_pyramid: if full {
                    worldrunner_render_plan::SceneSsrPyramid::Full
                } else {
                    worldrunner_render_plan::SceneSsrPyramid::SixLevels
                },
                resolution_scale_micro: if half_resolution { 500_000 } else { 1_000_000 },
                ..Default::default()
            }),
            ..crate::tests::options()
        },
    )
    .unwrap();
    let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    (host, renderer)
}
fn recipe() -> RetainedCaptureRecipe {
    RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![
            CaptureOutput::Srgb8,
            CaptureOutput::LinearHdr,
            CaptureOutput::Depth,
            CaptureOutput::Normals,
            CaptureOutput::AmbientOcclusion,
            CaptureOutput::SsrConfidence,
        ],
        16 * 1024 * 1024,
    )
    .unwrap()
}
fn direct(
    renderer: &Renderer,
    feature: FeatureTarget,
) -> (
    worldrunner_render_scene::Viewport,
    wgpu::TextureFormat,
    Vec<u8>,
) {
    let texture = renderer
        .presentation
        .scheduler
        .feature_target(feature)
        .unwrap();
    let viewport = worldrunner_render_scene::Viewport {
        width: texture.width(),
        height: texture.height(),
    };
    let format = texture.format();
    let mut readback = worldrunner_render_post::Readback::new(
        renderer.context.device(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        worldrunner_render_post::FrameConfig::new([viewport.width, viewport.height], format, 1),
        1024 * 1024,
    )
    .unwrap();
    let bytes = readback
        .read(
            renderer.context.device(),
            renderer.context.submission(),
            texture,
        )
        .unwrap();
    (viewport, format, bytes)
}
fn assert_feature_products(renderer: &Renderer, products: RetainedCaptureProducts) {
    assert!(products.srgb8.is_some());
    assert!(products.linear_hdr.is_some());
    for (feature, image) in [
        (FeatureTarget::Depth, products.depth.unwrap()),
        (
            FeatureTarget::AmbientOcclusion,
            products.ambient_occlusion.unwrap(),
        ),
        (
            FeatureTarget::SsrConfidence,
            products.ssr_confidence.unwrap(),
        ),
    ] {
        let (viewport, format, bytes) = direct(renderer, feature);
        assert_eq!(
            image,
            ScalarImage::from_native(viewport, format, &bytes).unwrap()
        );
    }
    let (viewport, format, bytes) = direct(renderer, FeatureTarget::Normals);
    assert_eq!(
        products.normals.unwrap(),
        LinearRgbaImage::from_native(viewport, format, &bytes).unwrap()
    );
}

#[test]
fn feature_readbacks_equal_existing_targets_at_native_extents() {
    for (samples, half) in [(1, false), (4, true)] {
        let (mut host, mut renderer) = setup(samples, half);
        let id = host.request_capture_recipe(0, recipe()).unwrap();
        assert!(renderer.render_retained(&mut host).unwrap().is_some());
        renderer.drain().unwrap();
        renderer.collect_retained(&mut host).unwrap();
        let Some(RetainedEvent::Capture {
            id: actual,
            outcome: RetainedCaptureOutcome::RecipeCompleted { products, .. },
            ..
        }) = host.take_capture_event()
        else {
            panic!("recipe result");
        };
        assert_eq!(actual, id);
        assert_feature_products(&renderer, *products);
    }
}
#[test]
fn submitted_feature_cancellation_delivers_once_and_releases_maps() {
    let (mut host, mut renderer) = setup(1, false);
    let id = host.request_capture_recipe(0, recipe()).unwrap();
    let _ = renderer.render_retained(&mut host).unwrap();
    host.render.captures.cancel();
    assert!(
        matches!(host.take_capture_event(), Some(RetainedEvent::Capture { id: actual, outcome: RetainedCaptureOutcome::Cancelled, .. }) if actual == id)
    );
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    assert!(host.take_capture_event().is_none());
    assert!(!renderer.streaming.captures.is_pending());
}

fn write_confidence_lanes(
    renderer: &Renderer,
    texture: &wgpu::Texture,
    samples: u32,
    lane_width: u32,
    height: u32,
    columns: u32,
) {
    for (sample, alpha) in [0x3000_u16, 0x3400, 0x3800, 0x3c00]
        .into_iter()
        .take(usize::try_from(samples).unwrap())
        .enumerate()
    {
        let [lo, hi] = alpha.to_le_bytes();
        let bytes =
            [0, 0, 0, 0, 0, 0, lo, hi].repeat(usize::try_from(lane_width * height).unwrap());
        renderer.context.submission().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: u32::try_from(sample).unwrap() % columns * lane_width,
                    y: u32::try_from(sample).unwrap() / columns * height,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(lane_width * 8),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width: lane_width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }
}

fn assert_full_capture_admission(host: &mut RetainedHost) {
    let recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::SsrConfidence],
        400_000,
    )
    .unwrap();
    // Four-sample logical storage is 378672 bytes; the padded allocation
    // would exceed this budget. Admission must agree with actual capture.
    assert!(host.request_capture_recipe(0, recipe).is_ok());
}

#[test]
fn ssr_feature_readbacks_preserve_contiguous_sample_lanes() {
    for (samples, half, full, expected) in [
        (1, false, false, [64, 64]),
        (4, false, false, [256, 64]),
        (1, true, false, [32, 32]),
        (4, true, false, [128, 32]),
        (1, false, true, [65, 49]),
        (4, false, true, [260, 49]),
        (1, true, true, [33, 25]),
        (4, true, true, [132, 25]),
    ] {
        let (mut host, renderer) = setup_policy(samples, half, full);
        if full {
            assert_full_capture_admission(&mut host);
        }
        let scheduler = &renderer.presentation.scheduler;
        let texture = scheduler
            .feature_target(FeatureTarget::SsrConfidence)
            .unwrap();
        let target = scheduler
            .feature_capture(FeatureTarget::SsrConfidence)
            .unwrap();
        assert_eq!(target.size, expected);
        let lane_width = expected[0] / samples;
        write_confidence_lanes(
            &renderer,
            texture,
            samples,
            lane_width,
            expected[1],
            target.columns,
        );
        let device = renderer.context.device();
        let scene = scheduler.targets().texture();
        let outputs = &[CaptureOutput::SsrConfidence];
        let mut readback = Products::new(
            &renderer.context,
            crate::renderer::execution::OutputShape::of(scene),
            scene,
            outputs,
            None,
        )
        .unwrap();
        readback
            .features(&renderer.context, scheduler, outputs)
            .unwrap();
        let mut encoder = renderer.context.submission().begin(device).unwrap();
        readback.encode(&mut encoder, scene, scene).unwrap();
        encoder.finish().submit().unwrap().index().unwrap();
        readback.begin().unwrap();
        renderer.drain().unwrap();
        let image = readback
            .try_read()
            .unwrap()
            .unwrap()
            .ssr_confidence
            .unwrap();
        assert_confidence_lanes(&image, samples, lane_width, expected);
    }
}

fn assert_confidence_lanes(image: &ScalarImage, samples: u32, lane_width: u32, expected: [u32; 2]) {
    assert_eq!([image.viewport.width, image.viewport.height], expected);
    let returned_width = image.viewport.width;
    let trace_width = returned_width / samples;
    assert_eq!(trace_width, lane_width);
    for (sample, expected_alpha) in [0.125_f32, 0.25, 0.5, 1.0]
        .into_iter()
        .take(usize::try_from(samples).unwrap())
        .enumerate()
    {
        for y in 0..image.viewport.height {
            for x in 0..trace_width {
                let packed_x = u32::try_from(sample).unwrap() * trace_width + x;
                let index = usize::try_from(y * returned_width + packed_x).unwrap();
                assert_eq!(image.pixels[index].to_bits(), expected_alpha.to_bits());
            }
        }
    }
}
