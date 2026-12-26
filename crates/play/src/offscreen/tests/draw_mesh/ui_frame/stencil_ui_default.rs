//! Masks on `UI/Default` without a source: the engine's built-in program writes and tests the
//! stencil in the scratch target and looks as the native overlay does.

use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_disunity_runtime::{
    MeshChannels, PlayerTexture, TextureDimension, TextureSampler as StoredSampler,
};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_plan::{SceneCamera, SceneTexture, TextureSampler};
use worldrunner_render_scene::device::GpuContext;
use worldrunner_render_scene::draw::SceneGpu;
use worldrunner_render_scene::frame::FrameUniform;
use worldrunner_render_scene::offscreen::OffscreenTarget;
use worldrunner_render_scene::renderer::{ScenePipelineOptions, ScenePipelines};
use worldrunner_render_scene::simulation::{UiOverlay, UiTarget};
use worldrunner_render_scene::{CameraPose, SceneView, Viewport};
use worldrunner_world_simulation::graphics::{
    MaterialEdit, PropertyValue, RenderTextureId, TargetRef, WorldRenderTexture, WorldSampler,
    WorldShader, dimension,
};
use worldrunner_world_simulation::ui::presentation::UiLayers;
use worldrunner_world_simulation::{ComponentDesc, ObjectDesc, ObjectHandle};

use super::super::super::super::gpu::on_device;
use super::super::{
    BLUE, Canvas, CanvasMode, CanvasRenderer, FontBook, GREEN, MaterialId, OffscreenWork, RED,
    RectTransform, SIDE, TextureRef, UiExtraUv, UiGeometry, UiLimits, UiPresentation, UiTexture,
    UiVertex, World, ZERO, draw, extract_ui, frame_snapshot, material, plan, quad, stored,
    ui_element, world,
};
use super::{screen_pixel, stencil_material};
use crate::offscreen::adapter::OffscreenAdapter;
use crate::offscreen::assets::{AssetError, Assets};
use crate::offscreen::compute::ComputeAdapter;
use crate::offscreen::flush::OffscreenHost;
use crate::offscreen::frame::{FrameWork, Settings};
use crate::offscreen::kernels::PlayerKernels;
use crate::offscreen::shaders::ShaderLoader;
use crate::player_textures::{FIRST_PLAYER_TEXTURE, PlayerTextures};
use crate::player_ui::PlayerUi;

const YELLOW: [u8; 4] = [255, 255, 0, 255];
const MAGENTA: [f32; 4] = [1., 0., 1., 1.];
const CYAN: [f32; 4] = [0., 1., 1., 1.];
const BLACK: [f32; 4] = [0., 0., 0., 1.];

/// Properties of a mask that writes 1 to the stencil.
const fn mask(color_mask: f32) -> [(&'static str, f32); 6] {
    [
        ("_ColorMask", color_mask),
        ("_Stencil", 1.),
        ("_StencilOp", 2.),
        ("_StencilComp", 8.),
        ("_StencilReadMask", 255.),
        ("_StencilWriteMask", 255.),
    ]
}

/// Properties of a draw that shows only where the low stencil bit equals `reference`.
const fn equal_to(reference: f32) -> [(&'static str, f32); 6] {
    [
        ("_ColorMask", 15.),
        ("_Stencil", reference),
        ("_StencilOp", 0.),
        ("_StencilComp", 3.),
        ("_StencilReadMask", 1.),
        ("_StencilWriteMask", 0.),
    ]
}

/// A material on the engine's `UI/Default`, which has no source.
fn ui_default(world: &mut World, properties: &[(&str, f32)]) -> MaterialId {
    let shader = world
        .create_shader(WorldShader {
            name: "UI/Default".into(),
            source: None,
        })
        .unwrap();
    let id = world.create_material(shader).unwrap();
    for (name, value) in properties {
        let property = PropertyValue::Float((*name).into(), *value);
        world
            .edit_material(id, MaterialEdit::Property(property))
            .unwrap();
    }
    id
}

/// A `UI/Default` quad of `colour` over `rect`.
fn coloured(
    world: &mut World,
    properties: &[(&str, f32)],
    colour: [f32; 4],
    rect: [f32; 4],
) -> worldrunner_world_simulation::ui::presentation::UiDraw {
    let id = ui_default(world, properties);
    let mut drawn = quad(Some(material(world, id)), None, rect);
    drawn.color = colour;
    drawn
}

#[test]
fn a_ui_default_mask_clips_a_larger_ui_default_child() {
    let mut world = world();
    let draws = vec![
        coloured(&mut world, &mask(15.), [1., 0., 0., 1.], [2., 2., 4., 4.]),
        coloured(
            &mut world,
            &equal_to(1.),
            [0., 1., 0., 1.],
            [3., 3., 5., 5.],
        ),
    ];
    let (plan, layers) = plan(draws);

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    let run = &layers.runs[0];
    let at = |x, y| screen_pixel(&atlas, run.atlas, run.bounds, x, y);
    assert_eq!(at(2, 2), RED, "the mask outside the child");
    assert_eq!(at(4, 4), GREEN, "the child inside the mask");
    assert_eq!(at(7, 7), ZERO, "the child outside the mask");
}

#[test]
fn a_ui_default_mask_with_color_mask_zero_clips_its_child_and_leaves_no_colour() {
    let mut world = world();
    let draws = vec![
        coloured(&mut world, &mask(0.), [1., 0., 0., 1.], [2., 2., 4., 4.]),
        coloured(
            &mut world,
            &equal_to(1.),
            [0., 1., 0., 1.],
            [3., 3., 5., 5.],
        ),
    ];
    let (plan, layers) = plan(draws);

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    let run = &layers.runs[0];
    let at = |x, y| screen_pixel(&atlas, run.atlas, run.bounds, x, y);
    assert_eq!(at(4, 4), GREEN, "the child inside the mask");
    assert_eq!(at(2, 2), ZERO, "the mask writes no colour");
    assert_eq!(at(7, 7), ZERO, "the child outside the mask");
}

#[test]
fn a_sibling_after_a_ui_default_pop_is_not_clipped() {
    let mut world = world();
    let pop = [
        ("_ColorMask", 0.),
        ("_Stencil", 1.),
        ("_StencilOp", 1.),
        ("_StencilComp", 8.),
        ("_StencilWriteMask", 255.),
    ];
    let draws = vec![
        coloured(&mut world, &mask(0.), [1.; 4], [2., 2., 4., 4.]),
        coloured(
            &mut world,
            &equal_to(1.),
            [0., 1., 0., 1.],
            [0., 0., 8., 8.],
        ),
        coloured(&mut world, &pop, [1.; 4], [2., 2., 4., 4.]),
        coloured(
            &mut world,
            &equal_to(0.),
            [0., 0., 1., 1.],
            [0., 0., 8., 8.],
        ),
    ];
    let (plan, layers) = plan(draws);

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    let run = &layers.runs[0];
    let at = |x, y| screen_pixel(&atlas, run.atlas, run.bounds, x, y);
    assert_eq!(at(3, 3), BLUE, "where the mask was");
    assert_eq!(at(0, 0), BLUE, "outside the mask");
}

fn target(world: &mut World, side: u32) -> RenderTextureId {
    world
        .create_render_texture(WorldRenderTexture {
            width: side,
            height: side,
            format: 8,
            depth_bits: 0,
            depth_stencil_format: 0,
            mip_count: 1,
            auto_generate_mips: false,
            srgb: false,
            dimension: dimension::TEX_2D,
            volume_depth: 1,
            sampler: WorldSampler {
                wrap_u: 1,
                wrap_v: 1,
                wrap_w: 1,
                filter: 0,
                aniso_level: 1,
                mip_bias: 0.,
            },
            generation: 0,
        })
        .unwrap()
}

/// A 2 by 2 render texture, red and green along the bottom, blue and yellow along the top.
fn corner_texture(world: &mut World) -> RenderTextureId {
    let corners = target(world, 2);
    let colours = [
        ([0, 0], [1., 0., 0., 1.]),
        ([1, 0], [0., 1., 0., 1.]),
        ([0, 1], [0., 0., 1., 1.]),
        ([1, 1], [1., 1., 0., 1.]),
    ];
    for (origin, value) in colours {
        let source = target(world, 1);
        for work in [
            OffscreenWork::SetRenderTarget {
                color: vec![TargetRef::Render(source)],
                depth: None,
                mip: 0,
                face: -1,
                slice: -1,
            },
            OffscreenWork::ClearRenderTarget {
                color: true,
                depth: false,
                stencil: false,
                value,
                depth_value: 1.,
                stencil_value: 0,
            },
            OffscreenWork::CopyTextureRegion {
                source: TextureRef::Render(source),
                source_element: 0,
                source_mip: 0,
                source_origin: [0, 0],
                target: TargetRef::Render(corners),
                target_element: 0,
                target_mip: 0,
                target_origin: origin,
                extent: [1, 1],
            },
        ] {
            world.record_offscreen(work).unwrap();
        }
    }
    corners
}

/// A renderer whose quad covers `rect` of the screen, which the canvas centres on (4, 4).
fn renderer(drawn: MaterialId, colour: [f32; 4], rect: [f32; 4]) -> CanvasRenderer {
    let [x, y, width, height] = rect;
    let [left, bottom] = [x - 4., y - 4.];
    let vertices = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]]
        .map(|[u, v]| UiVertex {
            position: [left + u * width, bottom + v * height, 0.],
            normal: [0.; 3],
            uv: [u, v],
            color: [1.; 4],
            extra_uv: UiExtraUv::default(),
        })
        .to_vec();
    let geometry = UiGeometry::new(vertices, vec![0, 1, 2, 2, 3, 0]).unwrap();
    CanvasRenderer {
        geometry: Some(Arc::new(geometry)),
        material_count: 1,
        world_material: Some(drawn),
        color: colour,
        ..CanvasRenderer::default()
    }
}

fn rect_object(world: &mut World, canvas: Canvas) -> ObjectHandle {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    for component in [
        ComponentDesc::RectTransform(RectTransform::default()),
        ComponentDesc::Canvas(canvas),
    ] {
        world.add_component(object, component).unwrap();
    }
    object
}

/// A mask that is the root of a nested canvas, with a game-shader child, a render-texture child
/// and a shadow wider than the mask.
fn minimap(world: &mut World) -> UiPresentation {
    let overlay = Canvas {
        mode: CanvasMode::ScreenSpaceOverlay,
        ..Canvas::default()
    };
    let root = rect_object(world, overlay);
    let masked = rect_object(world, Canvas::default());
    world
        .set_parent(
            masked,
            Some(root),
            worldrunner_world_simulation::ParentSpace::KeepLocal,
        )
        .unwrap();
    let own = ui_default(world, &mask(15.));
    let frame = renderer(own, MAGENTA, [1., 1., 6., 6.]);
    world
        .add_component(masked, ComponentDesc::CanvasRenderer(frame))
        .unwrap();
    let game = stencil_material(world, "ui_stencil_child", CYAN, &equal_to(1.));
    let child = renderer(game, [1.; 4], [2., 2., 2., 2.]);
    let textured = ui_default(world, &equal_to(1.));
    let mut map = renderer(textured, [1.; 4], [4., 4., 2., 2.]);
    map.graphic_texture = Some(UiTexture::Target(corner_texture(world)));
    let shade = ui_default(world, &equal_to(1.));
    let shadow = renderer(shade, BLACK, [0., 1., 8., 1.]);
    for part in [child, map, shadow] {
        ui_element(world, masked, vec![ComponentDesc::CanvasRenderer(part)]);
    }
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    UiPresentation::from_plan(&extract_ui(world, &fonts, [SIDE, SIDE]).unwrap())
}

#[test]
fn a_minimap_mask_clips_its_game_shader_render_texture_and_shadow_children() {
    let mut world = world();
    let presentation = minimap(&mut world);
    assert_eq!(presentation.draws.len(), 4);
    assert!(
        presentation
            .draws
            .iter()
            .all(|draw| draw.material.is_some()),
        "every draw shares the scratch target's stencil"
    );
    let layers = presentation.layers([SIDE, SIDE], 64);
    assert_eq!(layers.runs.len(), 1);

    let atlas = draw(&mut world, &presentation, &layers, &stored([]));

    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    let run = &layers.runs[0];
    let at = |x, y| screen_pixel(&atlas, run.atlas, run.bounds, x, y);
    assert_eq!(at(1, 6), [255, 0, 255, 255], "the mask's own colour");
    assert_eq!(at(2, 2), [0, 255, 255, 255], "the game-shader child");
    assert_eq!(at(4, 4), RED, "lower left of the render texture");
    assert_eq!(at(5, 4), GREEN, "lower right of the render texture");
    assert_eq!(at(4, 5), BLUE, "upper left of the render texture");
    assert_eq!(at(5, 5), YELLOW, "upper right of the render texture");
    assert_eq!(at(1, 1), [0, 0, 0, 255], "the shadow inside the mask");
    assert_eq!(at(0, 1), ZERO, "the shadow left of the mask");
    assert_eq!(at(7, 1), ZERO, "the shadow right of the mask");
}

/// Four texels of different colours and alphas.
struct Image;

fn image() -> PlayerTexture {
    PlayerTexture {
        format: 4,
        width: 2,
        height: 2,
        mips: 1,
        linear: false,
        generation: 1,
        distance_spread: 0,
        depth: 0,
        dimension: TextureDimension::D2,
        graphics_format: 0,
        bytes: vec![
            255, 64, 32, 255, 32, 255, 64, 192, 64, 32, 255, 160, 200, 200, 40, 255,
        ],
    }
}

const POINT: StoredSampler = StoredSampler {
    generation: 1,
    wrap_u: 1,
    wrap_v: 1,
    wrap_w: 1,
    filter: 0,
    aniso_level: 1,
    mip_bias: 0.,
};

impl Assets for Image {
    fn mesh(&self, _: u64, _: u64) -> Result<Option<MeshChannels>, AssetError> {
        Ok(None)
    }

    fn texture(&self, identity: u64, known: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Ok((identity == FIRST_PLAYER_TEXTURE && known != 1).then(image))
    }

    fn sampler(&self, _: u64) -> Result<Option<StoredSampler>, AssetError> {
        Ok(Some(POINT))
    }
}

/// The screen with the overlay of `plan`, its runs sampled from `atlas`.
fn screen(
    context: &GpuContext,
    plan: &UiPresentation,
    layers: &UiLayers,
    atlas: Option<&wgpu::Texture>,
) -> Vec<u8> {
    let viewport = Viewport {
        width: SIDE,
        height: SIDE,
    };
    let view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -5_000, 0],
            target_millimeters: [0; 3],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        viewport,
    )
    .unwrap();
    let options = ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1);
    let pipelines = ScenePipelines::new(context.device(), options).unwrap();
    let mut scene = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
    scene.set_frame(context.submission(), FrameUniform::unlit(&view));
    let mut textures = worldrunner_render_plan::simulation::SpriteTextures::default();
    PlayerTextures::default().convert(FIRST_PLAYER_TEXTURE, &image(), Some(&POINT), &mut textures);
    let shown: &BTreeMap<u64, Arc<SceneTexture>> = &textures.textures;
    let overlay = UiOverlay::from_presentation(plan, shown, layers).unwrap();
    scene
        .set_ui_overlay(
            context.device(),
            context.submission(),
            &Arc::new(overlay),
            &[],
        )
        .unwrap();
    scene
        .bind_ui_layers(context.device(), context.submission(), atlas)
        .unwrap();
    OffscreenTarget::new(context.device(), viewport)
        .unwrap()
        .render(context, &mut scene, &pipelines)
        .unwrap()
        .pixels
}

/// The screen of `plan` after its runs were drawn through the scratch target.
fn through_scratch(context: &GpuContext, world: &mut World, plan: &UiPresentation) -> Vec<u8> {
    let layers = plan.layers([SIDE, SIDE], 64);
    let (frame, snapshot, _) = frame_snapshot(world, plan, &layers);
    let directory = tempfile::tempdir().unwrap();
    let gpu = on_device(
        context.device().clone(),
        context.submission().clone(),
        AllocationBudget(64 << 20),
    );
    let mut host = OffscreenHost::new(
        gpu.runtime,
        gpu.arena,
        OffscreenAdapter::with_supply(ShaderLoader::new(directory.path()), Settings::default()),
        ComputeAdapter::new(PlayerKernels::new(directory.path())),
    );
    let work = FrameWork {
        snapshot: &snapshot,
        ui: Some(&frame),
        batch: crate::offscreen::UiBatch::Whole,
    };
    let outcome = host.flush_work(work, &frame.assets(&Image)).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    let atlas = host.ui_layers_texture().expect("the runs have an atlas");
    screen(context, plan, &layers, Some(&atlas))
}

#[test]
fn a_tinted_textured_ui_default_quad_looks_the_same_through_the_scratch_target() {
    let context = crate::gpu_device::test_gpu_context();
    let mut world = world();
    let used = ui_default(&mut world, &equal_to(0.));
    let mut drawn = quad(
        Some(material(&world, used)),
        Some(UiTexture::Image(FIRST_PLAYER_TEXTURE)),
        [0., 0., 8., 8.],
    );
    drawn.color = [0.8, 0.6, 0.9, 0.5];
    let (scratch_plan, _) = plan(vec![drawn.clone()]);
    drawn.material = None;
    let (native_plan, native_layers) = plan(vec![drawn]);

    let native = screen(&context, &native_plan, &native_layers, None);
    let scratch = through_scratch(&context, &mut world, &scratch_plan);

    let pixel = |x: usize, y: usize| &native[4 * (y * 8 + x)..4 * (y * 8 + x) + 4];
    assert_ne!(pixel(1, 1), pixel(6, 6), "the image is visible");
    let apart: Vec<_> = native
        .iter()
        .zip(&scratch)
        .enumerate()
        .filter(|(_, (a, b))| a.abs_diff(**b) > 2)
        .collect();
    assert!(apart.is_empty(), "bytes that differ: {apart:?}");
}

#[test]
fn a_render_texture_draw_with_a_material_stays_when_the_texture_has_storage() {
    let context = crate::gpu_device::test_gpu_context();
    let texture = context.device().create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let mut world = world();
    let used = ui_default(&mut world, &equal_to(1.));
    let id = RenderTextureId::from_bits((1 << 32) | 4);
    let (mut plan, _) = plan(vec![quad(
        Some(material(&world, used)),
        Some(UiTexture::Target(id)),
        [0., 0., 8., 8.],
    )]);
    let binding = UiTarget::new(id, Some(texture), TextureSampler::default()).unwrap();
    let offers = vec![(id, crate::gpu_player::UiOffer::Written(binding))];
    let mut lines = Vec::new();

    let shown = PlayerUi::default().offer_targets(&mut plan, offers, |line| lines.push(line));

    assert_eq!(plan.draws.len(), 1, "{lines:?}");
    assert_eq!(shown.len(), 1);
    assert!(lines.is_empty(), "{lines:?}");
}
