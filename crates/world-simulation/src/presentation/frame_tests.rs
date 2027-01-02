use std::{sync::Arc, time::Duration};

use super::{
    FrameTimings, PresentationFrame, apply_prepare_times, extract_frame, extract_frame_timed,
};
use crate::graphics::{CameraBuffers, RenderTextureId, WorldRenderTexture, WorldSampler};
use crate::presentation::camera_data::UniversalAdditionalCameraData;
use crate::presentation::lighting::GlobalLighting;
use crate::presentation::{Camera, CameraClear, Sprite, SpritePlacement, SpriteRenderer};
use crate::presentation::{GlobalLight2d, SpriteLighting};
use crate::ui::{
    Canvas, CanvasMode, CanvasRenderer, FontBook, FontId, PrepareTimes, RectTransform, TextRun,
    UiExtraUv, UiGeometry, UiLimits, UiVertex,
};
use crate::{
    ComponentDesc, ComponentHandle, MeshFilter, MeshRenderer, ObjectDesc, ObjectHandle, World,
    WorldSettings,
};

use crate::ui_font;

fn camera(world: &mut World, active: bool, settings: Camera) -> (ObjectHandle, ComponentHandle) {
    let object = world
        .create_object(ObjectDesc {
            active,
            ..Default::default()
        })
        .unwrap();
    let handle = world
        .add_component(object, ComponentDesc::Camera(settings))
        .unwrap();
    (object, handle)
}

fn target(world: &mut World) -> RenderTextureId {
    world
        .create_render_texture(WorldRenderTexture {
            width: 8,
            height: 8,
            format: 8,
            depth_bits: 0,
            depth_stencil_format: 0,
            mip_count: 1,
            srgb: false,
            dimension: 2,
            volume_depth: 1,
            auto_generate_mips: false,
            sampler: WorldSampler::default(),
            generation: 0,
        })
        .unwrap()
}

fn content(world: &mut World, layer: u8, font: FontId) -> ObjectHandle {
    let object = world
        .create_object(ObjectDesc {
            layer,
            ..Default::default()
        })
        .unwrap();
    let sprite = Sprite {
        identity: 0,
        texture: u64::from(layer),
        rect: [0., 0., 1., 1.],
        pivot: [0.5, 0.5],
        pixels_per_unit: 1.,
        texture_size: [1, 1],
        placement: SpritePlacement::FullRect,
    }
    .register()
    .unwrap();
    let geometry = UiGeometry::new(
        [[0., 0., 0.], [0., 1., 0.], [1., 0., 0.]]
            .map(|position| UiVertex {
                position,
                normal: [0.; 3],
                uv: [0.; 2],
                color: [1.; 4],
                extra_uv: UiExtraUv::default(),
            })
            .to_vec(),
        vec![0, 1, 2],
    )
    .unwrap();
    for desc in [
        ComponentDesc::Sprite(SpriteRenderer {
            sprite: Some(sprite),
            ..Default::default()
        }),
        ComponentDesc::MeshFilter(MeshFilter {
            mesh: 1,
            drawn_mesh: u64::from(layer),
        }),
        ComponentDesc::MeshRenderer(MeshRenderer::default()),
        ComponentDesc::RectTransform(RectTransform::default()),
        ComponentDesc::Canvas(Canvas {
            mode: CanvasMode::WorldSpace,
            ..Default::default()
        }),
        ComponentDesc::Text(TextRun {
            text: "A".into(),
            ..TextRun::new(font)
        }),
        ComponentDesc::CanvasRenderer(CanvasRenderer {
            geometry: Some(Arc::new(geometry)),
            ..Default::default()
        }),
    ] {
        world.add_component(object, desc).unwrap();
    }
    object
}

fn assert_frame(
    frame: &PresentationFrame,
    object: ObjectHandle,
    layer: u8,
    clear: [f64; 4],
    shadows: Option<bool>,
) {
    assert!(frame.plan.camera.is_some());
    assert_eq!(frame.plan.clear.map(f64::to_bits), clear.map(f64::to_bits));
    assert_eq!(frame.render_shadows, shadows);
    assert!(
        matches!(frame.plan.quads.as_slice(), [quad] if quad.texture == Some(u64::from(layer)))
    );
    assert!(matches!(frame.mesh_objects.as_slice(), [mesh] if mesh.object == object));
    assert!(
        matches!(frame.ui.plan.texts.as_slice(), [text] if text.object == object && !text.quads.is_empty())
    );
    assert!(
        matches!(frame.ui.plan.graphics.as_slice(), [graphic] if graphic.graphic.object == object)
    );
    assert!(matches!(frame.ui.graphics.as_slice(), [graphic] if graphic.object == object));
}

#[test]
fn presentation_consumers_share_one_screen_camera_scan_per_frame() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let font = fonts.register(ui_font::font()).unwrap();
    let first_content = content(&mut world, 1, font);
    let second_content = content(&mut world, 2, font);
    let first = Camera {
        depth: 6,
        culling_mask: 1 << 1,
        background: [0.25, 0., 0., 1.],
        ..Default::default()
    };
    let second = Camera {
        culling_mask: 1 << 2,
        background: [0., 0.5, 0., 1.],
        ..first
    };
    let challenger = Camera { depth: 9, ..second };
    let target = target(&mut world);
    camera(&mut world, true, Camera { depth: 5, ..second });
    camera(
        &mut world,
        true,
        Camera {
            enabled: false,
            ..challenger
        },
    );
    camera(&mut world, false, challenger);
    camera(
        &mut world,
        true,
        Camera {
            target_texture: Some(target),
            ..challenger
        },
    );
    camera(
        &mut world,
        true,
        Camera {
            target_display: 1,
            ..challenger
        },
    );
    let (_, buffers) = camera(&mut world, true, challenger);
    world
        .set_camera_buffers(buffers, Some(CameraBuffers::new(&[target], None).unwrap()))
        .unwrap();
    for clear in [CameraClear::DepthOnly, CameraClear::Nothing] {
        camera(
            &mut world,
            true,
            Camera {
                clear,
                ..challenger
            },
        );
    }
    let (winner, handle) = camera(&mut world, true, first);
    camera(
        &mut world,
        true,
        Camera {
            clear: CameraClear::Skybox,
            ..second
        },
    );
    let mut data = UniversalAdditionalCameraData::default();
    data.set(5, 0).unwrap();
    world
        .add_component(winner, ComponentDesc::UniversalAdditionalCameraData(data))
        .unwrap();

    let scans = &crate::presentation::extraction::CAMERA_SCANS;
    scans.set(0);
    let frame = extract_frame(&mut world, &fonts, [80, 60]).unwrap();
    assert_frame(&frame, first_content, 1, [0.25, 0., 0., 1.], Some(false));
    let first_scans = scans.get();
    world
        .set_component(
            handle,
            ComponentDesc::Camera(Camera {
                enabled: false,
                ..first
            }),
        )
        .unwrap();
    let frame = extract_frame(&mut world, &fonts, [80, 60]).unwrap();
    assert_frame(&frame, second_content, 2, [0., 0.5, 0., 1.], None);
    assert_eq!((first_scans, scans.get() - first_scans), (1, 1));
}

#[test]
fn a_timed_extraction_returns_the_same_frame_and_times_each_part() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let font = fonts.register(ui_font::font()).unwrap();
    let shown = content(&mut world, 1, font);
    camera(
        &mut world,
        true,
        Camera {
            culling_mask: 1 << 1,
            background: [0.25, 0., 0., 1.],
            ..Default::default()
        },
    );

    let plain = extract_frame(&mut world, &fonts, [80, 60]).unwrap();
    let mut timings = FrameTimings::default();
    let timed = extract_frame_timed(&mut world, &fonts, [80, 60], Some(&mut timings)).unwrap();

    assert_frame(&timed, shown, 1, [0.25, 0., 0., 1.], plain.render_shadows);
    assert_eq!(timed.plan, plain.plan);
    assert!(timings.world > Duration::ZERO, "{timings:?}");
    assert!(timings.ui > Duration::ZERO, "{timings:?}");
    assert!(timings.meshes > Duration::ZERO, "{timings:?}");
    assert!(timings.lights > Duration::ZERO, "{timings:?}");
}
/// The timed extraction splits its UI time into the prepare phases, so the next run shows the
/// split: the phases add up to no more than the UI total, and a first prepare times them.
#[test]
fn a_timed_extraction_times_the_ui_prepare_phases() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let font = fonts.register(ui_font::font()).unwrap();
    let shown = content(&mut world, 1, font);
    camera(
        &mut world,
        true,
        Camera {
            culling_mask: 1 << 1,
            background: [0.25, 0., 0., 1.],
            ..Default::default()
        },
    );
    let mut timings = FrameTimings::default();
    let timed = extract_frame_timed(&mut world, &fonts, [80, 60], Some(&mut timings)).unwrap();
    assert_frame(&timed, shown, 1, [0.25, 0., 0., 1.], timed.render_shadows);
    let split = timings.ui_sync + timings.ui_refresh + timings.ui_assemble;
    assert!(split <= timings.ui, "{timings:?}");
    assert_eq!(timings.ui_counts.nodes, 1, "{timings:?}");
    assert_eq!(timings.ui_counts.rectangles, 1, "{timings:?}");
    assert_eq!(timings.ui_counts.hidden_rectangles, 0, "{timings:?}");
    assert_eq!(timings.ui_counts.changed_rectangles, 1, "{timings:?}");
    assert!(
        timings.ui_layout_inputs
            + timings.ui_layout_resolve
            + timings.ui_layout_rectangles
            + timings.ui_layout_sort
            <= timings.ui_layout,
        "{timings:?}"
    );
    assert!(
        timings.ui_layout
            + timings.ui_layout_dependencies
            + timings.ui_remove_dependencies
            + timings.ui_add_dependencies
            + timings.ui_owned_components
            + timings.ui_ancestry
            + timings.ui_refresh_clips
            + timings.ui_uses_mask
            + timings.ui_drop_previous_layout
            + timings.ui_rows
            <= timings.ui_refresh,
        "{timings:?}"
    );
    assert!(
        split > Duration::ZERO,
        "the prepare phases were not timed: {timings:?}"
    );
}

#[test]
fn prepare_profile_times_propagate_each_refresh_stage() {
    let mut phases = PrepareTimes::default();
    phases.parts.remove_dependencies = Duration::from_nanos(1);
    phases.parts.add_dependencies = Duration::from_nanos(2);
    phases.parts.layout_dependencies = Duration::from_nanos(3);
    phases.parts.owned_components = Duration::from_nanos(4);
    phases.parts.ancestry = Duration::from_nanos(5);
    phases.parts.refresh_clips = Duration::from_nanos(6);
    phases.parts.uses_mask = Duration::from_nanos(7);
    phases.parts.layout = Duration::from_nanos(9);
    phases.parts.layout_inputs = Duration::from_nanos(10);
    phases.parts.layout_resolve = Duration::from_nanos(11);
    phases.parts.layout_rectangles = Duration::from_nanos(12);
    phases.parts.layout_sort = Duration::from_nanos(13);
    phases.parts.counting = Duration::from_nanos(14);
    phases.parts.rows = Duration::from_nanos(15);
    phases.parts.drop_previous_layout = Duration::from_nanos(8);
    let mut timings = FrameTimings::default();

    apply_prepare_times(&mut timings, phases);

    assert_eq!(timings.ui_remove_dependencies, Duration::from_nanos(1));
    assert_eq!(timings.ui_add_dependencies, Duration::from_nanos(2));
    assert_eq!(timings.ui_layout_dependencies, Duration::from_nanos(3));
    assert_eq!(timings.ui_owned_components, Duration::from_nanos(4));
    assert_eq!(timings.ui_ancestry, Duration::from_nanos(5));
    assert_eq!(timings.ui_refresh_clips, Duration::from_nanos(6));
    assert_eq!(timings.ui_uses_mask, Duration::from_nanos(7));
    assert_eq!(timings.ui_layout, Duration::from_nanos(9));
    assert_eq!(timings.ui_layout_inputs, Duration::from_nanos(10));
    assert_eq!(timings.ui_layout_resolve, Duration::from_nanos(11));
    assert_eq!(timings.ui_layout_rectangles, Duration::from_nanos(12));
    assert_eq!(timings.ui_layout_sort, Duration::from_nanos(13));
    assert_eq!(timings.ui_counting, Duration::from_nanos(14));
    assert_eq!(timings.ui_rows, Duration::from_nanos(15));
    assert_eq!(timings.ui_drop_previous_layout, Duration::from_nanos(8));
}

fn bits(color: [f32; 4]) -> [u32; 4] {
    color.map(f32::to_bits)
}

/// A global-light index answers what a whole-store walk answers: the light colours a sprite
/// takes, including the inactive, unpublished and disabled cases, without walking the store.
#[test]
fn a_global_light_index_matches_the_world() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let lamp = world.create_object(ObjectDesc::default()).unwrap();
    let handle = world
        .add_component(
            lamp,
            ComponentDesc::GlobalLight2d(GlobalLight2d {
                color: [0.5, 0.5, 0.5, 1.],
                intensity: 2.,
                ..Default::default()
            }),
        )
        .unwrap();
    let sprite = crate::presentation::Sprite {
        identity: 0,
        texture: 1,
        rect: [0., 0., 1., 1.],
        pivot: [0.5, 0.5],
        pixels_per_unit: 1.,
        texture_size: [1, 1],
        placement: crate::presentation::SpritePlacement::FullRect,
    }
    .register()
    .unwrap();
    let mut renderer = crate::presentation::SpriteRenderer {
        sprite: Some(sprite),
        lighting: crate::presentation::SpriteLighting::Global,
        ..Default::default()
    };
    crate::handles::arena_visits();
    let tinted = GlobalLighting::from_world(&world).unwrap().color(&renderer);
    assert_eq!(
        crate::handles::arena_visits(),
        0,
        "the lights were found by walking the component store"
    );
    assert_eq!(
        bits(tinted),
        bits([1., 1., 1., 1.]),
        "one grey light at intensity 2"
    );
    world
        .set_component(
            handle,
            ComponentDesc::GlobalLight2d(GlobalLight2d {
                color: [1., 0.5, 0., 1.],
                intensity: 0.5,
                ..Default::default()
            }),
        )
        .unwrap();
    let tinted = GlobalLighting::from_world(&world).unwrap().color(&renderer);
    assert_eq!(
        bits(tinted),
        bits([0.5, 0.25, 0., 1.]),
        "the index follows the edit"
    );
    world.set_active(lamp, false).unwrap();
    let tinted = GlobalLighting::from_world(&world).unwrap().color(&renderer);
    assert_eq!(
        bits(tinted),
        bits(renderer.color),
        "an inactive light tints nothing"
    );
    renderer.lighting = SpriteLighting::Unlit;
    let tinted = GlobalLighting::from_world(&world).unwrap().color(&renderer);
    assert_eq!(
        bits(tinted),
        bits(renderer.color),
        "an unlit sprite is untouched"
    );
}

/// The world plan reads the same picture whether or not the extraction caches anything, and a
/// camera's culling mask culls the sprite the same way in both paths.
#[test]
fn the_world_plan_culls_by_layer_and_lights_lit_sprites() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let font = fonts.register(ui_font::font()).unwrap();
    let shown = content(&mut world, 1, font);
    camera(
        &mut world,
        true,
        Camera {
            culling_mask: 1 << 1,
            background: [0.25, 0., 0., 1.],
            ..Default::default()
        },
    );
    let frame = extract_frame(&mut world, &fonts, [80, 60]).unwrap();
    assert_frame(&frame, shown, 1, [0.25, 0., 0., 1.], frame.render_shadows);
    world.set_layer(shown, 2).unwrap();
    let frame = extract_frame(&mut world, &fonts, [80, 60]).unwrap();
    assert!(
        frame.plan.quads.is_empty(),
        "a layer the camera does not culls is not drawn: {:?}",
        frame.plan.quads
    );
}

/// A screen with no canvas has nothing for a resize to dirty, so the UI cache must still drop its
/// snapshot: the layout carries the viewport, and the screen compose refuses a UI prepared at
/// another size than its camera. Unchanged inputs keep reusing the snapshot.
#[cfg(feature = "ui")]
#[test]
fn a_resize_without_a_canvas_prepares_the_ui_at_the_new_size() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    camera(&mut world, true, Camera::default());
    let first = super::extract_ui_frame(&mut world, &fonts, [64, 64]).unwrap();
    let again = super::extract_ui_frame(&mut world, &fonts, [64, 64]).unwrap();
    assert!(
        Arc::ptr_eq(&first, &again),
        "unchanged inputs reuse the snapshot"
    );
    let resized = super::extract_ui_frame(&mut world, &fonts, [128, 64]).unwrap();
    assert_eq!(
        (
            resized.plan.layout.viewport.x,
            resized.plan.layout.viewport.y
        ),
        (128, 64)
    );
    let back = super::extract_ui_frame(&mut world, &fonts, [64, 64]).unwrap();
    assert_eq!(
        (back.plan.layout.viewport.x, back.plan.layout.viewport.y),
        (64, 64)
    );
}
