//! The overlay draws render textures the host owns. Each test makes a small texture on the shared
//! device, offers it as a `UiTarget` and reads the pixels the overlay pass writes.
use super::FrameRenderer;
use crate::renderer::ScenePipelineOptions;
use crate::{
    Viewport,
    device::GpuContext,
    draw::SceneGpu,
    offscreen::OffscreenTarget,
    renderer::ScenePipelines,
    simulation::{UiOverlay, UiTarget},
};
use std::collections::BTreeMap;
use worldrunner_render_plan::{
    SceneTexture, TexelFormat, TextureColorSpace, TextureFilter, TextureSampler, TextureWrap,
};
use worldrunner_world_simulation::graphics::RenderTextureId;
use worldrunner_world_simulation::ui::UiTexture;
use worldrunner_world_simulation::ui::presentation::{UiDraw, UiDrawKind, UiPresentation};

const SIDE: u32 = 4;
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [0; 4];

fn id() -> RenderTextureId {
    RenderTextureId::from_bits(5)
}

fn sampler() -> TextureSampler {
    TextureSampler {
        filter: TextureFilter::Point,
        wrap_u: TextureWrap::Clamp,
        wrap_v: TextureWrap::Clamp,
    }
}

/// A one texel wide texture of `texels`, row 0 first in memory, as a camera's target is made.
fn host_texture(
    context: &GpuContext,
    format: wgpu::TextureFormat,
    texels: &[[u8; 4]],
) -> wgpu::Texture {
    worldrunner_render_gpu::test_support::create_texture_with_data(
        context.device(),
        context.submission(),
        &wgpu::TextureDescriptor {
            label: Some("host render texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: u32::try_from(texels.len()).unwrap(),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &texels.concat(),
    )
}

fn draw(texture: UiTexture) -> UiDraw {
    draw_with_color(texture, [1.; 4], None)
}

fn draw_with_color(
    texture: UiTexture,
    color: [f32; 4],
    corner_colors: Option<[[f32; 4]; 4]>,
) -> UiDraw {
    let side = f32::from(u16::try_from(SIDE).unwrap());
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        triangle_uv: None,
        corners: [
            [0., 0., 0.],
            [side, 0., 0.],
            [side, side, 0.],
            [0., side, 0.],
        ],
        uv_rect: [0., 0., 1., 1.],
        color,
        desaturation: 0.,
        gamma: 1.0,
        corner_colors,
        extra_uv: Default::default(),
        distance_field: None,
        texture: Some(texture),
        material: None,
        sorting_layer: 0,
        sorting_order: 0,
        hierarchy_order: 0,
        pop_of: None,
        clip_rect: [0, 0, SIDE, SIDE],
    }
}

fn overlay(
    texture: UiTexture,
    textures: &BTreeMap<u64, std::sync::Arc<SceneTexture>>,
) -> std::sync::Arc<UiOverlay> {
    let presentation = UiPresentation {
        draws: vec![draw(texture)],
        ..UiPresentation::default()
    };
    let layers = worldrunner_world_simulation::ui::presentation::UiLayers::default();
    std::sync::Arc::new(UiOverlay::from_presentation(&presentation, textures, &layers).unwrap())
}

fn overlay_draw(
    draw: UiDraw,
    textures: &BTreeMap<u64, std::sync::Arc<SceneTexture>>,
) -> std::sync::Arc<UiOverlay> {
    let presentation = UiPresentation {
        draws: vec![draw],
        ..UiPresentation::default()
    };
    let layers = worldrunner_world_simulation::ui::presentation::UiLayers::default();
    std::sync::Arc::new(UiOverlay::from_presentation(&presentation, textures, &layers).unwrap())
}

/// The pixels, top row first, that the overlay pass writes over a cleared target when the overlay
/// is staged once for each offer of `offers`; the last staging is the one drawn.
fn shown(
    context: &GpuContext,
    overlay: &std::sync::Arc<UiOverlay>,
    offers: &[&[UiTarget]],
) -> Vec<[u8; 4]> {
    let mut scene = empty_overlay_scene(context);
    for targets in offers {
        scene
            .set_ui_overlay(context.device(), context.submission(), overlay, targets)
            .unwrap();
    }
    overlay_pixels(context, &scene, None)
}

fn empty_overlay_scene(context: &GpuContext) -> SceneGpu {
    let device = context.device();
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    SceneGpu::empty(device, context.submission(), &pipelines).unwrap()
}

fn overlay_pixels(
    context: &GpuContext,
    scene: &SceneGpu,
    reference: Option<&OffscreenTarget>,
) -> Vec<[u8; 4]> {
    let device = context.device();
    let mut renderer = FrameRenderer::hdr(
        context,
        [SIDE, SIDE],
        OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Clamp,
        None,
    )
    .unwrap();
    renderer.prepare_scene_inputs(device, scene).unwrap();
    renderer.overlay.prepare_depth(device, None, &frame());
    let target = OffscreenTarget::new(
        device,
        Viewport {
            width: SIDE,
            height: SIDE,
        },
    )
    .unwrap();
    if reference.is_some() {
        super::overlay::pass_counts::watch_output(target.color_view());
    }
    let encode = |encoder: &mut wgpu::CommandEncoder,
                  _: &mut worldrunner_render_gpu::submission::Publications| {
        renderer.encode_output(encoder, target.color_view())?;
        if let Some(reference) = reference {
            let backdrop = renderer
                .overlay
                .back_buffer_view()
                .expect("prepared blur frame");
            wgpu::util::TextureBlitter::new(device, OffscreenTarget::COLOR_FORMAT).copy(
                device,
                encoder,
                backdrop,
                reference.color_view(),
            );
        }
        Ok::<_, worldrunner_render_post::PostError>(())
    };
    context
        .submission()
        .prepare(device, encode)
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    target_pixels(context, target)
}

fn target_pixels(context: &GpuContext, mut target: OffscreenTarget) -> Vec<[u8; 4]> {
    target
        .read_rgba8(context)
        .unwrap()
        .pixels
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect()
}

fn frame() -> crate::frame::FrameUniform {
    let view = crate::SceneView::new(
        crate::CameraPose {
            eye_millimeters: [0, -5_000, 0],
            target_millimeters: [0; 3],
        },
        worldrunner_render_plan::SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        Viewport {
            width: SIDE,
            height: SIDE,
        },
    )
    .unwrap();
    crate::frame::FrameUniform::unlit(&view)
}

fn at(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * SIDE + x) as usize]
}

#[test]
fn ui_image_gamma_applies_before_srgb_target_encoding() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let value = 128_u8;
    let texture = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![value, value, value, 255].into(),
    }
    .with_sampler(sampler());
    let textures = BTreeMap::from([(44, std::sync::Arc::new(texture))]);
    for (gamma, expected_linear) in [
        (1.0, f32::from(value) / 255.0),
        (1.7, (f32::from(value) / 255.0).powf(1.7)),
    ] {
        let mut draw = draw(UiTexture::Image(44));
        draw.gamma = gamma;
        let pixels = shown(&context, &overlay_draw(draw, &textures), &[&[]]);
        let encoded = if expected_linear <= 0.003_130_8 {
            expected_linear * 12.92
        } else {
            1.055 * expected_linear.powf(1.0 / 2.4) - 0.055
        };
        let expected = encoded * 255.0;
        let actual = f32::from(at(&pixels, 1, 1)[0]);
        assert!(
            (actual - expected).abs() <= 1.0,
            "gamma {gamma}: expected encoded {expected}, got {:?}",
            at(&pixels, 1, 1)
        );
    }
}

#[test]
fn an_overlay_quad_shows_a_bound_render_texture_with_its_bottom_row_at_the_bottom() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    // Memory row 0 is the bottom row of a render texture: red below, blue above.
    let texture = host_texture(&context, wgpu::TextureFormat::Rgba8Unorm, &[RED, BLUE]);
    let target = UiTarget::new(id(), Some(texture), sampler()).unwrap();
    let pixels = shown(
        &context,
        &overlay(UiTexture::Target(id()), &BTreeMap::new()),
        &[&[target]],
    );
    assert_eq!(
        at(&pixels, 1, 0),
        BLUE,
        "the top of the screen shows the top row"
    );
    assert_eq!(
        at(&pixels, 1, SIDE - 1),
        RED,
        "the bottom shows the bottom row"
    );
}

#[test]
fn an_unbound_slot_draws_the_transparent_texel() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let unwritten = UiTarget::new(id(), None, sampler()).unwrap();
    for offered in [vec![], vec![unwritten]] {
        let pixels = shown(
            &context,
            &overlay(UiTexture::Target(id()), &BTreeMap::new()),
            &[&offered],
        );
        assert!(pixels.iter().all(|p| *p == CLEAR), "{pixels:?}");
    }
}

#[test]
fn a_rebound_texture_replaces_the_old_one() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let red = host_texture(&context, wgpu::TextureFormat::Rgba8Unorm, &[RED]);
    let blue = host_texture(&context, wgpu::TextureFormat::Rgba8Unorm, &[BLUE]);
    let first = UiTarget::new(id(), Some(red), sampler()).unwrap();
    let second = UiTarget::new(id(), Some(blue), sampler()).unwrap();
    let pixels = shown(
        &context,
        &overlay(UiTexture::Target(id()), &BTreeMap::new()),
        &[&[first], &[second]],
    );
    assert_eq!(at(&pixels, 2, 2), BLUE);
}

fn stored(
    color_space: TextureColorSpace,
    texel: [u8; 4],
) -> BTreeMap<u64, std::sync::Arc<SceneTexture>> {
    BTreeMap::from([(
        1 << 40,
        std::sync::Arc::new(
            SceneTexture::Texels {
                format: TexelFormat::Rgba8Unorm,
                color_space,
                width: 1,
                height: 1,
                mips: 1,
                bytes: texel.to_vec().into(),
            }
            .with_sampler(sampler()),
        ),
    )])
}

#[test]
fn overlay_republish_pixels_match_a_fresh_install() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let image = UiTexture::Image(1 << 40);
    let first = overlay(image, &stored(TextureColorSpace::Linear, RED));
    let second = overlay(image, &stored(TextureColorSpace::Linear, BLUE));
    let mut second = (*second).clone();
    let corners = second.quads[0].corners.as_mut().unwrap();
    corners[1][0] = 2.;
    corners[2][0] = 2.;
    let second = std::sync::Arc::new(second);
    let mut scene = empty_overlay_scene(&context);
    scene
        .set_ui_overlay(context.device(), context.submission(), &first, &[])
        .unwrap();
    assert_eq!(at(&overlay_pixels(&context, &scene, None), 3, 1), RED);
    scene
        .set_ui_overlay(context.device(), context.submission(), &second, &[])
        .unwrap();
    let republished = overlay_pixels(&context, &scene, None);
    assert_eq!(at(&republished, 0, 1), BLUE);
    assert_eq!(at(&republished, 3, 1), CLEAR);
    assert_eq!(republished, shown(&context, &second, &[&[]]));
}

fn target_matches_stored(format: wgpu::TextureFormat, color_space: TextureColorSpace) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let texel = [128, 64, 200, 255];
    let texture = host_texture(&context, format, &[texel]);
    let target = UiTarget::new(id(), Some(texture), sampler()).unwrap();
    let from_target = shown(
        &context,
        &overlay(UiTexture::Target(id()), &BTreeMap::new()),
        &[&[target]],
    );
    let from_stored = shown(
        &context,
        &overlay(UiTexture::Image(1 << 40), &stored(color_space, texel)),
        &[&[]],
    );
    assert_eq!(at(&from_target, 1, 1), at(&from_stored, 1, 1), "{format:?}");
}

#[test]
fn an_srgb_target_matches_the_same_texel_stored_as_srgb() {
    target_matches_stored(wgpu::TextureFormat::Rgba8UnormSrgb, TextureColorSpace::Srgb);
}

#[test]
fn a_linear_target_matches_the_same_texel_stored_as_linear() {
    target_matches_stored(wgpu::TextureFormat::Rgba8Unorm, TextureColorSpace::Linear);
}

#[test]
fn srgba_vertex_tint_and_corner_colours_are_decoded_before_overlay_blending() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let white = stored(TextureColorSpace::Linear, [255; 4]);
    let tint = [24.0 / 255.0, 16.0 / 255.0, 14.0 / 255.0, 1.0];
    let pixels = shown(
        &context,
        &overlay_draw(
            draw_with_color(UiTexture::Image(1 << 40), tint, None),
            &white,
        ),
        &[&[]],
    );
    let actual = at(&pixels, 1, 1);
    for (channel, expected) in actual[..3].iter().zip([24, 16, 14]) {
        assert!(channel.abs_diff(expected) <= 1, "{actual:?}");
    }
    assert_eq!(actual[3], 255);
    let half_alpha = [24.0 / 255.0, 16.0 / 255.0, 14.0 / 255.0, 0.5];
    let pixels = shown(
        &context,
        &overlay_draw(
            draw_with_color(UiTexture::Image(1 << 40), half_alpha, None),
            &white,
        ),
        &[&[]],
    );
    assert_eq!(at(&pixels, 1, 1)[3], 128);

    let white_tint = [1.0; 4];
    let corners = [tint; 4];
    let pixels = shown(
        &context,
        &overlay_draw(
            draw_with_color(UiTexture::Image(1 << 40), white_tint, Some(corners)),
            &white,
        ),
        &[&[]],
    );
    let actual = at(&pixels, 0, SIDE - 1);
    for (channel, expected) in actual[..3].iter().zip([24, 16, 14]) {
        assert!(channel.abs_diff(expected) <= 1, "{actual:?}");
    }
}

#[test]
fn a_stored_image_shows_its_first_row_at_the_top() {
    // The control for the orientation test above: the readback is top row first, and a stored
    // texture, whose first row is its top, is not turned over.
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let image = BTreeMap::from([(
        1 << 40,
        std::sync::Arc::new(
            SceneTexture::Texels {
                format: TexelFormat::Rgba8Unorm,
                color_space: TextureColorSpace::Linear,
                width: 1,
                height: 2,
                mips: 1,
                bytes: [RED, BLUE].concat().into(),
            }
            .with_sampler(sampler()),
        ),
    )]);
    let pixels = shown(
        &context,
        &overlay(UiTexture::Image(1 << 40), &image),
        &[&[]],
    );
    assert_eq!(at(&pixels, 1, 0), RED);
    assert_eq!(at(&pixels, 1, SIDE - 1), BLUE);
}

#[test]
fn back_buffer_blur_captures_earlier_ui_and_resumes_painter_order() {
    use glam::{UVec2, Vec2};
    use worldrunner_world_simulation::ui::presentation::UiLayers;
    use worldrunner_world_simulation::ui::{
        FontBook, UiBackBuffer, UiDrawLimits, UiDrawList, UiInsets, UiLimits, UiOrder, UiRect,
    };

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let mut list = UiDrawList::new(
        UVec2::splat(SIDE),
        &fonts,
        UiOrder::default(),
        UiDrawLimits::default(),
    )
    .unwrap();
    let full = UiRect {
        origin: Vec2::ZERO,
        size: UVec2::splat(SIDE).as_vec2(),
    };
    let blur = UiBackBuffer {
        source: UiRect::new(0., 0., 1., 1.),
        radius_px: 10.,
        tint: [0.215_860_5, 1., 1., 1.], // sRGB 128 in linear space
        scale: Vec2::ONE,
        insets: UiInsets::default(),
        desaturation: 0.,
        gamma: 1.0,
    };
    list.solid_rect(full, [1., 0., 0., 1.]).unwrap();
    list.back_buffer_rect(full, None, blur).unwrap();
    list.back_buffer_rect(full, None, blur).unwrap();
    list.solid_rect(UiRect::new(0., 0., 1., 1.), [0., 1., 0., 1.])
        .unwrap();
    let overlay = UiOverlay::from_presentation(
        &list.finish().unwrap(),
        &BTreeMap::new(),
        &UiLayers::default(),
    )
    .unwrap();
    super::overlay::pass_counts::take();
    let mut scene = empty_overlay_scene(&context);
    scene
        .set_ui_overlay(
            context.device(),
            context.submission(),
            &std::sync::Arc::new(overlay),
            &[],
        )
        .unwrap();
    let reference = OffscreenTarget::new(
        context.device(),
        Viewport {
            width: SIDE,
            height: SIDE,
        },
    )
    .unwrap();
    let pixels = overlay_pixels(&context, &scene, Some(&reference));
    let present = super::overlay::pass_counts::take_present();
    assert_eq!(
        pixels,
        target_pixels(&context, reference),
        "TextureBlitter reference"
    );
    assert_eq!(
        present,
        Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            store: wgpu::StoreOp::Store,
        }),
        "the first write to the output must initialize it in the present pass"
    );
    let counts = super::overlay::pass_counts::take();
    println!("overlay/blur/filter passes: {counts:?}");
    assert_eq!(at(&pixels, 0, 0), [0, 255, 0, 255]);
    let pixel = at(&pixels, 1, 1);
    assert!(pixel[0].abs_diff(61) <= 1, "{pixel:?}");
    assert_eq!(pixel[1..], [0, 0, 255]);
    assert_eq!(
        counts,
        [3, 2, 6],
        "overlay passes, blur runs, filter passes"
    );
}

#[test]
fn back_buffer_blur_reuses_capture_when_no_draw_lands() {
    assert_blur_passes(false, RED, [2, 1, 3]);
}

#[test]
fn back_buffer_blur_recaptures_after_a_draw_between_panels() {
    assert_blur_passes(true, [0, 255, 0, 255], [3, 2, 6]);
}

fn assert_blur_passes(draw_between: bool, background: [u8; 4], expected_counts: [usize; 3]) {
    use glam::{UVec2, Vec2};
    use worldrunner_world_simulation::ui::presentation::UiLayers;
    use worldrunner_world_simulation::ui::{
        FontBook, UiBackBuffer, UiDrawLimits, UiDrawList, UiInsets, UiLimits, UiOrder, UiRect,
    };

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let mut list = UiDrawList::new(
        UVec2::splat(SIDE),
        &fonts,
        UiOrder::default(),
        UiDrawLimits::default(),
    )
    .unwrap();
    let full = UiRect {
        origin: Vec2::ZERO,
        size: UVec2::splat(SIDE).as_vec2(),
    };
    let blur = UiBackBuffer {
        source: UiRect::new(0., 0., 1., 1.),
        radius_px: 10.,
        tint: [1.; 4],
        scale: Vec2::ONE,
        insets: UiInsets::default(),
        desaturation: 0.,
        gamma: 1.0,
    };
    list.solid_rect(full, [1., 0., 1., 1.]).unwrap();
    list.back_buffer_rect(full, None, blur).unwrap();
    if draw_between {
        list.solid_rect(full, [0., 1., 1., 1.]).unwrap();
    }
    list.back_buffer_rect(
        full,
        None,
        UiBackBuffer {
            tint: [1., 1., 0., 1.],
            ..blur
        },
    )
    .unwrap();
    list.solid_rect(UiRect::new(0., 0., 1., 1.), [0., 0., 1., 1.])
        .unwrap();
    let mut presentation = list.finish().unwrap();
    // Keep the first capture request in the draw list, but its composite cannot write.
    presentation.draws[1].clip_rect = [SIDE, 0, SIDE, SIDE];
    let overlay =
        UiOverlay::from_presentation(&presentation, &BTreeMap::new(), &UiLayers::default())
            .unwrap();
    super::overlay::pass_counts::take();
    let pixels = shown(&context, &std::sync::Arc::new(overlay), &[&[]]);
    let counts = super::overlay::pass_counts::take();
    println!("overlay/blur/filter passes: {counts:?}");
    let mut expected = vec![background; usize::try_from(SIDE * SIDE).unwrap()];
    expected[0] = BLUE;
    assert_eq!(pixels, expected);
    assert_eq!(
        counts, expected_counts,
        "overlay passes, blur runs, filter passes"
    );
}

#[test]
fn a_bound_render_texture_is_counted_by_its_host_alone() {
    use worldrunner_render_gpu::census::ResourceClass;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let census = context.submission().census().clone();
    let texture = host_texture(&context, wgpu::TextureFormat::Rgba8Unorm, &[RED; 64]);
    let target = UiTarget::new(id(), Some(texture), sampler()).unwrap();
    let overlay = overlay(UiTexture::Target(id()), &BTreeMap::new());
    let counted = |targets: &[UiTarget]| {
        let mut scene = empty_overlay_scene(&context);
        let before = census.snapshot().get(ResourceClass::Texture);
        scene
            .set_ui_overlay(context.device(), context.submission(), &overlay, targets)
            .unwrap();
        census.snapshot().get(ResourceClass::Texture) - before
    };
    let unbound = counted(&[]);
    let bound = counted(&[target]);
    assert!(
        bound <= unbound,
        "the overlay counts {bound} bytes with the host's texture and {unbound} without it"
    );
}
