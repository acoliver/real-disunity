//! Renderers that a script's drawing lists map are reused from one update to the next like the
//! ones the cameras map.

use glam::{Mat4, Vec3};
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, OffscreenWork, PropertyValue, RendererListDesc,
};

use super::super::super::frame::{
    Adapted, FrameStorage, MaterialCache, Report, Settings, adapt_retained,
};
use super::super::stable_ids::reordered;
use super::{
    FORWARD, draw, drawing, lists, meshes, placed, placed_with_rendering_mask, scene, shaders,
    snapshot, with_modes, world,
};

const RENDERERS: u8 = 6;

fn bump_renderer_revision(snapshot: &mut GraphicsSnapshot, index: usize) {
    let revisions = snapshot.renderer_revisions.make_mut();
    revisions[index] = revisions[index].saturating_add(1);
    let content_revisions = snapshot.renderer_content_revisions.make_mut();
    content_revisions[index] = content_revisions[index].saturating_add(1);
}

/// Renderers on layers 0 and 1 drawn by a forward list under a cull that keeps every layer.
fn listed() -> GraphicsSnapshot {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for number in 0..RENDERERS {
        let at = Vec3::new(f32::from(number), 0.0, 0.0);
        placed(
            &mut world,
            (u64::from(number), number % 2, at),
            &[lit],
            None,
        );
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    snapshot(&mut world)
}

fn adapt_with(current: &GraphicsSnapshot, storage: &mut FrameStorage) -> Adapted {
    adapt_cached(current, storage, None)
}

fn adapt_cached(
    current: &GraphicsSnapshot,
    storage: &mut FrameStorage,
    materials: Option<&mut MaterialCache>,
) -> Adapted {
    adapt_retained(
        current.into(),
        (&with_modes(current)).into(),
        &Settings::default(),
        (false, None),
        storage,
        materials,
    )
}

/// Adapts `current` through `storage`, checks the frame against an adapt that keeps nothing from
/// an earlier update, and recycles the frame like the adapter does. Returns the report.
fn step(storage: &mut FrameStorage, current: &GraphicsSnapshot) -> Report {
    step_of(storage, current, usize::from(RENDERERS))
}

/// [`step`] for a scene that draws `renderers` renderers.
fn step_of(storage: &mut FrameStorage, current: &GraphicsSnapshot, renderers: usize) -> Report {
    let fresh = adapt_with(current, &mut FrameStorage::uncached());
    let retained = adapt_with(current, storage);
    assert_eq!(
        crate::offscreen::frame::canonical(&retained.frame),
        crate::offscreen::frame::canonical(&fresh.frame)
    );
    assert_eq!(retained.report.lists.drawn, fresh.report.lists.drawn);
    assert_eq!(retained.frame.renderers.len(), renderers);
    storage.recycle(retained.frame, retained.placements);
    let report = retained.report;
    let by_reason = report.remap_new
        + report.remap_view
        + report.remap_mesh
        + report.remap_slots
        + report.remap_readings;
    assert_eq!(by_reason, report.renderer_remaps, "remaps split by reason");
    assert_eq!(report.renderers_reused + report.renderer_remaps, renderers);
    report
}

#[test]
fn listed_renderers_are_mapped_from_scratch_once_and_reused_after() {
    let current = listed();
    let mut storage = FrameStorage::default();
    let first = step(&mut storage, &current);
    assert_eq!(first.renderer_remaps, usize::from(RENDERERS));
    let second = step(&mut storage, &current);
    assert_eq!(second.renderer_remaps, 0);
    assert_eq!(second.per_draw_builds, 0);
}

#[test]
fn a_moved_listed_renderer_is_not_mapped_from_scratch() {
    let current = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut moved = current.clone();
    moved.renderers.make_mut()[3].local_to_world[13] = 5.0;
    moved.renderer_revisions.make_mut()[3] += 1;
    let after = step(&mut storage, &moved);
    assert_eq!(after.renderer_remaps, 0);
    assert_eq!(after.per_draw_builds, 1);
}

#[test]
fn a_listed_renderer_that_changes_is_mapped_again_alone() {
    let current = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    changed.renderers.make_mut()[2].render_queue = Some(2100);
    bump_renderer_revision(&mut changed, 2);
    let after = step(&mut storage, &changed);
    assert_eq!(after.renderer_remaps, 1);
}

#[test]
fn an_unchanged_scene_reuses_every_renderer_and_keeps_the_cache() {
    let current = listed();
    let mut storage = FrameStorage::default();
    let first = step(&mut storage, &current);
    assert_eq!(first.renderers_reused, 0);
    assert_eq!(first.remap_new, usize::from(RENDERERS));
    assert_eq!(
        first.renderer_cache_dropped, 0,
        "nothing was cached to drop"
    );
    assert_eq!(
        (first.renderer_cache_prev, first.renderer_cache_now),
        (0, usize::from(RENDERERS))
    );
    let second = step(&mut storage, &current);
    assert_eq!(second.renderers_reused, usize::from(RENDERERS));
    assert_eq!(second.renderer_remaps, 0);
    assert_eq!(second.renderer_cache_dropped, 0);
    assert_eq!(
        (second.renderer_cache_prev, second.renderer_cache_now),
        (usize::from(RENDERERS), usize::from(RENDERERS))
    );
}

#[test]
fn removing_a_renderer_drops_only_its_mapping_and_reports_both_counts() {
    let current = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let removed = reordered(&current, &[0, 1, 3, 4, 5]);
    let after = step_of(&mut storage, &removed, usize::from(RENDERERS - 1));
    assert_eq!(after.renderer_cache_dropped, 1);
    assert_eq!(after.renderer_cache_prev, usize::from(RENDERERS));
    assert_eq!(after.renderer_cache_now, usize::from(RENDERERS - 1));
    assert_eq!(after.renderers_reused, usize::from(RENDERERS - 1));
    assert_eq!(after.renderer_remaps, 0);
}

#[test]
fn a_changed_view_is_reported_as_the_reason_for_its_remap() {
    let current = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    changed.renderers.make_mut()[2].render_queue = Some(2100);
    bump_renderer_revision(&mut changed, 2);
    let after = step(&mut storage, &changed);
    assert_eq!(after.remap_view, 1);
    assert_eq!(after.renderer_remaps, 1);
    assert_eq!(after.renderers_reused, usize::from(RENDERERS) - 1);
    assert_eq!(after.renderer_cache_dropped, 0);
}

// Keep the cull indices and revisions identical. Changing queue order in the world changes the
// sorted draws without reordering the snapshot table or rewriting its revisions.
fn listed_pair(queues: [i32; 2]) -> GraphicsSnapshot {
    listed_pair_with_amount(queues, None)
}

fn listed_pair_with_amount(queues: [i32; 2], amount: Option<f32>) -> GraphicsSnapshot {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    if let Some(amount) = amount {
        super::super::support::set(
            &mut world,
            lit,
            PropertyValue::Float("_Amount".into(), amount),
        );
    }
    for (number, queue) in [0, 1].into_iter().zip(queues) {
        placed(&mut world, (number, 0, Vec3::ZERO), &[lit], Some(queue));
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let mut desc = drawing(&[FORWARD]);
    if let super::RendererListDesc::Draw { sorting, .. } = &mut desc {
        *sorting = 2;
    }
    draw(&mut world, desc);
    snapshot(&mut world)
}

// Renderer ids belong to the adapter. Resolve them against this frame, including dangling ids
// in the comparison so a stale list cannot pass by omitting a draw.
fn ordered_meshes(mapped: &Adapted) -> Vec<Option<(u64, usize)>> {
    let lists = super::lists(mapped);
    assert_eq!(lists.len(), 1);
    lists[0]
        .draws
        .iter()
        .map(|draw| {
            mapped
                .frame
                .renderers
                .get(&draw.renderer)
                .map(|renderer| (renderer.mesh.0, draw.slot))
        })
        .collect()
}

fn seeded_storage(first: &GraphicsSnapshot) -> FrameStorage {
    let mut storage = FrameStorage::default();
    let initial = adapt_with(first, &mut storage);
    assert_eq!(initial.report.lists.retained_misses.no_held, 1);
    assert_eq!(
        ordered_meshes(&initial),
        [Some((super::MESH, 0)), Some((super::MESH + 1, 0))]
    );
    storage.recycle(initial.frame, initial.placements);
    storage
}

#[test]
fn same_world_reuses_the_ordered_list() {
    let first = listed_pair([2000, 2100]);
    let mut storage = seeded_storage(&first);
    let again = adapt_with(&first, &mut storage);
    assert_eq!(
        ordered_meshes(&again),
        [Some((super::MESH, 0)), Some((super::MESH + 1, 0))]
    );
    assert_eq!(again.report.lists.retained_hits, 1);
}

#[test]
fn replacement_world_draws_in_its_own_queue_order() {
    let first = listed_pair([2000, 2100]);
    let replacement = listed_pair([2100, 2000]);
    assert_eq!(first.renderers.len(), 2);
    assert_eq!(replacement.renderers.len(), 2);
    for (a, b) in first.renderers.iter().zip(replacement.renderers.iter()) {
        let (world_a, slot_a, generation_a) = a.component.identity_parts();
        let (world_b, slot_b, generation_b) = b.component.identity_parts();
        assert_ne!(world_a, world_b);
        assert_eq!((slot_a, generation_a), (slot_b, generation_b));
        assert_eq!(a.materials, b.materials);
    }
    assert_eq!(first.renderer_sets[..], replacement.renderer_sets[..]);
    assert_eq!(
        first.renderer_revisions[..],
        replacement.renderer_revisions[..]
    );
    assert_eq!(
        first.renderer_content_revisions[..],
        replacement.renderer_content_revisions[..]
    );

    let mut storage = seeded_storage(&first);
    let fresh = adapt_with(&replacement, &mut FrameStorage::default());
    let expected = ordered_meshes(&fresh);
    assert_eq!(
        expected,
        [Some((super::MESH + 1, 0)), Some((super::MESH, 0))]
    );
    let recycled = adapt_with(&replacement, &mut storage);
    assert_eq!(
        ordered_meshes(&recycled),
        expected,
        "retained hits: {}",
        recycled.report.lists.retained_hits
    );
    assert_eq!(recycled.report.lists.retained_hits, 0);
}

fn listed_amounts(mapped: &Adapted) -> Vec<f32> {
    use worldrunner_render_program::properties::PropertyValue as MappedValue;

    let lists = super::lists(mapped);
    assert_eq!(lists.len(), 1);
    lists[0]
        .draws
        .iter()
        .map(|draw| {
            let renderer = &mapped.frame.renderers[&draw.renderer];
            // Queued variants get frame-local IDs. Resolve the material the draw actually uses.
            let id = draw
                .material
                .or_else(|| renderer.materials.get(draw.slot).copied())
                .expect("listed material");
            let material = &mapped.frame.materials[&id];
            match material.properties.values.get("_Amount") {
                Some(MappedValue::Float(value)) => *value,
                other => panic!("expected a float on the listed material, got {other:?}"),
            }
        })
        .collect()
}

#[test]
fn replacement_world_draws_with_its_own_material_values() {
    let first = listed_pair_with_amount([2000, 2100], Some(1.0));
    let replacement = listed_pair_with_amount([2100, 2000], Some(2.0));
    let id = first.renderers[0].materials[0].expect("lit material");
    assert_ne!(
        first.renderers[0].component.identity_parts().0,
        replacement.renderers[0].component.identity_parts().0
    );
    for snapshot in [&first, &replacement] {
        assert_eq!(snapshot.renderers.len(), 2);
        for renderer in snapshot.renderers.iter() {
            assert_eq!(renderer.materials, [Some(id)]);
        }
    }
    let a = &first.materials[&id];
    let b = &replacement.materials[&id];
    assert_eq!(a.generation, b.generation);
    assert_eq!(a.shader, b.shader);
    assert_eq!(first.shaders[&a.shader], replacement.shaders[&b.shader]);
    assert_eq!(
        with_modes(&first).shader_revisions,
        with_modes(&replacement).shader_revisions
    );
    assert_ne!(a.properties, b.properties);

    let mut storage = FrameStorage::default();
    let mut cache = MaterialCache::default();
    let initial = adapt_cached(&first, &mut storage, Some(&mut cache));
    let original = [Some((super::MESH, 0)), Some((super::MESH + 1, 0))];
    assert_eq!(ordered_meshes(&initial), original);
    assert_eq!(listed_amounts(&initial), [1.0, 1.0]);
    storage.recycle(initial.frame, initial.placements);

    let warm = adapt_cached(&first, &mut storage, Some(&mut cache));
    assert_eq!(warm.report.lists.retained_hits, 1);
    assert_eq!(warm.report.material_rebuilds, 0);
    assert_eq!(ordered_meshes(&warm), original);
    assert_eq!(listed_amounts(&warm), [1.0, 1.0]);
    storage.recycle(warm.frame, warm.placements);

    let cold = adapt_with(&replacement, &mut FrameStorage::default());
    let order = ordered_meshes(&cold);
    let amounts = listed_amounts(&cold);
    assert_eq!(order, [original[1], original[0]]);
    assert_eq!(amounts, [2.0, 2.0]);

    let recycled = adapt_cached(&replacement, &mut storage, Some(&mut cache));
    assert_eq!(recycled.report.lists.retained_hits, 0);
    assert_eq!(ordered_meshes(&recycled), order);
    assert_eq!(
        listed_amounts(&recycled),
        amounts,
        "material rebuilds: {}",
        recycled.report.material_rebuilds
    );
}

fn shadow_listed(light_mask: u32, renderer_mask: u32) -> GraphicsSnapshot {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed_with_rendering_mask(&mut world, (0, 0, Vec3::ZERO), &[lit], None, renderer_mask);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(
        &mut world,
        RendererListDesc::Shadow {
            cull: 5,
            light_index: 0,
            planes: Vec::new(),
            sphere: [0.0, 0.0, 0.0, 10.0],
            objects_filter: 0,
            projection: 2,
            light_rendering_layers: Some(light_mask),
        },
    );
    snapshot(&mut world)
}

fn shadow_step(storage: &mut FrameStorage, current: &GraphicsSnapshot, expected: &[(u64, usize)]) {
    let fresh = adapt_with(current, &mut FrameStorage::uncached());
    let retained = adapt_with(current, storage);
    assert_eq!(
        crate::offscreen::frame::canonical(&retained.frame),
        crate::offscreen::frame::canonical(&fresh.frame)
    );
    let listed = lists(&retained);
    if expected.is_empty() {
        assert!(listed.is_empty());
    } else {
        assert_eq!(meshes(&retained, listed[0]), expected);
    }
    storage.recycle(retained.frame, retained.placements);
}

#[test]
fn changing_shadow_light_and_renderer_masks_rebuilds_retained_lists() {
    let initial = shadow_listed(0b01, 0b01);
    let mut storage = FrameStorage::default();
    shadow_step(&mut storage, &initial, &[(0, 0)]);

    let mut changed_light = initial.clone();
    let work = changed_light.work.make_mut();
    let mask = work
        .iter_mut()
        .rev()
        .find_map(|entry| match entry {
            OffscreenWork::CreateRendererList {
                desc:
                    RendererListDesc::Shadow {
                        light_rendering_layers,
                        ..
                    },
                ..
            } => Some(light_rendering_layers),
            _ => None,
        })
        .expect("a shadow renderer list");
    *mask = Some(0b10);
    shadow_step(&mut storage, &changed_light, &[]);

    let mut changed_renderer = changed_light;
    changed_renderer.renderers.make_mut()[0].rendering_layer_mask = 0b10;
    bump_renderer_revision(&mut changed_renderer, 0);
    shadow_step(&mut storage, &changed_renderer, &[(0, 0)]);
}
