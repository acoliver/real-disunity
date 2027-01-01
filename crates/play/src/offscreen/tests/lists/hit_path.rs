//! A renderer the update before mapped and nothing changed for is taken from the cache without
//! building its slots again or putting another entry in its place in the frame, and a renderer
//! whose mapping an uncached adapt would change is mapped again. Every frame is checked against
//! an adapt that keeps nothing.

use glam::{Mat4, Vec3};
use worldrunner_render_program::ids::RendererId;
use worldrunner_world_simulation::graphics::GraphicsSnapshot;

use super::super::super::frame::{Adapted, Available, FrameStorage, Settings, adapt_retained};
use super::{FORWARD, MESH, draw, drawing, placed, scene, shaders, snapshot, with_modes, world};

/// Renderers of the given specs, drawn by a forward list under a cull that keeps every layer. A
/// spec is one renderer: its slots as indexes of the scene's shaders (`None` for an empty slot) and
/// its render queue.
fn bump_renderer_revision(snapshot: &mut GraphicsSnapshot, index: usize) {
    let revisions = snapshot.renderer_revisions.make_mut();
    revisions[index] = revisions[index].saturating_add(1);
    let content_revisions = snapshot.renderer_content_revisions.make_mut();
    content_revisions[index] = content_revisions[index].saturating_add(1);
}

fn scene_of(specs: &[(Vec<Option<usize>>, Option<i32>)]) -> GraphicsSnapshot {
    let mut world = world();
    let materials = shaders(&mut world);
    for (number, (slots, queue)) in specs.iter().enumerate() {
        let number = u64::try_from(number).unwrap();
        let at = Vec3::new(f32::from(u16::try_from(number).unwrap()), 0.0, 0.0);
        let held: Vec<_> = slots
            .iter()
            .map(|slot| slot.map(|at| materials[at]))
            .collect();
        // `placed` gives each slot a material; empty slots are cleared in the view below.
        let filled: Vec<_> = held
            .iter()
            .map(|slot| slot.unwrap_or(materials[0]))
            .collect();
        placed(&mut world, (number, 0, at), &filled, *queue);
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    let mut current = snapshot(&mut world);
    for (view, (slots, _)) in current.renderers.make_mut().iter_mut().zip(specs) {
        for (slot, held) in view.materials.iter_mut().zip(slots) {
            if held.is_none() {
                *slot = None;
            }
        }
    }
    current
}

fn plain(renderers: usize) -> Vec<(Vec<Option<usize>>, Option<i32>)> {
    (0..renderers)
        .map(|_| (vec![Some(0), Some(0)], None))
        .collect()
}

fn adapt_in(
    current: &GraphicsSnapshot,
    available: &Available,
    storage: &mut FrameStorage,
) -> Adapted {
    adapt_retained(
        current.into(),
        available.into(),
        &Settings::default(),
        (false, None),
        storage,
        None,
    )
}

/// Adapts `current` through `storage` and through an adapt that keeps nothing, requires the same
/// frame, recycles the retained one like the adapter does and returns its report.
fn step(
    storage: &mut FrameStorage,
    current: &GraphicsSnapshot,
    edit: impl Fn(&mut Available),
) -> crate::offscreen::frame::Report {
    let mut available = with_modes(current);
    edit(&mut available);
    let fresh = adapt_in(current, &available, &mut FrameStorage::uncached());
    let retained = adapt_in(current, &available, storage);
    assert_eq!(
        crate::offscreen::frame::canonical(&retained.frame),
        crate::offscreen::frame::canonical(&fresh.frame)
    );
    assert_eq!(
        retained.report.renderers_skipped,
        fresh.report.renderers_skipped
    );
    storage.recycle(retained.frame, retained.placements);
    retained.report
}

#[test]
fn a_hit_leaves_the_frame_entries_in_place() {
    let current = scene_of(&plain(6));
    let mut storage = FrameStorage::default();
    step(&mut storage, &current, |_| {});
    let second = step(&mut storage, &current, |_| {});
    assert_eq!(second.renderer_remaps, 0);
    let third = step(&mut storage, &current, |_| {});
    assert_eq!(third.renderers_reused, 6);
    assert_eq!(third.renderer_entries_replaced, 0);
}

#[test]
fn a_moved_renderer_replaces_only_its_own_entry() {
    let current = scene_of(&plain(6));
    let mut storage = FrameStorage::default();
    for _ in 0..3 {
        step(&mut storage, &current, |_| {});
    }
    let mut moved = current.clone();
    moved.renderers.make_mut()[3].local_to_world[13] = 5.0;
    moved.renderer_revisions.make_mut()[3] += 1;
    let after = step(&mut storage, &moved, |_| {});
    assert_eq!(after.renderer_remaps, 0);
    assert_eq!(after.renderer_entries_replaced, 1);
}

/// The allocations of the third adapt of an unchanged scene of `renderers` renderers.
fn hit_allocations(renderers: usize) -> u64 {
    let current = scene_of(&plain(renderers));
    let available = with_modes(&current);
    let mut storage = FrameStorage::default();
    for _ in 0..2 {
        let warm = adapt_in(&current, &available, &mut storage);
        storage.recycle(warm.frame, warm.placements);
    }
    let fresh = adapt_in(&current, &available, &mut FrameStorage::uncached());
    let mut adapted = None;
    let measured = allocation_counter::measure(|| {
        adapted = Some(adapt_in(&current, &available, &mut storage));
    });
    let adapted = adapted.unwrap();
    assert_eq!(adapted.frame, fresh.frame);
    assert_eq!(adapted.frame.renderers.len(), renderers);
    assert_eq!(adapted.report.renderers_reused, renderers);
    storage.recycle(adapted.frame, adapted.placements);
    measured.count_total
}

#[test]
fn a_hit_allocates_nothing_per_renderer() {
    const SLACK: u64 = 24;
    // Process-wide scratch settles on the first large scene.
    hit_allocations(64);
    let small = hit_allocations(16);
    let large = hit_allocations(64);
    eprintln!("hit allocations: {small} at 16 renderers, {large} at 64");
    assert!(
        large <= small + SLACK,
        "allocations grew from {small} at 16 renderers to {large} at 64"
    );
}

/// Adapts `specs` three times, then again with `edit` applied to what the host has available,
/// and returns the report of the last, whose frame matched an adapt that keeps nothing.
fn after_edit(
    specs: &[(Vec<Option<usize>>, Option<i32>)],
    edit: impl Fn(&mut Available),
) -> crate::offscreen::frame::Report {
    let current = scene_of(specs);
    let mut storage = FrameStorage::default();
    for _ in 0..3 {
        step(&mut storage, &current, |_| {});
    }
    step(&mut storage, &current, edit)
}

#[test]
fn a_trailing_slot_whose_material_becomes_unavailable_maps_again() {
    let specs = vec![
        (vec![Some(0), Some(1)], None),
        (vec![Some(0), Some(0)], None),
    ];
    let report = after_edit(&specs, |available| {
        let unlit = *available
            .shaders
            .keys()
            .nth(1)
            .expect("the scene's second shader");
        available.shaders.remove(&unlit);
    });
    assert_eq!(report.renderer_remaps, 1);
    assert_eq!(report.remap_slots, 1);
}

#[test]
fn a_gap_before_a_drawn_slot_leaves_the_renderer_out_as_an_uncached_adapt_does() {
    let specs = vec![
        (vec![Some(1), Some(0)], None),
        (vec![Some(0), Some(0)], None),
    ];
    let report = after_edit(&specs, |available| {
        let unlit = *available
            .shaders
            .keys()
            .nth(1)
            .expect("the scene's second shader");
        available.shaders.remove(&unlit);
    });
    assert_eq!(report.renderer_remaps, 1);
    assert_eq!(report.renderers_skipped.values().sum::<usize>(), 1);
}

#[test]
fn a_renderer_whose_every_material_becomes_unavailable_is_skipped() {
    let specs = vec![(vec![Some(1)], None), (vec![Some(0), Some(0)], None)];
    let report = after_edit(&specs, |available| {
        let unlit = *available
            .shaders
            .keys()
            .nth(1)
            .expect("the scene's second shader");
        available.shaders.remove(&unlit);
    });
    assert_eq!(report.renderer_remaps, 1);
}

#[test]
fn a_mesh_that_is_no_longer_available_maps_again_and_is_left_out() {
    let report = after_edit(&plain(4), |available| {
        available.meshes.remove(&(MESH + 2));
    });
    assert_eq!(report.renderer_remaps, 1);
    assert_eq!(report.remap_mesh, 1);
}

#[test]
fn a_gap_that_opens_in_a_view_maps_again() {
    let current = scene_of(&plain(4));
    let mut storage = FrameStorage::default();
    for _ in 0..3 {
        step(&mut storage, &current, |_| {});
    }
    let mut edited = current.clone();
    edited.renderers.make_mut()[1].materials[0] = None;
    bump_renderer_revision(&mut edited, 1);
    let report = step(&mut storage, &edited, |_| {});
    assert_eq!(report.renderer_remaps, 1);
    let mut replaced = current;
    replaced.renderers.make_mut()[1].materials[1] = replaced.renderers[0].materials[0];
    // Twice, so that its revision differs from the one `edited` was given.
    bump_renderer_revision(&mut replaced, 1);
    bump_renderer_revision(&mut replaced, 1);
    let report = step(&mut storage, &replaced, |_| {});
    assert!(report.renderer_remaps >= 1);
}

#[test]
fn queued_material_ids_renumbered_between_updates_map_as_an_uncached_adapt_does() {
    let specs: Vec<(Vec<Option<usize>>, Option<i32>)> = vec![
        (vec![Some(0)], None),
        (vec![Some(0)], Some(2100)),
        (vec![Some(2)], Some(2100)),
    ];
    let current = scene_of(&specs);
    let mut storage = FrameStorage::default();
    for _ in 0..3 {
        step(&mut storage, &current, |_| {});
    }
    // The first renderer now takes a queue of its own, so the queued variants after it are
    // numbered one later, though their own views are unchanged.
    let mut edited = current.clone();
    edited.renderers.make_mut()[0].render_queue = Some(2200);
    bump_renderer_revision(&mut edited, 0);
    let report = step(&mut storage, &edited, |_| {});
    assert_eq!(report.renderer_remaps, 3);
    // And back again.
    let report = step(&mut storage, &current, |_| {});
    assert_eq!(report.renderer_remaps, 3);
    // Swapped in order.
    let mut swapped = current;
    swapped.renderers.make_mut().swap(1, 2);
    swapped.renderer_revisions.make_mut().swap(1, 2);
    swapped.renderer_content_revisions.make_mut().swap(1, 2);
    step(&mut storage, &swapped, |_| {});
    step(&mut storage, &swapped, |_| {});
}

#[test]
fn renderer_ids_stay_the_snapshot_indexes() {
    let current = scene_of(&plain(3));
    let mut storage = FrameStorage::default();
    step(&mut storage, &current, |_| {});
    let available = with_modes(&current);
    let adapted = adapt_in(&current, &available, &mut storage);
    let ids: Vec<_> = adapted.frame.renderers.keys().copied().collect();
    assert_eq!(ids, [RendererId(0), RendererId(1), RendererId(2)]);
}
