//! A reused frame must agree with a cold adapter before and after scene edits.

use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId, PropertyValue, RenderTextureId, ShaderProperties,
};
use worldrunner_world_simulation::{MeshRenderer, ObjectHandle, World};

use super::super::adapter::{Gpu, Settling, build};
use super::super::frame::Adapted;
use super::super::ids;
use super::gpu::{MESH, Quad, Rig, SIDE, shader, target, vector};
use super::lists_gpu::pipeline;
use super::support::{renderer_with, snapshot, world};

fn quad(world: &mut World, tint: [f32; 4], x: f32) -> (ObjectHandle, MaterialId) {
    let shader = shader(world, "camera");
    let material = world.create_material(shader).unwrap();
    vector(world, material, "_Tint", tint);
    let mut block = ShaderProperties::default();
    block
        .set(PropertyValue::Vector("_Place".into(), [0.5, 1.0, x, 0.0]))
        .unwrap();
    let renderer = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(material)],
        property_block: Some(block),
        ..MeshRenderer::default()
    };
    (renderer_with(world, (0, true), MESH, renderer), material)
}

fn rgba(rig: &mut Rig, adapted: &mut Adapted, drawn: RenderTextureId) -> Vec<u8> {
    let mut operations = build(&mut rig.state, &mut rig.runtime, &rig.arena, adapted).unwrap();
    assert!(
        adapted.report.failures.is_empty(),
        "{:?}",
        adapted.report.failures
    );
    let pending = operations
        .read_back(ids::render_texture(drawn), 0, 0)
        .unwrap();
    rig.run(operations);
    pending.bytes(&rig.device)
}

fn adapt(rig: &mut Rig, input: &GraphicsSnapshot) -> Adapted {
    rig.adapter.adapt(
        input,
        &Quad,
        &mut Gpu {
            state: &mut rig.state,
            runtime: &mut rig.runtime,
        },
        false,
        &BTreeMap::new(),
        Settling::Wait,
    )
}

fn reserve(frame: &mut OffscreenFrame) {
    // Guarantee a fresh allocation on baseline cannot coincidentally match capacity or pointer.
    frame.records.reserve(512);
    frame.render_textures.reserve(512);
    for renderer in frame.renderers.values_mut() {
        // A renderer the cache holds shares its slots with the cache, which keeps them across
        // updates; only slots the frame owns can be given room here.
        if let Some(slots) = Arc::get_mut(&mut renderer.materials) {
            slots.reserve(512);
        }
    }
    for record in &mut frame.records {
        if let Record::Draws(list) = record {
            // ListStamp holds a weak ref, so Arc::get_mut fails here; the fixture
            // is the sole strong owner, making make_mut a clone-free reservation.
            assert_eq!(Arc::strong_count(list), 1);
            Arc::make_mut(list).draws.reserve(512);
        }
    }
}

fn allocation<T>(items: &Vec<T>) -> (usize, usize) {
    (items.as_ptr().addr(), items.capacity())
}

#[derive(Debug, PartialEq, Eq)]
struct Storage {
    records: (usize, usize),
    textures: (usize, usize),
    material_nodes: Vec<usize>,
    renderer_nodes: Vec<usize>,
    slots: Vec<(usize, usize)>,
    draws: Vec<(usize, usize)>,
}

fn storage(frame: &OffscreenFrame) -> Storage {
    let mut slots: Vec<_> = frame
        .renderers
        .values()
        .map(|r| allocation(&r.materials))
        .collect();
    slots.sort_unstable();
    let mut draws: Vec<_> = frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Draws(list) => Some(allocation(&list.draws)),
            _ => None,
        })
        .collect();
    draws.sort_unstable();
    assert_eq!((slots.len(), draws.len()), (2, 1));
    Storage {
        records: allocation(&frame.records),
        textures: allocation(&frame.render_textures),
        material_nodes: frame
            .materials
            .values()
            .map(|m| std::ptr::from_ref(m).addr())
            .collect(),
        renderer_nodes: frame
            .renderers
            .values()
            .map(|r| std::ptr::from_ref(r).addr())
            .collect(),
        slots,
        draws,
    }
}

/// The frame's Debug text with each renderer id of its table renamed to its rank among them. A
/// reused adapter keeps a renderer's id while the table around it changes, so the same renderers
/// carry other numbers than a cold adapter gives them; their order and everything else is compared.
fn canonical(frame: &OffscreenFrame) -> String {
    let mut text = format!("{frame:?}");
    for (rank, id) in frame.renderers.keys().enumerate() {
        text = text.replace(&format!("{id:?}"), &format!("RendererId(#{rank})"));
    }
    text
}

fn compare(rig: &mut Rig, input: &GraphicsSnapshot, drawn: RenderTextureId) -> (Adapted, Vec<u8>) {
    let mut cold = Rig::new();
    let mut expected = adapt(&mut cold, input);
    let mut found = adapt(rig, input);
    // The frame and its nested records derive Debug over all fields. This fixture uses finite
    // floats, so its full structural representation also distinguishes different float bits.
    assert_eq!(canonical(&found.frame), canonical(&expected.frame));
    assert_eq!(found.placements, expected.placements);
    assert_eq!(found.authored_producer, expected.authored_producer);
    assert_eq!(found.ui_error, expected.ui_error);
    let bytes = rgba(rig, &mut found, drawn);
    assert_eq!(bytes.len(), (SIDE * SIDE * 4) as usize);
    assert_eq!(bytes, rgba(&mut cold, &mut expected, drawn));
    (found, bytes)
}

#[test]
fn reused_adapter_keeps_storage_and_matches_cold_structure_and_rgba() {
    let mut rig = Rig::new();
    let mut world = world();
    let (drawn, unrelated) = (target(&mut world, 8), target(&mut world, 8));
    let clear = [0.0, 0.0, 0.0, 1.0];
    let (removed, old_material) = quad(&mut world, [1.0, 0.0, 0.0, 1.0], -0.5);
    let (_, changed_material) = quad(&mut world, [0.0, 1.0, 0.0, 1.0], 0.5);
    pipeline(&mut world, drawn, unrelated, clear);
    let input = snapshot(&mut world);
    let (mut first, before) = compare(&mut rig, &input, drawn);
    reserve(&mut first.frame);
    let first_storage = storage(&first.frame);
    rig.adapter.recycle_frame(first);

    let (second, unchanged) = compare(&mut rig, &input, drawn);
    let second_storage = storage(&second.frame);
    assert_eq!(before, unchanged);
    rig.adapter.recycle_frame(second);

    world.set_active(removed, false).unwrap();
    vector(&mut world, changed_material, "_Tint", [0.0, 0.0, 1.0, 1.0]);
    let (_, added_material) = quad(&mut world, [1.0, 1.0, 0.0, 1.0], -0.5);
    pipeline(&mut world, drawn, unrelated, clear);
    let input = snapshot(&mut world);
    let (third, changed) = compare(&mut rig, &input, drawn);
    assert!(
        !third
            .frame
            .materials
            .contains_key(&ids::material(old_material))
    );
    assert!(
        third
            .frame
            .materials
            .contains_key(&ids::material(added_material))
    );
    assert_ne!(unchanged, changed);
    assert_eq!(
        second_storage, first_storage,
        "frame 2 must reuse frame 1 allocations"
    );
}

#[test]
fn typed_snapshots_match_cold_rgba_before_and_after_a_material_edit() {
    let mut warm = Rig::new();
    let mut world = world();
    let (drawn, unrelated) = (target(&mut world, 8), target(&mut world, 8));
    let (_, material) = quad(&mut world, [0.0, 1.0, 0.0, 1.0], 0.5);
    let mut images = Vec::new();
    for serial in 1..=3 {
        if serial == 3 {
            vector(&mut world, material, "_Tint", [0.0, 0.0, 1.0, 1.0]);
        }
        pipeline(&mut world, drawn, unrelated, [0.0, 0.0, 0.0, 1.0]);
        let typed = GraphicsSnapshot::take_with_materials(&mut world, []).unwrap();
        let mut found = adapt(&mut warm, &typed);
        let mut cold = Rig::new();
        let mut expected = adapt(&mut cold, &typed);
        let pixels = rgba(&mut warm, &mut found, drawn);
        assert_eq!(pixels, rgba(&mut cold, &mut expected, drawn));
        images.push(pixels);
        warm.adapter.recycle_frame(found);
    }
    assert_eq!(images[0], images[1]);
    assert_ne!(images[1], images[2]);
}
