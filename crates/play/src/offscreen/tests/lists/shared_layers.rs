//! A renderer the update before mapped keeps its property layers: the update after shares the
//! same allocations instead of copying them, and a renderer that only moved gets a new per-draw
//! layer under the block layers it already had.

use std::collections::BTreeMap;

use glam::{Mat4, Vec3};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Renderer};
use worldrunner_world_simulation::graphics::GraphicsSnapshot;

use super::super::super::frame::FrameStorage;
use super::item_allocs::adapt_with;
use super::{placed, scene, shaders, snapshot, world};

/// `renderers` renderers of two slots each, the first `first_at` along x, under a cull that keeps
/// every layer.
fn scene_of(renderers: u8, first_at: f32) -> GraphicsSnapshot {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for number in 0..renderers {
        let x = if number == 0 {
            first_at
        } else {
            f32::from(number)
        };
        placed(
            &mut world,
            (u64::from(number), number % 2, Vec3::new(x, 0.0, 0.0)),
            &[lit, lit],
            None,
        );
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    snapshot(&mut world)
}

/// The addresses of the layers `renderer` holds. Equal addresses are one allocation; this reads
/// through the handle to the layer, so it says the same of owned and of shared layers.
fn layer_addresses(renderer: &Renderer) -> [usize; 3] {
    let block: &PropertyLayer = &renderer.block;
    let slot_blocks: &BTreeMap<usize, PropertyLayer> = &renderer.slot_blocks;
    let per_draw: &PropertyLayer = &renderer.per_draw;
    [
        std::ptr::from_ref(block) as usize,
        std::ptr::from_ref(slot_blocks) as usize,
        std::ptr::from_ref(per_draw) as usize,
    ]
}

#[test]
fn unchanged_renderers_share_their_layers_with_the_update_before() {
    let current = scene_of(6, 0.0);
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let second = adapt_with(&current, &mut storage);
    let fresh = adapt_with(&current, &mut FrameStorage::uncached());
    assert_eq!(second.frame, fresh.frame);
    assert_eq!(second.frame.renderers.len(), 6);
    for (id, renderer) in &second.frame.renderers {
        let before = &first.frame.renderers[id];
        assert_eq!(
            layer_addresses(renderer),
            layer_addresses(before),
            "renderer {id:?}"
        );
    }
}

#[test]
fn a_moved_renderer_keeps_its_block_layers_and_gets_a_new_per_draw_layer() {
    let mut storage = FrameStorage::default();
    let first = adapt_with(&scene_of(6, 0.0), &mut storage);
    let second = adapt_with(&scene_of(6, 5.5), &mut storage);
    // Renderer ids follow each renderer's component, so pick the renderers out by their meshes,
    // which `scene_of` numbers in placement order.
    let moved = 0;
    let [block, slot_blocks, per_draw] = layer_addresses(by_number(&first.frame, moved));
    let [block_now, slot_blocks_now, per_draw_now] =
        layer_addresses(by_number(&second.frame, moved));
    assert_eq!(block_now, block);
    assert_eq!(slot_blocks_now, slot_blocks);
    assert_ne!(per_draw_now, per_draw);
    assert_ne!(
        by_number(&second.frame, moved).per_draw,
        by_number(&first.frame, moved).per_draw
    );
    // The renderers that stayed put share all three.
    for number in 1..6 {
        assert_eq!(
            layer_addresses(by_number(&second.frame, number)),
            layer_addresses(by_number(&first.frame, number)),
            "renderer {number}"
        );
    }
}

/// The allocations of the second adapt of an unchanged scene of `renderers` renderers.
fn cached_adapt_allocations(renderers: u8) -> u64 {
    let current = scene_of(renderers, 0.0);
    let mut storage = FrameStorage::default();
    for _ in 0..2 {
        let warm = adapt_with(&current, &mut storage);
        storage.recycle(warm.frame, warm.placements);
    }
    let mut adapted = None;
    let measured = allocation_counter::measure(|| {
        adapted = Some(adapt_with(&current, &mut storage));
    });
    let adapted = adapted.unwrap();
    assert_eq!(adapted.frame.renderers.len(), usize::from(renderers));
    storage.recycle(adapted.frame, adapted.placements);
    measured.count_total
}

#[test]
fn a_cached_adapt_allocates_no_layer_copies_per_renderer() {
    const SLACK: u64 = 24;
    // Process-wide scratch settles on the first large scene.
    cached_adapt_allocations(64);
    let small = cached_adapt_allocations(16);
    let large = cached_adapt_allocations(64);
    assert!(
        large <= small + SLACK,
        "allocations grew from {small} at 16 renderers to {large} at 64"
    );
}

/// The renderer `scene_of` placed `number`th, found by its mesh: meshes are numbered in placement
/// order, while renderer ids are not.
fn by_number(frame: &OffscreenFrame, number: usize) -> &Renderer {
    let mut renderers: Vec<&Renderer> = frame.renderers.values().collect();
    renderers.sort_by_key(|renderer| renderer.mesh);
    renderers[number]
}
