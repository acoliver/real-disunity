use glam::Vec3;
use worldrunner_render_plan::{
    SceneTexture, TexelFormat, TextureColorSpace, simulation::SpriteTextures,
};
use worldrunner_render_post::{AttachmentView, ResourceRef};
use worldrunner_render_scene::Viewport;
use worldrunner_render_scene::compositor::PrefixScene;
use worldrunner_render_scene::renderer::ScenePipelineOptions;
use worldrunner_render_scene::{
    compositor::FrameRenderer,
    device::{DeviceRequest, GpuContext},
    draw::SceneGpu,
    frame::FrameUniform,
    offscreen::OffscreenTarget,
    renderer::ScenePipelines,
    simulation::WorldSceneContribution,
};
use worldrunner_world_simulation::{
    ComponentDesc, LocalTransform, ObjectDesc, World, WorldSettings,
    presentation::{
        Camera, CoverageTexture, Sprite, SpritePlacement, SpriteRenderer,
        extraction::{WorldRenderPlan, append_ui, extract_world},
    },
    ui::contribution::{UiGlyphQuad, UiRenderPlan, UiTextContribution},
};

fn contribution(size: [u32; 2]) -> WorldSceneContribution {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let camera = world
        .create_object(ObjectDesc {
            local_transform: LocalTransform {
                translation: Vec3::new(0., 0., -10.),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
    world
        .add_component(
            camera,
            ComponentDesc::Camera(Camera {
                half_height: 2.,
                background: [0., 0., 0., 0.25],
                ..Default::default()
            }),
        )
        .unwrap();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            object,
            ComponentDesc::Sprite(SpriteRenderer {
                sprite: Some(Sprite {
                    identity: 0,
                    texture: 42,
                    rect: [0., 0., 1., 1.],
                    texture_size: [1, 1],
                    placement: SpritePlacement::FullRect,
                    pivot: [0.5, 0.5],
                    pixels_per_unit: 0.5,
                }),
                color: [0.5, 1., 1., 0.5],
                ..Default::default()
            }),
        )
        .unwrap();
    let textures = SpriteTextures {
        textures: std::collections::BTreeMap::from([(
            42,
            std::sync::Arc::new(SceneTexture::Texels {
                format: TexelFormat::Rgba8Unorm,
                color_space: TextureColorSpace::Srgb,
                width: 1,
                height: 1,
                mips: 1,
                bytes: vec![128, 64, 32, 128].into_boxed_slice(),
            }),
        )]),
    };
    WorldSceneContribution::new(extract_world(&world, size).unwrap(), &textures.textures).unwrap()
}
struct Capture {
    image: Vec<u8>,
    passes: Vec<worldrunner_render_post::PassId>,
}
fn capture(
    context: &GpuContext,
    gpu: &mut SceneGpu,
    pipelines: &ScenePipelines,
    size: [u32; 2],
    samples: u32,
    contribution: &WorldSceneContribution,
) -> Vec<u8> {
    capture_with_stages(context, gpu, pipelines, size, samples, contribution).image
}

fn capture_with_stages(
    context: &GpuContext,
    gpu: &mut SceneGpu,
    pipelines: &ScenePipelines,
    size: [u32; 2],
    samples: u32,
    contribution: &WorldSceneContribution,
) -> Capture {
    let mut renderer = FrameRenderer::hdr(
        context,
        size,
        OffscreenTarget::COLOR_FORMAT,
        samples,
        worldrunner_render_post::ToneMap::Clamp,
        None,
    )
    .unwrap();
    let support = renderer
        .configure_timing(
            context.device(),
            context.submission(),
            worldrunner_render_post::TimingMode::Optional,
        )
        .unwrap();
    let [r, g, b, a] = contribution.clear;
    renderer
        .set_clear_color(wgpu::Color { r, g, b, a })
        .unwrap();
    let color = AttachmentView::new(
        ResourceRef::new("sprite color"),
        renderer.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("sprite depth"),
        renderer.targets().depth().texture(),
    )
    .unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    renderer.begin_timing(1).unwrap();
    renderer
        .encoding()
        .encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene { gpu, pipelines },
            worldrunner_render_scene::compositor::ColorDepth {
                color: &color,
                depth: &depth,
            },
            FrameUniform::unlit(&contribution.view),
        )
        .unwrap();
    let mut output = OffscreenTarget::new(
        context.device(),
        Viewport {
            width: size[0],
            height: size[1],
        },
    )
    .unwrap();
    renderer
        .encode_output(&mut encoder, output.color_view())
        .unwrap();
    output.encode_readback(&mut encoder).unwrap();
    let submission = encoder.finish().submit().unwrap();
    let image = output
        .read_encoded(context, submission.index().unwrap())
        .unwrap()
        .pixels;
    let expected = usize::from(support == worldrunner_render_post::TimingSupport::Supported);
    let passes =
        worldrunner_render_scene::test_support::take_timings(context.device(), expected, || {
            renderer.take_timings()
        })
        .into_iter()
        .flat_map(|frame| frame.passes.into_iter().map(|pass| pass.pass_id))
        .collect();
    Capture { image, passes }
}
fn sorting_plan(base: &WorldSceneContribution, orders: &[i32]) -> WorldSceneContribution {
    use worldrunner_world_simulation::presentation::{SpriteLighting, extraction::SpriteQuad};
    let source = &base.quads[0];
    let quads = orders
        .iter()
        .map(|&sorting_order| SpriteQuad {
            lighting: SpriteLighting::Unlit,
            overlay: true,
            corners: source.corners.unwrap(),
            uv_rect: source.uv_rect,
            color: match sorting_order {
                0 => [1., 0., 0., 1.],
                20 => [0., 1., 0., 1.],
                _ => [0., 0., 1., 1.],
            },
            texture: Some(42),
            sorting_layer: 0,
            sorting_order,
            sort_key: worldrunner_world_simulation::DrawSortKey::ungrouped(0, sorting_order),
        })
        .collect();
    let plan = WorldRenderPlan {
        camera: Some(*base.view.resolved_view()),
        camera_state: None,
        clear: base.clear,
        quads,
        textures: std::collections::BTreeMap::new(),
    };
    let texture = std::sync::Arc::new(SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![255; 4].into_boxed_slice(),
    });
    WorldSceneContribution::new(plan, &std::collections::BTreeMap::from([(42, texture)])).unwrap()
}

fn capture_contribution(
    context: &GpuContext,
    pipelines: &ScenePipelines,
    contribution: &WorldSceneContribution,
) -> Vec<u8> {
    let mut gpu = SceneGpu::empty(context.device(), context.submission(), pipelines).unwrap();
    gpu.set_dynamic_contribution(
        context.device(),
        context.submission(),
        pipelines,
        &contribution.textures,
        &contribution.quads,
    )
    .unwrap();
    capture(context, &mut gpu, pipelines, [32, 32], 1, contribution)
}

#[test]
fn world_plan_order_survives_the_second_sort_in_drawn_pixels() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let base = contribution([32, 32]);
    let grouped = sorting_plan(&base, &[0, 20, 10]);
    let outside_only = sorting_plan(&base, &[10]);
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let grouped_image = capture_contribution(&context, &pipelines, &grouped);
    let outside_image = capture_contribution(&context, &pipelines, &outside_only);
    for quad in grouped.quads.iter().chain(&outside_only.quads) {
        assert!(!quad.depth_test, "depth cannot hide an outside quad");
        let corners = quad.corners.unwrap();
        let min_x = corners
            .iter()
            .map(|corner| corner[0])
            .fold(f32::MAX, f32::min);
        let max_x = corners
            .iter()
            .map(|corner| corner[0])
            .fold(f32::MIN, f32::max);
        let min_y = corners
            .iter()
            .map(|corner| corner[1])
            .fold(f32::MAX, f32::min);
        let max_y = corners
            .iter()
            .map(|corner| corner[1])
            .fold(f32::MIN, f32::max);
        assert!(
            min_x <= 0. && max_x >= 0. && min_y <= 0. && max_y >= 0.,
            "the center pixel lies inside every compared quad"
        );
    }
    let center = (16 * 32 + 16) * 4;
    assert_eq!(
        &grouped_image[center..center + 4],
        &outside_image[center..center + 4]
    );
}

#[test]
fn native_sprites_share_srgb_alpha_msaa_resize_and_unload() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    for samples in [1, 4] {
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, samples),
        )
        .unwrap();
        let mut gpu = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
        for size in [[32, 32], [48, 24]] {
            let frame = contribution(size);
            gpu.set_dynamic_contribution(
                context.device(),
                context.submission(),
                &pipelines,
                &frame.textures,
                &frame.quads,
            )
            .unwrap();
            let image = capture(&context, &mut gpu, &pipelines, size, samples, &frame);
            let center = usize::try_from((size[1] / 2 * size[0] + size[0] / 2) * 4).unwrap();
            for (&actual, expected) in image[center..center + 4].iter().zip([46u8, 30, 12, 112]) {
                assert!(
                    actual.abs_diff(expected) <= 2,
                    "samples={samples} actual={actual} expected={expected}"
                );
            }
            assert_eq!(&image[..4], &[0, 0, 0, 64]);
            gpu.clear_dynamic();
            let image = capture(&context, &mut gpu, &pipelines, size, samples, &frame);
            assert_eq!(&image[center..center + 4], &[0, 0, 0, 64]);
        }
    }
}

fn glyph_frame(size: [u32; 2]) -> WorldSceneContribution {
    use worldrunner_world_simulation::ui::UiLayout;
    let frame = contribution(size);
    let mut plan = WorldRenderPlan {
        camera_state: None,
        camera: Some(*frame.view.resolved_view()),
        clear: frame.clear,
        quads: vec![],
        textures: std::collections::BTreeMap::new(),
    };
    let mut world = World::new(WorldSettings::default()).unwrap();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let pixels = glam::UVec2::from_array(size).as_vec2();
    let ui = UiRenderPlan {
        layout: UiLayout {
            viewport: size.into(),
            rects: vec![],
        },
        graphics: vec![],
        texts: vec![UiTextContribution {
            object,
            canvas: object,
            hierarchy_order: 0,
            clip_rect: [0, 0, size[0], size[1]],
            overlay: true,
            sorting_layer: 0,
            sorting_order: 0,
            sort_key: worldrunner_world_simulation::DrawSortKey::ungrouped(0, 0),
            color: [1., 1., 1., 0.5],
            texture: Some(CoverageTexture {
                width: 1,
                height: 1,
                bytes: vec![128].into(),
            }),
            quads: vec![UiGlyphQuad {
                link: None,
                color: [1.; 4],
                corners: [
                    [0., 0., 0.],
                    [pixels.x, 0., 0.],
                    [pixels.x, pixels.y, 0.],
                    [0., pixels.y, 0.],
                ],
                uv: [[0., 1.], [1., 1.], [1., 0.], [0., 0.]],
            }],
        }],
    };
    append_ui(&mut plan, &ui).unwrap();
    WorldSceneContribution::new(plan, &std::collections::BTreeMap::new()).unwrap()
}
#[test]
fn glyph_coverage_and_tint_alpha_reach_the_shared_srgb_target() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    for samples in [1, 4] {
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, samples),
        )
        .unwrap();
        let mut gpu = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
        let frame = glyph_frame([32, 32]);
        gpu.set_dynamic_contribution(
            context.device(),
            context.submission(),
            &pipelines,
            &frame.textures,
            &frame.quads,
        )
        .unwrap();
        let image = capture(&context, &mut gpu, &pipelines, [32, 32], samples, &frame);
        for (&actual, expected) in image[(16 * 32 + 16) * 4..(16 * 32 + 16) * 4 + 4]
            .iter()
            .zip([137u8, 137, 137, 112])
        {
            assert!(
                actual.abs_diff(expected) <= 2,
                "samples={samples} actual={actual} expected={expected}"
            );
        }
    }
}

#[test]
fn native_global_lights_multiply_exact_gpu_pixels() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    for samples in [1, 4] {
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, samples),
        )
        .unwrap();
        let mut gpu = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
        // Two enabled lights of intensity 2 add on a white texel, so the product is four times the
        // colour; the colour is chosen so that it encodes near sRGB codes 64, 128 and 192.
        let lit_colour =
            [0.012_817_365_f32, 0.053_965_125, 0.131_778_78].map(|c| f64::from(c * 4.0));
        for (lit, layer, active_light, expected) in [
            (true, 7, Some(true), lit_colour),
            (true, 8, Some(true), [0.0; 3]),
            (false, 7, Some(true), [1.0; 3]),
            (true, 7, Some(false), [1.0; 3]),
            (true, 7, None, [1.0; 3]),
        ] {
            let frame = global_light_frame(lit, layer, active_light);
            gpu.set_dynamic_contribution(
                context.device(),
                context.submission(),
                &pipelines,
                &frame.textures,
                &frame.quads,
            )
            .unwrap();
            let image = capture(&context, &mut gpu, &pipelines, [16, 16], samples, &frame);
            let center = (8 * 16 + 8) * 4;
            assert_linear_pixel(
                &image[center..center + 4],
                expected,
                &format!("samples={samples} lit={lit} layer={layer} enabled={active_light:?}"),
            );
        }
    }
}

/// Asserts the RGB codes of `pixel` are within the derived output bound of the unquantised sRGB
/// encoding of the linear `want`, and that alpha holds the stored 1.0 as 255. The scene target is
/// the 8-bit sRGB attachment itself, so the only quantisation is the final store (no half
/// intermediate). A linear value of 0 or 1 leaves no room: only code 0 or 255 is within bound.
fn assert_linear_pixel(pixel: &[u8], want: [f64; 3], context: &str) {
    for (channel, (&code, linear)) in pixel.iter().zip(want).enumerate() {
        worldrunner_render_gpu::tolerance_test_support::assert_code_within(
            code,
            worldrunner_render_gpu::tolerance_test_support::encoded_steps(linear, true),
            0.0,
            &format!("{context}, channel {channel}"),
        );
    }
    assert_eq!(pixel[3], 255, "{context}, alpha");
}

fn global_light_frame(lit: bool, layer: i32, active_light: Option<bool>) -> WorldSceneContribution {
    use worldrunner_world_simulation::presentation::GlobalLight2d;
    let mut world = global_light_world(lit, layer);
    for enabled in active_light.into_iter().flat_map(|enabled| [enabled; 2]) {
        let light = world.create_object(ObjectDesc::default()).unwrap();
        world
            .add_component(
                light,
                ComponentDesc::GlobalLight2d(GlobalLight2d {
                    enabled,
                    color: [0.012_817_365, 0.053_965_125, 0.131_778_78, 1.],
                    intensity: 2.,
                    sorting_layers: vec![7],
                    ..Default::default()
                }),
            )
            .unwrap();
    }
    let textures = SpriteTextures {
        textures: std::collections::BTreeMap::from([(
            1,
            std::sync::Arc::new(SceneTexture::Texels {
                format: TexelFormat::Rgba8Unorm,
                color_space: TextureColorSpace::Linear,
                width: 1,
                height: 1,
                mips: 1,
                bytes: vec![255; 4].into_boxed_slice(),
            }),
        )]),
    };
    WorldSceneContribution::new(extract_world(&world, [16, 16]).unwrap(), &textures.textures)
        .unwrap()
}
fn global_light_world(lit: bool, layer: i32) -> World {
    use worldrunner_world_simulation::presentation::SpriteLighting;
    let mut world = World::new(WorldSettings::default()).unwrap();
    let camera = world
        .create_object(ObjectDesc {
            local_transform: LocalTransform {
                translation: Vec3::new(0., 0., -10.),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
    world
        .add_component(
            camera,
            ComponentDesc::Camera(Camera {
                half_height: 2.,
                ..Default::default()
            }),
        )
        .unwrap();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            object,
            ComponentDesc::Sprite(SpriteRenderer {
                lighting: if lit {
                    SpriteLighting::Global
                } else {
                    SpriteLighting::Unlit
                },
                sorting_layer: layer,
                sprite: Some(Sprite {
                    identity: 0,
                    texture: 1,
                    rect: [0., 0., 1., 1.],
                    pivot: [0.5; 2],
                    pixels_per_unit: 0.5,
                    texture_size: [1, 1],
                    placement: SpritePlacement::FullRect,
                }),
                ..Default::default()
            }),
        )
        .unwrap();
    world
}

fn sampling_frame(
    sampler: Option<worldrunner_render_plan::TextureSampler>,
    u: f32,
) -> WorldSceneContribution {
    let world = global_light_world(false, 0);
    let texture = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 2,
        height: 1,
        mips: 1,
        bytes: vec![0, 0, 0, 255, 255, 255, 255, 255].into_boxed_slice(),
    };
    let texture = sampler.map_or_else(|| texture.clone(), |s| texture.clone().with_sampler(s));
    let textures = SpriteTextures {
        textures: std::collections::BTreeMap::from([(1, std::sync::Arc::new(texture))]),
    };
    let mut frame =
        WorldSceneContribution::new(extract_world(&world, [16, 16]).unwrap(), &textures.textures)
            .unwrap();
    // Constant UVs and full pixel coverage make results independent of MSAA sample locations.
    frame.quads[0].uv_rect = [u, 0.5, u, 0.5];
    frame.quads[0].corners = Some([[-3., 0., -3.], [3., 0., -3.], [3., 0., 3.], [-3., 0., 3.]]);
    frame
}
/// Cases of (sampler, u, expected linear value). The 2x1 texture holds 0 and 1. Linear filtering
/// at u = 0.375 weights the texels by (0.75, 0.25): the weight is a dyadic fraction of two bits,
/// exact in any fixed-point filter weight of four bits or more (the Vulkan minimum), so the
/// filtered value is exactly 0.25 and encodes to code 137. Point sampling at u = 0.375, 1.25
/// and 1.75 lies far from a texel boundary and selects a whole texel.
fn sampling_cases() -> [(Option<worldrunner_render_plan::TextureSampler>, f32, f64); 7] {
    use worldrunner_render_plan::{TextureFilter as F, TextureSampler as S, TextureWrap as W};
    [
        (None, 0.375, 0.25),
        (Some(S::default()), 0.375, 0.25),
        (
            Some(S {
                filter: F::Point,
                ..Default::default()
            }),
            0.375,
            0.0,
        ),
        (
            Some(S {
                filter: F::Point,
                ..Default::default()
            }),
            1.25,
            0.0,
        ),
        (
            Some(S {
                filter: F::Point,
                wrap_u: W::Clamp,
                wrap_v: W::Clamp,
            }),
            1.25,
            1.0,
        ),
        (
            Some(S {
                filter: F::Point,
                wrap_u: W::Mirror,
                wrap_v: W::Mirror,
            }),
            1.25,
            1.0,
        ),
        (
            Some(S {
                filter: F::Point,
                wrap_u: W::Mirror,
                wrap_v: W::Mirror,
            }),
            1.75,
            0.0,
        ),
    ]
}
#[test]
fn per_texture_sampling_has_exact_pixels_and_default_output() {
    use worldrunner_render_plan::TextureSampler as S;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    for samples in [1, 4] {
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, samples),
        )
        .unwrap();
        let mut gpu = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
        let mut default_image = None;
        for (sampler, u, expected) in sampling_cases() {
            let frame = sampling_frame(sampler, u);
            gpu.set_dynamic_contribution(
                context.device(),
                context.submission(),
                &pipelines,
                &frame.textures,
                &frame.quads,
            )
            .unwrap();
            let image = capture(&context, &mut gpu, &pipelines, [16, 16], samples, &frame);
            assert_linear_pixel(
                &image[(8 * 16 + 8) * 4..(8 * 16 + 8) * 4 + 4],
                [expected; 3],
                &format!("samples={samples} sampler={sampler:?} u={u}"),
            );
            if sampler.is_none() {
                default_image = Some(image.clone());
            }
            if sampler == Some(S::default()) {
                assert_eq!(Some(&image), default_image.as_ref());
            }
        }
    }
}

#[test]
fn texture_samplers_are_independent_within_one_frame() {
    use worldrunner_render_plan::{TextureFilter, TextureSampler};
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    for samples in [1, 4] {
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, samples),
        )
        .unwrap();
        let mut gpu = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
        let mut frame = sampling_frame(None, 0.375);
        frame
            .textures
            .push(frame.textures[0].clone().with_sampler(TextureSampler {
                filter: TextureFilter::Point,
                ..Default::default()
            }));
        frame.quads[0].corners = Some([[-3., 0., -3.], [0., 0., -3.], [0., 0., 3.], [-3., 0., 3.]]);
        let mut point = frame.quads[0];
        point.corners = Some([[0., 0., -3.], [3., 0., -3.], [3., 0., 3.], [0., 0., 3.]]);
        point.texture = Some(1);
        frame.quads.push(point);
        gpu.set_dynamic_contribution(
            context.device(),
            context.submission(),
            &pipelines,
            &frame.textures,
            &frame.quads,
        )
        .unwrap();
        let image = capture(&context, &mut gpu, &pipelines, [16, 16], samples, &frame);
        // Left: linear filtering at u = 0.375 gives exactly 0.25 (see `sampling_cases`).
        // Right: point sampling selects the black texel.
        assert_linear_pixel(
            &image[(8 * 16 + 4) * 4..(8 * 16 + 4) * 4 + 4],
            [0.25; 3],
            &format!("samples={samples} linear half"),
        );
        assert_linear_pixel(
            &image[(8 * 16 + 12) * 4..(8 * 16 + 12) * 4 + 4],
            [0.0; 3],
            &format!("samples={samples} point half"),
        );
    }
}

#[test]
fn feature_off_pixels_and_stage_ids_remain_identical() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request(&DeviceRequest {
        features: wgpu::Features::TIMESTAMP_QUERY,
        ..DeviceRequest::default()
    }))
    .unwrap();
    for samples in [1, 4] {
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, samples),
        )
        .unwrap();
        let mut gpu = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
        let mut baseline = None;
        for (lit, active_light) in [(false, None), (true, None), (true, Some(false))] {
            let frame = global_light_frame(lit, 7, active_light);
            gpu.set_dynamic_contribution(
                context.device(),
                context.submission(),
                &pipelines,
                &frame.textures,
                &frame.quads,
            )
            .unwrap();
            let capture =
                capture_with_stages(&context, &mut gpu, &pipelines, [16, 16], samples, &frame);
            assert!(!capture.passes.is_empty());
            if let Some((image, passes)) = &baseline {
                assert_eq!(&capture.image, image);
                assert_eq!(&capture.passes, passes);
            } else {
                baseline = Some((capture.image, capture.passes));
            }
        }
    }
}

fn mip_frame(sampler: Option<worldrunner_render_plan::TextureSampler>) -> WorldSceneContribution {
    let mut frame = sampling_frame(None, 0.5);
    let mut bytes = [0, 0, 0, 255].repeat(16 * 16);
    bytes.extend([255, 255, 255, 255].repeat(8 * 8));
    let texture = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 16,
        height: 16,
        mips: 2,
        bytes: bytes.into_boxed_slice(),
    };
    frame.textures[0] =
        sampler.map_or_else(|| texture.clone(), |s| texture.clone().with_sampler(s));
    frame.quads[0].corners = Some([[-2., 0., -2.], [2., 0., -2.], [2., 0., 2.], [-2., 0., 2.]]);
    // LOD log2(1.25) ~= 0.322 blends mips, below the nearest-mip boundary at 0.5.
    frame.quads[0].uv_rect = [0., 0., 1.25, 1.25];
    frame
}
#[test]
fn authored_bilinear_selects_one_mip_and_unspecified_preserves_linear_mips() {
    use worldrunner_render_plan::TextureFilter;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    for samples in [1, 4] {
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, samples),
        )
        .unwrap();
        let mut gpu = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
        let mut baseline = None;
        for sampler in mip_cases() {
            let frame = mip_frame(sampler);
            gpu.set_dynamic_contribution(
                context.device(),
                context.submission(),
                &pipelines,
                &frame.textures,
                &frame.quads,
            )
            .unwrap();
            let image = capture(&context, &mut gpu, &pipelines, [16, 16], samples, &frame);
            let pixel = &image[(8 * 16 + 8) * 4..(8 * 16 + 8) * 4 + 4];
            if sampler.is_some_and(|s| s.filter == TextureFilter::Bilinear) {
                assert_eq!(
                    pixel,
                    &[0, 0, 0, 255],
                    "samples={samples} sampler={sampler:?}"
                );
            } else {
                // Fractional LOD precision varies by GPU; blending must stay between the mips.
                assert!(
                    pixel[..3]
                        .iter()
                        .all(|&channel| channel > 0 && channel < 255),
                    "samples={samples} sampler={sampler:?} pixel={pixel:?}"
                );
                assert_eq!(pixel, &[pixel[0], pixel[0], pixel[0], 255]);
            }
            if sampler.is_none() {
                baseline = Some(image);
            } else if sampler.is_some_and(|s| s.filter == TextureFilter::Trilinear) {
                assert_eq!(Some(&image), baseline.as_ref());
            }
        }
        assert!(baseline.is_some());
    }
}

fn mip_cases() -> [Option<worldrunner_render_plan::TextureSampler>; 3] {
    use worldrunner_render_plan::{TextureFilter as F, TextureSampler as S};
    [
        None,
        Some(S {
            filter: F::Trilinear,
            ..Default::default()
        }),
        Some(S {
            filter: F::Bilinear,
            ..Default::default()
        }),
    ]
}
