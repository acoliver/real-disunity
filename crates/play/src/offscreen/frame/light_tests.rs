//! The main light's factor is worked out once per camera mask and per (layer, rendering layer
//! mask) in a mapping pass, and the frame is the one a pass without that sharing produces.

use glam::{Quat, Vec3};
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::frame::Renderer;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork};
use worldrunner_world_simulation::presentation::{Camera, Light, LightKind, LightSettings};
use worldrunner_world_simulation::{ComponentDesc, ComponentHandle, MeshRenderer, World};

use super::{Adapted, FrameStorage, Settings, adapt_retained};
use crate::offscreen::tests::support::{
    available, camera, material, object, render_texture, renderer_with, shader, snapshot, world,
};

/// The first camera draws layers 0 and 1, the second only layer 1.
const FIRST_CAMERA: u32 = 0b11;
const SECOND_CAMERA: u32 = 0b10;
/// The first light affects layer 0 and the rendering layers 0 and 2, the second layer 1 and the
/// rendering layers 1 and 3. The first camera picks the first light and the second camera the
/// second, so they agree on layer 0 (only the first sees it) and disagree on layer 1.
const FIRST_LIGHT: (u32, u32) = (0b01, 0b0101);
const SECOND_LIGHT: (u32, u32) = (0b10, 0b1010);
/// A layer no camera draws.
const UNSEEN_LAYER: u8 = 5;

fn camera_of(world: &mut World, culling_mask: u32) -> ComponentHandle {
    let settings = Camera {
        culling_mask,
        ..Camera::default()
    };
    camera(world, settings, Vec3::ZERO, Quat::IDENTITY)
}

fn add_light(world: &mut World, kind: LightKind, (culling_mask, rendering_layer_mask): (u32, u32)) {
    let object = object(world, 0, Vec3::ZERO, Quat::IDENTITY);
    let settings = LightSettings {
        kind,
        culling_mask,
        rendering_layer_mask,
        ..LightSettings::default()
    };
    let light = Light {
        enabled: true,
        settings,
    };
    world
        .add_component(object, ComponentDesc::Light(light))
        .unwrap();
}

/// Twelve renderers over the four (layer, rendering layer mask) pairs (0, 1), (1, 2), (0, 4) and
/// (1, 8), a renderer on a layer no camera draws, the lights `lights` give and two cameras that
/// render the same target.
fn scene(lights: &[(LightKind, (u32, u32))]) -> GraphicsSnapshot {
    let mut world = world();
    let shader = shader(&mut world, "Lit");
    let lit = material(&mut world, shader);
    for i in 0..12_u8 {
        let renderer = MeshRenderer {
            material_count: 1,
            slot_materials: vec![Some(lit)],
            rendering_layer_mask: 1 << (i % 4),
            ..MeshRenderer::default()
        };
        renderer_with(&mut world, (i % 2, true), 7, renderer);
    }
    let unseen = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(lit)],
        ..MeshRenderer::default()
    };
    renderer_with(&mut world, (UNSEEN_LAYER, true), 8, unseen);
    for (kind, masks) in lights {
        add_light(&mut world, *kind, *masks);
    }
    let target = render_texture(&mut world, [8, 8]);
    for mask in [FIRST_CAMERA, SECOND_CAMERA] {
        let camera = camera_of(&mut world, mask);
        world
            .record_offscreen(OffscreenWork::CameraRender { camera, target })
            .unwrap();
    }
    snapshot(&mut world)
}

fn adapt(current: &GraphicsSnapshot, storage: &mut FrameStorage) -> Adapted {
    adapt_retained(
        current.into(),
        (&available(current, 1, &[])).into(),
        &Settings::cameras(),
        (false, None),
        storage,
        None,
    )
}

fn directional_pair() -> Vec<(LightKind, (u32, u32))> {
    vec![
        (LightKind::Directional, FIRST_LIGHT),
        (LightKind::Directional, SECOND_LIGHT),
    ]
}

/// The value of `unity_LightData` in a renderer's own per-draw values.
fn light_data(renderer: &Renderer) -> Option<[f32; 4]> {
    match renderer.per_draw.values.get("unity_LightData") {
        Some(PropertyValue::Vector(value)) => Some(*value),
        None => None,
        other => panic!("unity_LightData is {other:?}, not a vector"),
    }
}

#[test]
fn the_main_light_is_picked_once_per_camera_mask_and_agreed_once_per_layer_pair() {
    let current = scene(&directional_pair());
    let mapped = adapt(&current, &mut FrameStorage::default());
    assert_eq!(mapped.frame.renderers.len(), 12);
    // One pick for each of the two camera masks, and one for the layerless frame light.
    assert!(
        mapped.report.main_light_picks <= 3,
        "{} main-light picks for 12 renderers and 2 cameras",
        mapped.report.main_light_picks
    );
    assert!(
        mapped.report.agreements <= 4,
        "{} agreement computations for 12 renderers over 4 pairs",
        mapped.report.agreements
    );
}

#[test]
fn a_frame_with_no_directional_light_is_also_worked_out_once_per_pair() {
    let current = scene(&[(LightKind::Point, FIRST_LIGHT)]);
    let mapped = adapt(&current, &mut FrameStorage::default());
    assert_eq!(mapped.frame.renderers.len(), 12);
    assert!(mapped.report.main_light_picks <= 3);
    assert!(mapped.report.agreements <= 4);
}

#[test]
fn cameras_that_agree_give_their_answer_and_cameras_that_disagree_give_zero() {
    let current = scene(&directional_pair());
    let mapped = adapt(&current, &mut FrameStorage::default());
    let mut seen = [0_usize; 2];
    for renderer in mapped.frame.renderers.values() {
        let lit = match (
            renderer.layer,
            renderer.per_draw.values.get("unity_LightData"),
        ) {
            (0, Some(PropertyValue::Vector([0.0, 0.0, 1.0, 0.0]))) => true,
            (1, Some(PropertyValue::Vector([0.0, 0.0, 0.0, 0.0]))) => false,
            (layer, other) => panic!("layer {layer} has {other:?}"),
        };
        seen[usize::from(lit)] += 1;
    }
    // Layer 0 is seen by the first camera alone, which lights it; layer 1 by both, which pick
    // different lights, and the two disagree.
    assert_eq!(seen, [6, 6]);
}

#[test]
fn a_frame_with_no_directional_light_gives_no_renderer_light_data() {
    let current = scene(&[(LightKind::Point, FIRST_LIGHT)]);
    let mapped = adapt(&current, &mut FrameStorage::default());
    assert!(
        mapped
            .frame
            .renderers
            .values()
            .all(|r| light_data(r).is_none())
    );
}

#[test]
fn the_memoized_frame_equals_the_frame_mapped_without_the_memo() {
    let scenes = [
        directional_pair(),
        vec![(LightKind::Directional, FIRST_LIGHT)],
        vec![(LightKind::Directional, (1 << 20, u32::MAX))],
        vec![(LightKind::Point, FIRST_LIGHT)],
        Vec::new(),
    ];
    for lights in scenes {
        let current = scene(&lights);
        let plain = adapt(&current, &mut FrameStorage::unmemoized_lights());
        let memoized = adapt(&current, &mut FrameStorage::default());
        assert_eq!(memoized.frame.renderers.len(), 12);
        assert!(
            memoized
                .frame
                .renderers
                .values()
                .all(|renderer| renderer.layer != u32::from(UNSEEN_LAYER)),
            "a renderer no camera sees is left out"
        );
        assert_eq!(memoized.frame, plain.frame, "lights {lights:?}");
    }
}
