//! Orientation of camera color sampled by the stock overlay and an authored canvas pass.

use std::{collections::BTreeMap, sync::Arc};

use crate::player_textures::{FIRST_PLAYER_TEXTURE, PlayerTextures};
use glam::Quat;
use worldrunner_disunity_runtime::{
    PlayerTexture, TextureDimension, TextureSampler as StoredSampler,
};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_plan::{SceneCamera, TextureSampler};
use worldrunner_render_scene::device::GpuContext;
use worldrunner_render_scene::draw::SceneGpu;
use worldrunner_render_scene::frame::FrameUniform;
use worldrunner_render_scene::offscreen::OffscreenTarget;
use worldrunner_render_scene::renderer::{ScenePipelineOptions, ScenePipelines};
use worldrunner_render_scene::simulation::{UiOverlay, UiTarget};
use worldrunner_render_scene::{CameraPose, SceneView, Viewport};
use worldrunner_world_simulation::ui::contribution::extract_ui;
use worldrunner_world_simulation::ui::presentation::{CanvasCamera, UiMaterial, UiPresentation};
use worldrunner_world_simulation::ui::presentation::{UiDraw, UiDrawKind};
use worldrunner_world_simulation::ui::{
    Canvas, CanvasMode, CanvasRenderer, FontBook, RectTransform, UiExtraUv, UiGeometry, UiLimits,
    UiTexture, UiVertex,
};
use worldrunner_world_simulation::{ComponentDesc, LocalTransform, ObjectDesc};

use super::super::draw_mesh::ui_frame::{draw_camera_list, quad, set_ui_queue, ui_element};
use super::super::gpu::on_device;
use super::super::support::{camera, render_texture, renderer, set_global_in_earlier_take};
use super::{
    CLEARED, Camera, DRAWN, FRONT, OffscreenWork, PropertyValue, Quads, RenderTextureId,
    TextureRef, Vec3, World, host, host_on, shader, snapshot, texture_slot, vector, world,
};
use crate::offscreen::{FrameWork, UiFrame, atlas_id};

const SIZE: u32 = 8;
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn camera_color(world: &mut World) -> RenderTextureId {
    let source = render_texture(world, [SIZE; 2]);
    let stage = shader(world, "stage");
    let tint = world.create_material(stage).unwrap();
    vector(world, tint, "_Tint", DRAWN);
    let quad = renderer(world, 0, FRONT, vec![Some(tint)]);
    world
        .set_local_transform(
            quad,
            LocalTransform {
                translation: Vec3::new(0.0, 0.25, 2.0),
                scale: Vec3::new(1.0, 0.5, 1.0),
                ..LocalTransform::default()
            },
        )
        .unwrap();
    let camera = camera(
        world,
        Camera {
            half_height: 0.5,
            background: CLEARED.map(f64::from),
            target_texture: Some(source),
            ..Camera::default()
        },
        Vec3::ZERO,
        Quat::IDENTITY,
    );
    world
        .record_offscreen(OffscreenWork::CameraRender {
            camera,
            target: source,
        })
        .unwrap();
    source
}

#[test]
fn camera_canvas_screen_sampling_keeps_the_top_of_a_camera_texture_at_the_top() {
    let mut world = world();
    set_global_in_earlier_take(
        &mut world,
        PropertyValue::Vector("_ProjectionParams".into(), [1.0, 0.3, 100.0, 0.01]),
    );
    let source = camera_color(&mut world);
    world
        .record_offscreen(OffscreenWork::SetGlobal(PropertyValue::Texture(
            "_Source".into(),
            texture_slot(TextureRef::Render(source)),
        )))
        .unwrap();
    let flat = shader(&mut world, "stage");
    let sampling = shader(&mut world, "screen");
    let flat = world.create_material(flat).unwrap();
    let sampling = world.create_material(sampling).unwrap();
    vector(&mut world, flat, "_Tint", [1.; 4]);
    vector(&mut world, sampling, "_Tint", [1.; 4]);
    set_ui_queue(&mut world, sampling);
    let as_ui = |id| {
        Some(UiMaterial {
            id,
            generation: world.material(id).unwrap().generation,
        })
    };
    let first = quad(as_ui(flat), None, [0., 0., 2., 2.]);
    let separator = quad(None, None, [0., 0., 1., 1.]);
    let mut sample = quad(as_ui(sampling), None, [2., 2., 4., 4.]);
    sample.clip_rect = [0, 0, SIZE, SIZE];
    let canvas_camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    sample.canvas_camera = Some(CanvasCamera {
        camera: canvas_camera,
        layer: 0,
        world_per_pixel: 1.,
    });
    draw_camera_list(&mut world, canvas_camera);
    let plan = UiPresentation {
        draws: vec![first, separator, sample],
        ..Default::default()
    };
    let layers = plan.layers([SIZE; 2], 16);
    let [x, y, w, h] = layers.runs[1].atlas;
    assert_ne!([x, y], [0, 0]);
    let frame = UiFrame::new(&plan, &layers, [SIZE; 2]).unwrap();
    assert_atlas_sampling(&mut world, &frame, [x, y, w, h], source, [flat, sampling]);
}

fn assert_atlas_sampling(
    world: &mut World,
    frame: &UiFrame,
    [x, y, width, height]: [u32; 4],
    source: RenderTextureId,
    materials: [worldrunner_world_simulation::graphics::MaterialId; 2],
) {
    const ATLAS_READ: u64 = u64::MAX;
    let source_read = world
        .request_texture_pixels(source, 0, 0, SIZE, SIZE)
        .unwrap();
    let mut snapshot = snapshot(world);
    snapshot.include_materials(world, materials);
    snapshot.work.make_mut().push(OffscreenWork::ReadPixels {
        request: ATLAS_READ,
        texture: atlas_id(),
        x,
        y,
        width,
        height,
    });
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let outcome = host
        .flush_work(
            FrameWork {
                snapshot: &snapshot,
                ui: Some(frame),
                batch: crate::offscreen::UiBatch::Whole,
            },
            &frame.assets(&Quads),
        )
        .unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    let atlas_pixels = &outcome
        .pixels
        .iter()
        .find(|read| read.request == ATLAS_READ)
        .unwrap()
        .rgba;
    let camera_pixels = &outcome
        .pixels
        .iter()
        .find(|read| read.request == source_read)
        .unwrap()
        .rgba;
    assert_edges(camera_pixels, "camera texture");
    assert_edges(atlas_pixels, "atlas run samples camera texture");
}

fn assert_edges(rgba: &[f32], label: &str) {
    assert_eq!(rgba[rgba.len() - 4..], DRAWN, "{label}: top texel");
    assert_eq!(rgba[..4], CLEARED, "{label}: bottom texel");
}

fn raw_image(world: &mut World, source: RenderTextureId) -> UiPresentation {
    let root = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    let canvas = Canvas {
        mode: CanvasMode::ScreenSpaceOverlay,
        ..Canvas::default()
    };
    world
        .add_component(root, ComponentDesc::Canvas(canvas))
        .unwrap();
    let vertices = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]].map(|[u, v]| UiVertex {
        position: [4. * u - 2., 4. * v - 2., 0.],
        normal: [0.; 3],
        uv: [u, v],
        color: [1.; 4],
        extra_uv: UiExtraUv::default(),
    });
    let geometry = UiGeometry::new(vertices.to_vec(), vec![0, 1, 2, 2, 3, 0]).unwrap();
    let renderer = CanvasRenderer {
        geometry: Some(geometry.into()),
        graphic_texture: Some(UiTexture::Target(source)),
        ..CanvasRenderer::default()
    };
    ui_element(world, root, vec![ComponentDesc::CanvasRenderer(renderer)]);
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    UiPresentation::from_plan(&extract_ui(world, &fonts, [SIZE; 2]).unwrap())
}

fn show(context: &GpuContext, plan: &UiPresentation, binding: UiTarget) -> Vec<u8> {
    show_images(context, plan, Some(binding), &BTreeMap::new())
}

fn show_images(
    context: &GpuContext,
    plan: &UiPresentation,
    binding: Option<UiTarget>,
    images: &BTreeMap<u64, Arc<worldrunner_render_plan::SceneTexture>>,
) -> Vec<u8> {
    let viewport = Viewport {
        width: SIZE,
        height: SIZE,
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
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut scene = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
    scene.set_frame(context.submission(), FrameUniform::unlit(&view));
    let overlay = UiOverlay::from_presentation(plan, images, &plan.layers([SIZE; 2], 16)).unwrap();
    scene
        .set_ui_overlay(
            context.device(),
            context.submission(),
            &Arc::new(overlay),
            &binding.into_iter().collect::<Vec<_>>(),
        )
        .unwrap();
    OffscreenTarget::new(context.device(), viewport)
        .unwrap()
        .render(context, &mut scene, &pipelines)
        .unwrap()
        .pixels
}

#[test]
fn raw_image_keeps_the_top_of_a_camera_texture_at_the_top() {
    let context = crate::gpu_device::test_gpu_context();
    let gpu = on_device(
        context.device().clone(),
        context.submission().clone(),
        AllocationBudget(64 << 20),
    );
    let mut world = world();
    let source = camera_color(&mut world);
    let plan = raw_image(&mut world, source);
    assert_eq!(plan.draws.len(), 1);
    assert_eq!(plan.draws[0].material, None);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_on(directory.path(), gpu);
    let result = host.flush(&snapshot(&mut world), &Quads).unwrap();
    assert!(
        result.report.failures.is_empty(),
        "{:?}",
        result.report.failures
    );
    let read = host.render_texture_for_ui(source);
    assert!(read.written);
    let binding = UiTarget::new(source, read.texture, TextureSampler::default()).unwrap();
    let pixels = show(&context, &plan, binding);
    let at = |y: usize| {
        let width = SIZE as usize;
        let offset = 4 * (y * width + width / 2);
        &pixels[offset..offset + 4]
    };
    assert_eq!(at(2), RED, "upper edge of the RawImage");
    assert_eq!(at(5), BLUE, "lower edge of the RawImage");
}

fn player_image_plan() -> UiPresentation {
    UiPresentation {
        draws: vec![UiDraw {
            canvas_camera: None,
            kind: UiDrawKind::Graphic,
            depth_test: false,
            corner_colors: None,
            extra_uv: Default::default(),
            distance_field: None,
            triangle_uv: None,
            corners: [[0., 0., 0.], [8., 0., 0.], [8., 8., 0.], [0., 8., 0.]],
            uv_rect: [0., 0., 1., 1.],
            color: [1.; 4],
            desaturation: 0.,
            gamma: 1.,
            texture: Some(UiTexture::Image(FIRST_PLAYER_TEXTURE)),
            material: None,
            sorting_layer: 0,
            sorting_order: 0,
            hierarchy_order: 1,
            pop_of: None,
            clip_rect: [0, 0, SIZE, SIZE],
        }],
        ..Default::default()
    }
}

fn narrow_player_image() -> PlayerTexture {
    PlayerTexture {
        format: 4,
        width: 3,
        height: 1,
        mips: 1,
        linear: true,
        generation: 1,
        distance_spread: 0,
        depth: 0,
        dimension: TextureDimension::D2,
        graphics_format: 0,
        bytes: vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0],
    }
}

#[test]
fn player_image_overlay_uses_stored_filter_and_reuses_converted_texels() {
    let context = crate::gpu_device::test_gpu_context();
    let sampler = |generation, filter| StoredSampler {
        generation,
        wrap_u: 1,
        wrap_v: 1,
        wrap_w: 1,
        filter,
        aniso_level: 1,
        mip_bias: 0.,
    };
    let mut player = PlayerTextures::default();
    let mut textures = worldrunner_render_plan::simulation::SpriteTextures::default();
    player.convert(
        FIRST_PLAYER_TEXTURE,
        &narrow_player_image(),
        Some(&sampler(1, 0)),
        &mut textures,
    );
    let plan = player_image_plan();
    let point = show_images(&context, &plan, None, &textures.textures);
    assert!(
        point
            .chunks_exact(4)
            .all(|pixel| pixel[0] == 0 || pixel[0] == 255)
    );
    assert!(
        point.chunks_exact(4).any(|pixel| pixel[0] == 255),
        "the image is drawn"
    );

    player.refresh_one(
        FIRST_PLAYER_TEXTURE,
        None,
        Some(sampler(2, 1)),
        &mut textures,
    );
    let bilinear = show_images(&context, &plan, None, &textures.textures);
    assert!(
        bilinear
            .chunks_exact(4)
            .any(|pixel| pixel[0] > 0 && pixel[0] < 255)
    );
}
