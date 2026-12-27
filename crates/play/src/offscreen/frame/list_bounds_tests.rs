//! Retained list invalidation when resident mesh boxes change.

use std::sync::Arc;

use glam::{Mat4, Vec3};
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork};

use super::super::bounds::Bounds;
use super::super::tests::support::{snapshot, world};
use super::{Adapted, FrameStorage, Settings, adapt_retained};
use crate::offscreen::tests::lists::{
    FORWARD, MESH, draw, drawing, placed, scene, shaders, with_modes,
};

fn adapt(
    current: &GraphicsSnapshot,
    storage: &mut FrameStorage,
    bounds: &[(u64, Bounds)],
) -> Adapted {
    let mut available = with_modes(current);
    for (id, bounds) in bounds {
        available.bounds.insert(*id, *bounds);
    }
    adapt_available(current, storage, &available)
}

fn adapt_available(
    current: &GraphicsSnapshot,
    storage: &mut FrameStorage,
    available: &super::Available,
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

fn adapt_resident(
    current: &GraphicsSnapshot,
    storage: &mut FrameStorage,
    residency: &super::super::residency::Residency,
) -> Adapted {
    let available = with_modes(current);
    let wanted = [MESH, MESH + 1].into_iter().collect();
    let assets = super::super::residency::FrameAssets::resident(&available, residency, &wanted);
    adapt_retained(
        current.into(),
        assets,
        &Settings::default(),
        (false, None),
        storage,
        None,
    )
}

fn box_at(x: f32) -> Bounds {
    Bounds {
        min: [x - 0.5, -0.5, -0.5],
        max: [x + 0.5, 0.5, 0.5],
    }
}

fn list(adapted: &Adapted) -> Arc<worldrunner_render_program::unity::offscreen::frame::DrawList> {
    adapted
        .frame
        .records
        .iter()
        .find_map(|record| match record {
            worldrunner_render_program::unity::offscreen::frame::Record::Draws(list) => {
                Some(Arc::clone(list))
            }
            _ => None,
        })
        .unwrap()
}

fn frame(planes: Vec<[f32; 4]>) -> GraphicsSnapshot {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    placed(&mut world, (1, 0, Vec3::X), &[lit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    let mut current = snapshot(&mut world);
    for work in current.work.make_mut() {
        if let OffscreenWork::Cull { planes: held, .. } = work {
            *held = planes.clone();
        }
    }
    current
}

fn cold_equal(adapted: &Adapted, current: &GraphicsSnapshot, bounds: &[(u64, Bounds)]) {
    let mut available = with_modes(current);
    available.bounds.extend(bounds.iter().copied());
    cold_equal_available(adapted, current, &available);
}

fn cold_equal_available(
    adapted: &Adapted,
    current: &GraphicsSnapshot,
    available: &super::Available,
) {
    let cold = adapt_available(current, &mut FrameStorage::uncached(), available);
    assert_eq!(
        super::canonical(&adapted.frame),
        super::canonical(&cold.frame)
    );
}

#[test]
fn changed_mesh_box_updates_cull_and_camera_list() {
    let current = frame(vec![[1.0, 0.0, 0.0, 0.0]]);
    let old = [(MESH, box_at(0.0)), (MESH + 1, box_at(1.0))];
    let moved = [(MESH, box_at(-20.0)), (MESH + 1, box_at(1.0))];
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage, &old);
    assert_eq!(first.report.lists.retained_misses.no_held, 1);
    assert_eq!(first.report.lists.retained_misses.total(), 1);
    let held = list(&first);
    let held_cull = Arc::clone(&storage.retained_culls[&5].culled);
    storage.recycle(first.frame, first.placements);
    let next = adapt(&current, &mut storage, &moved);
    assert_eq!(next.report.lists.retained_misses.context, 1);
    assert_eq!(next.report.lists.retained_misses.total(), 1);
    assert!(
        !Arc::ptr_eq(&held, &list(&next)),
        "the camera list is rebuilt"
    );
    assert!(
        !Arc::ptr_eq(&held_cull, &storage.retained_culls[&5].culled),
        "the cull is recomputed"
    );
    cold_equal(&next, &current, &moved);
}

#[test]
fn changed_box_same_plane_sides_updates_cull_and_reuses_camera_list() {
    let current = frame(vec![[1.0, 0.0, 0.0, 10.0]]);
    let old = [(MESH, box_at(0.0)), (MESH + 1, box_at(1.0))];
    let changed = [(MESH, box_at(2.0)), (MESH + 1, box_at(1.0))];
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage, &old);
    let held = list(&first);
    let held_cull = Arc::clone(&storage.retained_culls[&5].culled);
    storage.recycle(first.frame, first.placements);
    let next = adapt(&current, &mut storage, &changed);
    assert!(
        Arc::ptr_eq(&held_cull, &storage.retained_culls[&5].culled),
        "the cull keeps the same renderer set"
    );
    assert_eq!(
        storage.retained_culls[&5].mesh_bounds,
        vec![
            super::super::residency::bounds_bits(Some(&changed[0].1)),
            super::super::residency::bounds_bits(Some(&changed[1].1)),
        ]
    );
    assert!(
        Arc::ptr_eq(&held, &list(&next)),
        "the camera list is reused"
    );
    assert_eq!(next.report.lists.retained_hits, 1);
    cold_equal(&next, &current, &changed);
}

#[test]
fn unused_mesh_box_change_keeps_cull_and_list_hits() {
    let current = frame(vec![[1.0, 0.0, 0.0, 10.0]]);
    let old = [
        (MESH, box_at(0.0)),
        (MESH + 1, box_at(1.0)),
        (MESH + 99, box_at(0.0)),
    ];

    let changed = [
        (MESH, box_at(0.0)),
        (MESH + 1, box_at(1.0)),
        (MESH + 99, box_at(99.0)),
    ];
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage, &old);
    let held = list(&first);
    let held_cull = Arc::clone(&storage.retained_culls[&5].culled);
    storage.recycle(first.frame, first.placements);
    let next = adapt(&current, &mut storage, &changed);
    assert!(Arc::ptr_eq(&held, &list(&next)));
    assert!(Arc::ptr_eq(&held_cull, &storage.retained_culls[&5].culled));
    assert_eq!(next.report.lists.retained_hits, 1);
    cold_equal(&next, &current, &changed);
}

#[test]
fn resident_bounds_compare_candidates_and_advance_the_held_counter() {
    use super::super::residency::{Residency, Stored};

    let current = frame(vec![[1.0, 0.0, 0.0, 10.0]]);
    let stored = Stored {
        generation: 1,
        sampler_generation: 0,
        usable: true,
        empty: false,
        last_named: 1,
    };
    let initial = [(MESH, box_at(0.0)), (MESH + 1, box_at(1.0))];
    let mut residency = Residency::default();
    for (id, bounds) in initial {
        residency.store_mesh(id, stored, Some(bounds), vec![6]);
    }
    let mut storage = FrameStorage::default();
    let first = adapt_resident(&current, &mut storage, &residency);
    let held = Arc::clone(&storage.retained_culls[&5].culled);
    assert_eq!(
        storage.retained_culls[&5].box_changes,
        Some(residency.box_changes)
    );
    storage.recycle(first.frame, first.placements);

    let equal = adapt_resident(&current, &mut storage, &residency);
    assert!(Arc::ptr_eq(&held, &storage.retained_culls[&5].culled));
    assert_eq!(equal.report.lists.retained_hits, 1);
    cold_equal(&equal, &current, &initial);
    storage.recycle(equal.frame, equal.placements);

    let changed = box_at(2.0);
    residency.store_mesh(MESH, stored, Some(changed), vec![6]);
    let next = adapt_resident(&current, &mut storage, &residency);
    assert!(Arc::ptr_eq(&held, &storage.retained_culls[&5].culled));
    assert_eq!(
        storage.retained_culls[&5].mesh_bounds,
        vec![
            super::super::residency::bounds_bits(Some(&changed)),
            super::super::residency::bounds_bits(Some(&initial[1].1)),
        ]
    );
    assert_eq!(
        storage.retained_culls[&5].box_changes,
        Some(residency.box_changes)
    );
    cold_equal(&next, &current, &[(MESH, changed), initial[1]]);
    storage.recycle(next.frame, next.placements);

    let current_counter = residency.box_changes;
    residency.store_mesh(MESH + 99, stored, Some(box_at(99.0)), vec![6]);
    assert!(residency.box_changes > current_counter);
    let moved_counter = adapt_resident(&current, &mut storage, &residency);
    assert!(Arc::ptr_eq(&held, &storage.retained_culls[&5].culled));
    assert_eq!(
        storage.retained_culls[&5].box_changes,
        Some(residency.box_changes)
    );
    assert_eq!(moved_counter.report.lists.retained_hits, 1);
    cold_equal(&moved_counter, &current, &[(MESH, changed), initial[1]]);
}

#[test]
fn renderer_revision_change_counts_one_candidate_revision_miss() {
    let mut current = frame(vec![[1.0, 0.0, 0.0, 10.0]]);
    let bounds = [(MESH, box_at(0.0)), (MESH + 1, box_at(1.0))];
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage, &bounds);
    storage.recycle(first.frame, first.placements);
    current.renderer_revisions.make_mut()[0] += 1;
    let next = adapt(&current, &mut storage, &bounds);
    assert_eq!(next.report.lists.retained_misses.candidate_revision, 1);
    assert_eq!(next.report.lists.retained_misses.total(), 1);
    cold_equal(&next, &current, &bounds);
}

#[test]
fn unavailable_candidate_counts_one_usability_miss() {
    let current = frame(vec![[1.0, 0.0, 0.0, 10.0]]);
    let bounds = [(MESH, box_at(0.0)), (MESH + 1, box_at(1.0))];
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage, &bounds);
    storage.recycle(first.frame, first.placements);
    let mut available = with_modes(&current);
    available.bounds.extend(bounds);
    available.meshes.remove(&MESH);
    let next = adapt_available(&current, &mut storage, &available);
    assert_eq!(next.report.lists.retained_misses.usability, 1);
    assert_eq!(next.report.lists.retained_misses.total(), 1);
    cold_equal_available(&next, &current, &available);
}

#[test]
fn material_generation_change_counts_one_materials_miss() {
    let mut current = frame(vec![[1.0, 0.0, 0.0, 10.0]]);
    let bounds = [(MESH, box_at(0.0)), (MESH + 1, box_at(1.0))];
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage, &bounds);
    storage.recycle(first.frame, first.placements);
    let lit = current.renderers[0].materials[0].unwrap();
    let entry = current.materials.make_mut().get_mut(&lit).unwrap();
    let mut updated = (**entry).clone();
    updated.generation += 1;
    *entry = Arc::new(updated);
    let next = adapt(&current, &mut storage, &bounds);
    assert_eq!(next.report.lists.retained_misses.materials, 1);
    assert_eq!(next.report.lists.retained_misses.total(), 1);
    cold_equal(&next, &current, &bounds);
}

#[test]
fn unavailable_override_shader_counts_a_miss_until_it_arrives() {
    use worldrunner_world_simulation::graphics::RendererListDesc;

    let mut world = world();
    let [lit, _, over] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    // The snapshot holds the materials of renderers, so one outside the list's queues names it.
    placed(&mut world, (1, 0, Vec3::X), &[over], Some(4000));
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let mut desc = drawing(&[FORWARD]);
    if let RendererListDesc::Draw {
        override_material, ..
    } = &mut desc
    {
        *override_material = Some(over);
    }
    draw(&mut world, desc);
    let current = snapshot(&mut world);
    let shader = current.materials[&over].shader;
    let mut missing = with_modes(&current);
    missing.shaders.remove(&shader).unwrap();

    let mut storage = FrameStorage::default();
    let first = adapt_available(&current, &mut storage, &missing);
    storage.recycle(first.frame, first.placements);
    let refused = adapt_available(&current, &mut storage, &missing);
    assert_eq!(refused.report.lists.retained_misses.override_material, 1);
    assert_eq!(refused.report.lists.retained_misses.total(), 1);
    cold_equal_available(&refused, &current, &missing);
    storage.recycle(refused.frame, refused.placements);

    let mut arrived = with_modes(&current);
    arrived.shader_revisions.insert(shader, 1);
    let drawn = adapt_available(&current, &mut storage, &arrived);
    assert_eq!(drawn.report.lists.retained_misses.context, 1);
    assert_eq!(drawn.report.lists.retained_misses.total(), 1);
    assert_eq!(list(&drawn).draws.len(), 1);
    cold_equal_available(&drawn, &current, &arrived);
}

fn shadow_frame() -> GraphicsSnapshot {
    use worldrunner_world_simulation::graphics::RendererListDesc;

    let mut current = frame(vec![]);
    for work in current.work.make_mut() {
        if let OffscreenWork::CreateRendererList { desc, .. } = work {
            *desc = RendererListDesc::Shadow {
                cull: 5,
                light_index: 0,
                planes: Vec::new(),
                sphere: [0.0, 0.0, 0.0, 0.75],
                objects_filter: 0,
                projection: 2,
                use_rendering_layer_mask_test: false,
            };
        }
    }
    current
}

#[test]
fn shadow_box_change_refuses_held_list_with_mesh_bounds_reason() {
    let current = shadow_frame();
    let old = [(MESH, box_at(0.0)), (MESH + 1, box_at(1.0))];
    let moved = [(MESH, box_at(20.0)), (MESH + 1, box_at(1.0))];
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage, &old);
    storage.recycle(first.frame, first.placements);
    let next = adapt(&current, &mut storage, &moved);
    assert_eq!(next.report.lists.retained_misses.mesh_bounds, 1);
    assert_eq!(next.report.lists.retained_misses.total(), 1);
    cold_equal(&next, &current, &moved);
}

#[test]
fn caster_box_moving_into_split_refuses_held_shadow_list() {
    let current = shadow_frame();
    let old = [(MESH, box_at(20.0)), (MESH + 1, box_at(1.0))];
    let moved = [(MESH, box_at(0.0)), (MESH + 1, box_at(1.0))];
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage, &old);
    storage.recycle(first.frame, first.placements);
    let next = adapt(&current, &mut storage, &moved);
    assert_eq!(next.report.lists.retained_misses.mesh_bounds, 1);
    assert_eq!(next.report.lists.retained_misses.total(), 1);
    cold_equal(&next, &current, &moved);
}

#[test]
fn resident_box_counter_tracks_bitwise_changes_and_removal() {
    use super::super::residency::{Residency, Stored};

    let mut residency = Residency::default();
    let stored = Stored {
        generation: 1,
        sampler_generation: 0,
        usable: true,
        empty: false,
        last_named: 1,
    };
    let first = Bounds {
        min: [0.0; 3],
        max: [1.0; 3],
    };
    residency.store_mesh(3, stored, Some(first), vec![3]);
    assert_eq!(residency.box_changes, 1);
    residency.store_mesh(3, stored, Some(first), vec![3]);
    assert_eq!(residency.box_changes, 1);

    let signed_zero = Bounds {
        min: [-0.0, 0.0, 0.0],
        max: [1.0; 3],
    };
    residency.store_mesh(3, stored, Some(signed_zero), vec![3]);
    assert_eq!(residency.box_changes, 2);
    let unusable = Stored {
        usable: false,
        ..stored
    };
    residency.store_mesh(3, unusable, None, Vec::new());
    assert_eq!(residency.box_changes, 3);
    residency.store_mesh(3, stored, Some(first), vec![3]);
    assert_eq!(residency.box_changes, 4);
    residency.forget_mesh(3);
    assert_eq!(residency.box_changes, 5);
}

#[test]
fn shadow_lists_track_bounds_independently_in_one_update() {
    use worldrunner_world_simulation::graphics::RendererListDesc;

    let mut current = shadow_frame();
    current.renderers.make_mut()[0].layer = 1;
    let create = current
        .work
        .iter()
        .find_map(|work| match work {
            OffscreenWork::CreateRendererList { id, desc } => Some((*id, desc.clone())),
            _ => None,
        })
        .unwrap();
    let mut second_desc = create.1;
    if let RendererListDesc::Shadow { objects_filter, .. } = &mut second_desc {
        *objects_filter = 2;
    }
    current
        .work
        .make_mut()
        .push(OffscreenWork::CreateRendererList {
            id: create.0 + 1,
            desc: second_desc,
        });
    let mut second_draw = current
        .work
        .iter()
        .find_map(|work| match work {
            OffscreenWork::DrawRendererList { list, .. } if *list == create.0 => Some(work.clone()),
            _ => None,
        })
        .unwrap();
    if let OffscreenWork::DrawRendererList { list, .. } = &mut second_draw {
        *list = create.0 + 1;
    }
    current.work.make_mut().push(second_draw);

    let old = [(MESH, box_at(0.0)), (MESH + 1, box_at(1.0))];
    let moved = [(MESH, box_at(20.0)), (MESH + 1, box_at(1.0))];
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage, &old);
    storage.recycle(first.frame, first.placements);
    let next = adapt(&current, &mut storage, &moved);
    assert_eq!(next.report.lists.retained_misses.mesh_bounds, 1);
    assert_eq!(next.report.lists.retained_hits, 1);
    assert_eq!(
        next.report.lists.retained_hits + next.report.lists.retained_misses.total(),
        2,
        "each of the two shadow lists has one resolution result"
    );
    cold_equal(&next, &current, &moved);
}
