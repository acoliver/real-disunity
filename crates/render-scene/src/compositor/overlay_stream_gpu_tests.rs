//! Pixel and queue-order checks on the shared real adapter. Do not run in CPU-only checks.
use super::FrameRenderer;
use crate::{
    Viewport,
    device::GpuContext,
    draw::{PreparedScene, SceneGpu},
    dynamic::{DynamicError, gpu_work::measure},
    offscreen::OffscreenTarget,
    renderer::{ScenePipelineOptions, ScenePipelines},
    simulation::UiOverlay,
};
use glam::{UVec2, Vec2};
use std::{collections::BTreeMap, num::NonZeroU64, sync::Arc};
use worldrunner_render_gpu::submission::{PreparedFrame, SubmitError};
use worldrunner_render_plan::{RenderScene, SceneGeometry, SceneParts, SceneResources};
use worldrunner_world_simulation::graphics::MaterialId;
use worldrunner_world_simulation::ui::{
    FontBook, UiBackBuffer, UiDrawLimits, UiDrawList, UiImageOptions, UiInsets, UiLimits, UiOrder,
    UiRect, UiStreamFrame, UiStreamFrameKey, UiStreamImageId,
    presentation::{UiDraw, UiDrawKind, UiLayers, UiMaterial, UiPresentation},
};

const SIDE: u32 = 10;
const VIEWPORT: Viewport = Viewport {
    width: SIDE,
    height: SIDE,
};
const FULL: UiRect = UiRect {
    origin: Vec2::ZERO,
    size: Vec2::splat(10.),
};
const TINT: [f32; 4] = [0.49, 0.71, 0.33, 0.5];
const Y: [u8; 15] = [
    0, 75, 143, 235, 255, 56, 123, 190, 76, 100, 200, 140, 80, 22, 5,
];
const U: [u8; 6] = [27, 139, 205, 174, 230, 92];
const V: [u8; 6] = [220, 42, 137, 55, 160, 199];

pub(super) struct Fixture {
    context: GpuContext,
    fonts: FontBook,
    pipelines: ScenePipelines,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let context = GpuContext::shared_for_test().unwrap();
        let pipelines = ScenePipelines::new(
            context.device(),
            ScenePipelineOptions::new(OffscreenTarget::COLOR_FORMAT, 1),
        )
        .unwrap();
        let fonts = FontBook::new(UiLimits::default()).unwrap();
        Self {
            context,
            fonts,
            pipelines,
        }
    }

    pub(super) fn scene(&self, previous: Option<&SceneGpu>) -> SceneGpu {
        let source = RenderScene::new(SceneParts {
            resources: SceneResources::new(vec![], vec![]).unwrap(),
            geometry: SceneGeometry::new(vec![], vec![]).unwrap(),
            terrain: None,
            effects: None,
        })
        .unwrap();
        SceneGpu::upload(
            self.context.device(),
            self.context.submission(),
            PreparedScene::new(&source).unwrap(),
            &self.pipelines,
            previous,
        )
        .unwrap()
    }

    pub(super) fn install(
        &self,
        scene: &mut SceneGpu,
        overlay: &Arc<UiOverlay>,
    ) -> Result<(), DynamicError> {
        scene.set_ui_overlay(
            self.context.device(),
            self.context.submission(),
            overlay,
            &[],
        )
    }

    pub(super) fn overlay(&self, draw: impl FnOnce(&mut UiDrawList<'_>)) -> Arc<UiOverlay> {
        let mut list = UiDrawList::new(
            UVec2::splat(SIDE),
            &self.fonts,
            UiOrder::default(),
            UiDrawLimits::default(),
        )
        .unwrap();
        draw(&mut list);
        Arc::new(
            UiOverlay::from_presentation(
                &list.finish().unwrap(),
                &BTreeMap::new(),
                &UiLayers::default(),
            )
            .unwrap(),
        )
    }

    fn renderer(&self, scene: &SceneGpu) -> FrameRenderer {
        let mut renderer = FrameRenderer::hdr(
            &self.context,
            [SIDE, SIDE],
            OffscreenTarget::COLOR_FORMAT,
            1,
            worldrunner_render_post::ToneMap::Clamp,
            None,
        )
        .unwrap();
        renderer
            .prepare_scene_inputs(self.context.device(), scene)
            .unwrap();
        renderer
    }

    fn prepare(&self, renderer: &FrameRenderer) -> (OffscreenTarget, PreparedFrame) {
        let device = self.context.device();
        let target = OffscreenTarget::new(device, VIEWPORT).unwrap();
        let frame = self
            .context
            .submission()
            .prepare(device, |encoder, _| {
                renderer.encode_output(encoder, target.color_view())
            })
            .unwrap();
        (target, frame)
    }

    pub(super) fn pixels(&self, scene: &SceneGpu) -> Vec<u8> {
        let (mut target, frame) = self.prepare(&self.renderer(scene));
        frame.submit().unwrap().index().unwrap();
        self.read(&mut target)
    }

    fn read(&self, target: &mut OffscreenTarget) -> Vec<u8> {
        target.read_rgba8(&self.context).unwrap().pixels
    }
}

fn picture(id: u64, revision: u64, y: [u8; 15]) -> UiStreamFrame {
    UiStreamFrame::new(
        UiStreamFrameKey {
            id: UiStreamImageId(id),
            revision: NonZeroU64::new(revision).unwrap(),
        },
        UVec2::new(5, 3),
        [
            Arc::new(y.to_vec()),
            Arc::new(U.to_vec()),
            Arc::new(V.to_vec()),
        ],
    )
    .unwrap()
}

fn at(pixels: &[u8], [x, y]: [u32; 2]) -> [u8; 4] {
    let start = ((y * SIDE + x) * 4) as usize;
    pixels[start..start + 4].try_into().unwrap()
}

fn material_draw(material: Option<UiMaterial>, color: [f32; 4], sorting_order: i32) -> UiDraw {
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        triangle_uv: None,
        corners: [[0., 0., 0.], [10., 0., 0.], [10., 10., 0.], [0., 10., 0.]],
        uv_rect: [0., 0., 1., 1.],
        color,
        desaturation: 0.,
        gamma: 1.,
        extra_uv: Default::default(),
        distance_field: None,
        corner_colors: None,
        texture: None,
        material,
        sorting_layer: 0,
        sorting_order,
        hierarchy_order: 0,
        pop_of: None,
        clip_rect: [0, 0, 10, 10],
    }
}

fn layer_scene(fixture: &Fixture, atlas: &wgpu::Texture) -> SceneGpu {
    let material = UiMaterial {
        id: MaterialId::from_bits(1),
        generation: 1,
    };
    let presentation = UiPresentation {
        draws: vec![
            material_draw(None, [0.25, 0.25, 0.25, 1.], 0),
            material_draw(Some(material), [1.; 4], 1),
        ],
        ..UiPresentation::default()
    };
    let layers = presentation.layers([SIDE, SIDE], SIDE);
    let overlay =
        Arc::new(UiOverlay::from_presentation(&presentation, &BTreeMap::new(), &layers).unwrap());
    let mut scene = fixture.scene(None);
    fixture.install(&mut scene, &overlay).unwrap();
    scene
        .bind_ui_layers(
            fixture.context.device(),
            fixture.context.submission(),
            Some(atlas),
        )
        .unwrap();
    scene
}

fn additive_atlas(fixture: &Fixture, rgba: [u8; 4]) -> wgpu::Texture {
    let device = fixture.context.device();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("premultiplied UI layer test atlas"),
        size: wgpu::Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let bytes: Vec<_> = (0..SIDE * SIDE).flat_map(|_| rgba).collect();
    fixture.context.submission().write_texture(
        texture.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SIDE * 4),
            rows_per_image: Some(SIDE),
        },
        texture.size(),
    );
    texture
}

#[test]
fn additive_layer_light_survives_alpha_blending() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    let atlas = additive_atlas(&fixture, [112, 33, 3, 10]);
    let scene = layer_scene(&fixture, &atlas);
    let pixel = at(&fixture.pixels(&scene), [5, 5]);
    let expected = layer_blend([112, 33, 3, 10]);
    close(pixel, expected);
}

#[test]
fn faint_additive_layer_light_survives_alpha_blending() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    let atlas = additive_atlas(&fixture, [90, 27, 3, 8]);
    let scene = layer_scene(&fixture, &atlas);
    let pixel = at(&fixture.pixels(&scene), [5, 5]);
    let expected = layer_blend([90, 27, 3, 8]);
    close(pixel, expected);
}

fn bilinear(plane: &[u8], [width, height]: [u32; 2], [u, v]: [f64; 2]) -> f64 {
    let x = (u * f64::from(width) - 0.5).clamp(0., f64::from(width - 1));
    let y = (v * f64::from(height) - 0.5).clamp(0., f64::from(height - 1));
    let mut sum = 0.;
    for row in 0..height {
        for column in 0..width {
            let wx = (1. - (x - f64::from(column)).abs()).max(0.);
            let wy = (1. - (y - f64::from(row)).abs()).max(0.);
            sum += f64::from(plane[(row * width + column) as usize]) * wx * wy;
        }
    }
    sum / 255.
}

#[test]
fn ordinary_partial_alpha_layer_blends_over_the_background() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    let texel = [64, 32, 16, 128];
    let atlas = additive_atlas(&fixture, texel);
    let scene = layer_scene(&fixture, &atlas);
    close(at(&fixture.pixels(&scene), [5, 5]), layer_blend(texel));
}

/// The game's shader applies a draw's tint before the layer is stored, so a faded draw reaches the
/// overlay as a texel with less light and less coverage.
#[test]
fn faded_additive_layer_scales_light_and_coverage() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    let texel = [56, 17, 2, 5];
    let atlas = additive_atlas(&fixture, texel);
    let scene = layer_scene(&fixture, &atlas);
    close(at(&fixture.pixels(&scene), [5, 5]), layer_blend(texel));
}

/// A layer texel, already multiplied by its alpha, over the opaque background of `layer_scene`.
fn layer_blend(texel: [u8; 4]) -> [f64; 4] {
    let alpha = f64::from(texel[3]) / 255.;
    std::array::from_fn(|channel| {
        if channel == 3 {
            255.
        } else {
            let light = f64::from(texel[channel]) / 255.;
            encode_srgb(light + decode_srgb(0.25) * (1. - alpha))
        }
    })
}

fn decode_srgb(x: f64) -> f64 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn encode_srgb(x: f64) -> f64 {
    let x = x.clamp(0., 1.);
    let srgb = if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    };
    (255. * srgb).round()
}

fn reference(
    frame: &UiStreamFrame,
    pixel: [u32; 2],
    gamma: f64,
    desaturation: f64,
    tint: [f32; 4],
    under: [u8; 4],
) -> [f64; 4] {
    let uv = pixel.map(|p| (f64::from(p) + 0.5) / f64::from(SIDE));
    let [luma, cb, cr] = std::array::from_fn(|i| {
        bilinear(&frame.planes()[i], if i == 0 { [5, 3] } else { [3, 2] }, uv)
    });
    let cb = cb - 0.5;
    let cr = cr - 0.5;
    let linear = [
        luma + 1.402 * cr,
        luma - 0.714 * cr - 0.344 * cb,
        luma + 1.772 * cb,
    ]
    .map(|x| x.clamp(0., 1.).powf(gamma));
    let gray = linear
        .into_iter()
        .zip([0.2126, 0.7152, 0.0722])
        .map(|(x, weight)| x * weight)
        .sum::<f64>();
    let alpha = f64::from(tint[3]);
    std::array::from_fn(|i| {
        if i == 3 {
            (alpha * 255. + (1. - alpha) * f64::from(under[3])).round()
        } else {
            let color = (linear[i] * (1. - desaturation) + gray * desaturation)
                * decode_srgb(f64::from(tint[i]));
            encode_srgb(color * alpha + decode_srgb(f64::from(under[i]) / 255.) * (1. - alpha))
        }
    })
}

fn close(actual: [u8; 4], expected: [f64; 4]) {
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, b)| (f64::from(a) - b).abs() <= 2.),
        "{actual:?} vs {expected:?}"
    );
}

#[test]
fn odd_i420_matches_bt601_gamma_first_tint_blend_and_clip() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    let frame = picture(8, 1, Y);
    let bg = [0., 0., 1., 1.];
    let front = UiRect::new(4., 3., 1., 1.);
    let stills = fixture.overlay(|list| {
        list.solid_rect(FULL, bg).unwrap();
        list.solid_rect(front, [0., 1., 0., 1.]).unwrap();
    });
    let mut scene = fixture.scene(None);
    fixture.install(&mut scene, &stills).unwrap();
    let control = fixture.pixels(&scene);
    for (gamma, desaturation, tint) in [(1., 0., [1.; 4]), (1.7, 0.4, TINT)] {
        let overlay = fixture.overlay(|list| {
            list.solid_rect(FULL, bg).unwrap();
            list.push_clip(UiRect::new(1., 0., 8., 10.)).unwrap();
            list.image(
                &frame,
                FULL,
                UiImageOptions {
                    gamma,
                    desaturation,
                    colors: [tint; 4],
                    ..UiImageOptions::default()
                },
            )
            .unwrap();
            list.pop_clip().unwrap();
            list.solid_rect(front, [0., 1., 0., 1.]).unwrap();
        });
        fixture.install(&mut scene, &overlay).unwrap();
        let pixels = fixture.pixels(&scene);
        for point in [[1, 0], [3, 1], [5, 4], [7, 7], [8, 9]] {
            close(
                at(&pixels, point),
                reference(
                    &frame,
                    point,
                    f64::from(gamma),
                    f64::from(desaturation),
                    tint,
                    at(&control, point),
                ),
            );
        }
        for point in [[0, 0], [9, 9], [4, 3]] {
            assert_eq!(at(&pixels, point), at(&control, point), "{point:?}");
        }
    }
}

#[test]
fn queued_capture_keeps_old_picture_and_shared_scene_uses_one_spare() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    let a = picture(8, 1, Y);
    let b = picture(8, 2, [200; 15]);
    let c = picture(8, 3, [125; 15]);
    let payload = |snapshot: &UiStreamFrame| {
        fixture.overlay(|list| {
            list.image(snapshot, FULL, UiImageOptions::default())
                .unwrap();
        })
    };
    let mut scene = fixture.scene(None);
    fixture.install(&mut scene, &payload(&a)).unwrap();
    let (mut old, pending) = fixture.prepare(&fixture.renderer(&scene));
    assert!(matches!(
        fixture.install(&mut scene, &payload(&b)),
        Err(DynamicError::Submission(SubmitError::Busy(_)))
    ));
    pending.submit().unwrap().index().unwrap();
    fixture.install(&mut scene, &payload(&b)).unwrap();
    let point = [5, 4];
    close(
        at(&fixture.read(&mut old), point),
        reference(&a, point, 1., 0., [1.; 4], [0; 4]),
    );
    let live = fixture.pixels(&scene);
    close(
        at(&live, point),
        reference(&b, point, 1., 0., [1.; 4], [0; 4]),
    );
    let work = measure(|| fixture.install(&mut scene, &payload(&b)).unwrap());
    assert_eq!([work.plane_allocations, work.plane_writes], [0, 0]);
    assert_eq!(fixture.pixels(&scene), live);
    let shared = fixture.scene(Some(&scene));
    let work = measure(|| fixture.install(&mut scene, &payload(&c)).unwrap());
    assert_eq!([work.plane_allocations, work.plane_writes], [3, 3]);
    let pinned = fixture.renderer(&scene);
    let work = measure(|| {
        assert!(matches!(
            fixture.install(&mut scene, &payload(&a)),
            Err(DynamicError::StreamImagesBusy)
        ));
    });
    assert_eq!([work.plane_allocations, work.plane_writes], [0, 0]);
    drop(pinned);
    assert_eq!(fixture.pixels(&shared), live);
    close(
        at(&fixture.pixels(&scene), point),
        reference(&c, point, 1., 0., [1.; 4], [0; 4]),
    );
}

#[test]
fn back_buffer_blur_reads_earlier_video_and_keeps_later_video_above_it() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    // Neutral-chroma streams make the earlier uniform image an exact reference for the blur.
    let base = solid_video(8, 85);
    let top = solid_video(9, 216);
    let blur = UiBackBuffer {
        source: FULL,
        radius_px: 10.,
        tint: [0.25, 1., 1., 0.5],
        scale: Vec2::ONE,
        insets: UiInsets::default(),
        desaturation: 0.,
        gamma: 1.,
    };
    let later = UiRect::new(2., 3., 2., 2.);
    let overlay = fixture.overlay(|list| {
        list.solid_rect(FULL, [1., 0., 0., 1.]).unwrap();
        list.image(&base, FULL, UiImageOptions::default()).unwrap();
        list.solid_rect(UiRect::new(0., 0., 1., 1.), [1., 0., 0., 1.])
            .unwrap();
        list.back_buffer_rect(FULL, None, blur).unwrap();
        list.image(&top, later, UiImageOptions::default()).unwrap();
    });
    let mut scene = fixture.scene(None);
    fixture.install(&mut scene, &overlay).unwrap();
    let pixels = fixture.pixels(&scene);
    let mut expected = reference(&base, [8, 8], 1., 0., [1.; 4], [0; 4]);
    for (channel, tint) in [0.25, 1., 1.].into_iter().enumerate() {
        let factor = 0.5 + 0.5 * tint;
        expected[channel] = encode_srgb(decode_srgb(expected[channel] / 255.) * factor);
    }
    close(at(&pixels, [8, 8]), expected);
    close(
        at(&pixels, [2, 3]),
        reference(&top, [2, 3], 1., 0., [1.; 4], [0; 4]),
    );
}

fn solid_video(id: u64, luma: u8) -> UiStreamFrame {
    UiStreamFrame::new(
        UiStreamFrameKey {
            id: UiStreamImageId(id),
            revision: NonZeroU64::MIN,
        },
        UVec2::new(5, 3),
        [
            Arc::new(vec![luma; 15]),
            Arc::new(vec![128; 6]),
            Arc::new(vec![128; 6]),
        ],
    )
    .unwrap()
}
