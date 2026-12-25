use super::*;
use crate::compositor::{ColorDepth, PrefixScene};
use crate::offscreen::LinearRgbaImage;
use worldrunner_render_post::{FrameConfig, Readback};

// An odd extent puts the middle sample exactly on the aim point of the camera.
const EDGE: u32 = 65;
const MID: usize = 32;
const HDR_LIMIT: f32 = 65_504.0;

pub(super) fn linear_capture(context: &GpuContext, scene: &RenderScene) -> LinearRgbaImage {
    let viewport = Viewport {
        width: EDGE,
        height: EDGE,
    };
    let view = SceneView::new(pose(), camera(), viewport).unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), scene, &pipelines).unwrap();
    let mut target = SceneScheduler::new(context, viewport);
    let mut encoder = context.submission().begin(context.device()).unwrap();
    target
        .renderer
        .encoding()
        .encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines,
            },
            ColorDepth {
                color: &target.color,
                depth: &target.depth,
            },
            FrameUniform::new(&view, scene.effects()).unwrap(),
        )
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    let texture = target.renderer.targets().scene().texture();
    let bytes = Readback::new(
        context.device(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([EDGE; 2], OffscreenTarget::SCENE_FORMAT, 1),
        1_000_000,
    )
    .unwrap()
    .read(context.device(), context.submission(), texture)
    .unwrap();
    LinearRgbaImage::from_native(viewport, texture.format(), &bytes).unwrap()
}

pub(super) fn center(image: &LinearRgbaImage) -> [f32; 4] {
    image.pixels[MID * usize::try_from(EDGE).unwrap() + MID]
}

#[test]
fn overlapping_lights_store_finite_hdr_and_preserve_channel_ratios() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let lamp = SceneLocalLightParts {
        position_millimeters: [0, 0, 10],
        decay_micro: 2_000_000,
        specular_scale_micro: 0,
        ..local([1_000_000, 500_000, 250_000])
    };
    let scene = floor(
        SceneAlphaMode::Opaque,
        light_set(std::iter::repeat_n(
            lamp,
            worldrunner_render_plan::MAXIMUM_LOCAL_LIGHTS,
        )),
    );
    let image = linear_capture(&context, &scene);
    let [r, g, b, a] = center(&image);
    assert!(
        image
            .pixels
            .iter()
            .flatten()
            .all(|&channel| { channel.is_finite() && (0.0..=HDR_LIMIT).contains(&channel) }),
        "expected finite HDR, centre = {r}, {g}, {b}, {a}"
    );
    assert_eq!(
        [r, g, b, a].map(f32::to_bits),
        [HDR_LIMIT, HDR_LIMIT / 2.0, HDR_LIMIT / 4.0, 1.0].map(f32::to_bits)
    );
}

#[test]
fn unsaturated_hdr_sample_matches_authored_distance_attenuation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    // At the aim point, the light is straight overhead and the view is 45 degrees off normal.
    let vo_h = (std::f64::consts::FRAC_PI_8).cos();
    let fresnel = 0.04 + 0.96 * (1.0 - vo_h).powi(5);
    let diffuse = (1.0 - fresnel) / std::f64::consts::PI;
    for decay_micro in [1_000_000, 2_000_000] {
        let lamp = SceneLocalLightParts {
            position_millimeters: [0, 0, 2000],
            range_millimeters: 4000,
            intensity_micro: 1_000_000,
            decay_micro,
            specular_scale_micro: 0,
            ..local([1_000_000, 0, 0])
        };
        let scene = floor(SceneAlphaMode::Opaque, light_set([lamp]));
        let [red, green, blue, alpha] = center(&linear_capture(&context, &scene));
        let want = diffuse * 0.9375_f64.powi(2) * 2.0_f64.powf(-f64::from(decay_micro) / 1e6);
        // Includes half-float rounding (at most 0.05% relative) and shader arithmetic.
        assert!(
            (f64::from(red) - want).abs() <= want * 0.001,
            "{red} vs {want}"
        );
        assert_eq!(
            [green, blue, alpha].map(f32::to_bits),
            [0.0, 0.0, 1.0].map(f32::to_bits)
        );
    }
}
