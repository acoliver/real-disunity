//! Script mesh draws the update before mapped are mapped again without cloning their pass
//! selectors or building their property layers again, and every input that changed maps as an
//! adapt that keeps nothing maps it. Every frame is checked against such an adapt.

use std::sync::Arc;

use glam::Mat4;
use worldrunner_render_program::unity::offscreen::frame::{ListDraw, Record};
use worldrunner_world_simulation::World;
use worldrunner_world_simulation::graphics::{
    DrawBatch, GraphicsSnapshot, OffscreenWork, ShaderProperties, TargetRef, TextureRef,
    WorldShader,
};

use super::super::frame::{Adapted, Available, FrameStorage, Settings, adapt_retained};
use super::support::{available, render_texture, snapshot, texture_slot, world};

const MESH: u64 = (1 << 41) + 5;
const TEXTURE: u64 = 77;

/// What a script draws: each draw's matrix column, its block and pass, and the instance count.
#[derive(Clone)]
struct Draw {
    column: f32,
    block: Option<ShaderProperties>,
    pass: i32,
    instances: u32,
}

fn plain(count: u16) -> Vec<Draw> {
    (0..count)
        .map(|number| Draw {
            column: f32::from(number),
            block: Some(block(1.0)),
            pass: -1,
            instances: 1,
        })
        .collect()
}

/// A block with one float and one stored texture.
fn block(value: f32) -> ShaderProperties {
    let mut block = ShaderProperties::default();
    block.floats.push(("_Value".into(), value));
    block
        .textures
        .push(("_Main".into(), texture_slot(TextureRef::Asset(TEXTURE))));
    block
}

fn scene_of(draws: &[Draw]) -> GraphicsSnapshot {
    let mut world: World = world();
    let shader = world
        .create_shader(WorldShader {
            name: "Hidden/Portrait".into(),
            source: None,
        })
        .unwrap();
    let material = world.create_material(shader).unwrap();
    let target = render_texture(&mut world, [8, 8]);
    world
        .record_offscreen(OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(target)],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        })
        .unwrap();
    for draw in draws {
        let mut matrix = Mat4::IDENTITY.to_cols_array();
        matrix[12] = draw.column;
        world
            .record_offscreen(OffscreenWork::DrawMesh {
                mesh: MESH,
                matrix,
                material,
                submesh: 0,
                pass: draw.pass,
                block: draw.block.clone().map(Box::new),
                instances: draw.instances,
            })
            .unwrap();
    }
    snapshot(&mut world)
}

fn ready(current: &GraphicsSnapshot, textures: &[u64]) -> Available {
    let mut ready = available(current, 2, textures);
    ready.meshes.insert(MESH);
    ready.sub_meshes.insert(MESH, vec![6]);
    ready
}

fn adapt_in(current: &GraphicsSnapshot, ready: &Available, storage: &mut FrameStorage) -> Adapted {
    adapt_retained(
        current.into(),
        ready.into(),
        &Settings::default(),
        (false, None),
        storage,
        None,
    )
}

fn list_draws(adapted: &Adapted) -> Vec<&ListDraw> {
    adapted
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Draws(list) => Some(list.draws.iter()),
            _ => None,
        })
        .flatten()
        .collect()
}

/// Adapts `current` through `storage` and through an adapt that keeps nothing, and requires the
/// same frame. The frame is recycled as the adapter does.
fn step(storage: &mut FrameStorage, current: &GraphicsSnapshot, ready: &Available) -> Adapted {
    let fresh = adapt_in(current, ready, &mut FrameStorage::uncached());
    let kept = adapt_in(current, ready, storage);
    assert_eq!(kept.frame, fresh.frame);
    assert!(!list_draws(&kept).is_empty());
    kept
}

fn recycle(storage: &mut FrameStorage, adapted: Adapted) {
    storage.recycle(adapted.frame, adapted.placements);
}

/// The allocations of the third update of `count` unchanged draws.
fn repeat_allocations(count: u16) -> u64 {
    let current = scene_of(&plain(count));
    let ready = ready(&current, &[TEXTURE]);
    let mut storage = FrameStorage::default();
    for _ in 0..2 {
        let warm = adapt_in(&current, &ready, &mut storage);
        recycle(&mut storage, warm);
    }
    let fresh = adapt_in(&current, &ready, &mut FrameStorage::uncached());
    let mut adapted = None;
    let measured = allocation_counter::measure(|| {
        adapted = Some(adapt_in(&current, &ready, &mut storage));
    });
    let adapted = adapted.unwrap();
    assert_eq!(adapted.frame, fresh.frame);
    assert_eq!(list_draws(&adapted).len(), usize::from(count) * 2);
    recycle(&mut storage, adapted);
    measured.count_total
}

/// A scene of `count` identical batch draws over one compute buffer, each with the pass tags
/// `tags` and one visible instance.
fn batch_scene(count: u16, tags: &[&str]) -> (GraphicsSnapshot, Available, super::gpu::Rig) {
    let mut world: World = world();
    let shader = world
        .create_shader(WorldShader {
            name: "Hidden/Portrait".into(),
            source: None,
        })
        .unwrap();
    let material = world.create_material(shader).unwrap();
    let target = render_texture(&mut world, [8, 8]);
    world
        .record_offscreen(OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(target)],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        })
        .unwrap();
    let buffer = world.create_compute_buffer(4, 4, 0).unwrap();
    let mut rig = super::gpu::Rig::new();
    let runtime_buffer = rig.runtime.create_buffer("batch", &[0; 16]).unwrap();
    let batch = DrawBatch {
        buffer,
        offset: 0,
        size: 16,
        metadata: vec![("_Tint".into(), 0), ("_Offset".into(), 4)].into(),
        visible: vec![0],
        pass_tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        layer: 0,
        list: 0,
        split_visibility_mask: 1,
        flags: 0,
    };
    for _ in 0..count {
        world
            .record_offscreen(OffscreenWork::DrawMeshBatch {
                mesh: MESH,
                material,
                submesh: 0,
                pass: -1,
                batch: batch.clone(),
            })
            .unwrap();
    }
    let current = snapshot(&mut world);
    let mut ready = ready(&current, &[TEXTURE]);
    ready.buffers.insert(buffer, runtime_buffer);
    for info in ready.shaders.values_mut() {
        let info = Arc::make_mut(info);
        info.light_modes = if tags.is_empty() {
            Vec::new()
        } else {
            vec!["ForwardBase".into()]
        };
        info.has_untagged = true;
    }
    (current, ready, rig)
}

/// The allocations of the third update of `count` unchanged batch draws with `tags`.
fn batch_allocations(count: u16, tags: &[&str]) -> u64 {
    let (current, ready, _rig) = batch_scene(count, tags);
    let mut storage = FrameStorage::default();
    for _ in 0..2 {
        let warm = adapt_in(&current, &ready, &mut storage);
        recycle(&mut storage, warm);
    }
    let fresh = adapt_in(&current, &ready, &mut FrameStorage::uncached());
    let mut adapted = None;
    let measured = allocation_counter::measure(|| {
        adapted = Some(adapt_in(&current, &ready, &mut storage));
    });
    let adapted = adapted.unwrap();
    assert_eq!(adapted.frame, fresh.frame);
    let note = format!(
        "batch draw: Hidden/Portrait [{}] properties _Tint,_Offset",
        tags.join("+")
    );
    assert_eq!(adapted.report.notes.get(&note), Some(&usize::from(count)));
    assert_eq!(adapted.report.notes, fresh.report.notes);
    let pass_count = if tags.is_empty() { 2 } else { 1 };
    assert_eq!(list_draws(&adapted).len(), usize::from(count) * pass_count);
    recycle(&mut storage, adapted);
    measured.count_total
}

fn assert_batch_growth(name: &str, tags: &[&str]) {
    let small = batch_allocations(16, tags);
    let large = batch_allocations(64, tags);
    eprintln!("{name} batch allocations: {small} at 16 draws, {large} at 64");
    assert!(
        large <= small + 8,
        "{name} allocations grew from {small} at 16 draws to {large} at 64"
    );
}

#[test]
fn repeated_draws_cost_no_more_than_their_records() {
    repeat_allocations(64);
    let small = repeat_allocations(16);
    let large = repeat_allocations(64);
    eprintln!("mesh draw allocations: {small} at 16 draws, {large} at 64");
    assert!(
        large <= small + 8,
        "allocations grew from {small} at 16 draws to {large} at 64"
    );
}

#[test]
fn repeated_batch_draws_cost_no_more_than_their_records() {
    assert_batch_growth("untagged", &[]);
}

#[test]
fn repeated_tagged_batch_draws_cost_no_more_than_their_records() {
    assert_batch_growth("tagged", &["ForwardBase"]);
}

#[test]
fn repeated_draws_share_their_pass_selectors_and_layers_with_the_update_before() {
    let current = scene_of(&plain(4));
    let ready = ready(&current, &[TEXTURE]);
    let mut storage = FrameStorage::default();
    let first = step(&mut storage, &current, &ready);
    let before: Vec<_> = list_draws(&first)
        .iter()
        .map(|draw| Arc::clone(&draw.pass))
        .collect();
    recycle(&mut storage, first);
    let second = step(&mut storage, &current, &ready);
    let after = list_draws(&second);
    assert_eq!(after.len(), before.len());
    for (draw, pass) in after.iter().zip(&before) {
        assert!(Arc::ptr_eq(&draw.pass, pass));
    }
    let renderers = second.frame.renderers.len();
    assert_eq!(renderers, 4);
}

/// An edit of an update's draws, named by the test case it makes.
type DrawsEdit = fn(&mut Vec<Draw>);

#[test]
fn a_draw_that_changed_maps_as_an_uncached_adapt_does() {
    let edits: [(&str, DrawsEdit); 4] = [
        ("moved", |draws| draws[1].column = 9.0),
        ("block value", |draws| draws[2].block = Some(block(3.0))),
        ("pass", |draws| draws[0].pass = 0),
        ("instances", |draws| draws[3].instances = 5),
    ];
    for (name, edit) in edits {
        let mut draws = plain(4);
        let current = scene_of(&draws);
        let ready = ready(&current, &[TEXTURE]);
        let mut storage = FrameStorage::default();
        for _ in 0..3 {
            let adapted = step(&mut storage, &current, &ready);
            recycle(&mut storage, adapted);
        }
        edit(&mut draws);
        let changed = scene_of(&draws);
        let adapted = step(&mut storage, &changed, &ready);
        let unchanged = adapt_in(&current, &ready, &mut FrameStorage::uncached());
        assert_ne!(adapted.frame, unchanged.frame, "{name} changed nothing");
        recycle(&mut storage, adapted);
    }
}

#[test]
fn a_block_texture_that_becomes_unavailable_maps_as_an_uncached_adapt_does() {
    let current = scene_of(&plain(3));
    let with = ready(&current, &[TEXTURE]);
    let without = ready(&current, &[]);
    let mut storage = FrameStorage::default();
    for _ in 0..3 {
        let adapted = step(&mut storage, &current, &with);
        recycle(&mut storage, adapted);
    }
    let kept = step(&mut storage, &current, &without);
    let before = adapt_in(&current, &with, &mut FrameStorage::uncached());
    assert_ne!(kept.frame.renderers, before.frame.renderers);
    recycle(&mut storage, kept);
    let back = step(&mut storage, &current, &with);
    recycle(&mut storage, back);
}

#[test]
fn a_property_edit_in_the_block_keeps_the_frame_equal_to_an_uncached_adapt() {
    let mut draws = plain(2);
    let mut edited = block(1.0);
    edited.floats.clear();
    edited.floats.push(("_Other".into(), 2.0));
    draws[1].block = Some(edited);
    let current = scene_of(&draws);
    let ready = ready(&current, &[TEXTURE]);
    let mut storage = FrameStorage::default();
    for _ in 0..3 {
        let adapted = step(&mut storage, &current, &ready);
        recycle(&mut storage, adapted);
    }
}
