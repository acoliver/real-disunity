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
    adapt_retained(
        current.into(),
        (&available).into(),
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
    let cold = adapt(current, &mut FrameStorage::uncached(), bounds);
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
    let held = list(&first);
    let held_cull = Arc::clone(&storage.retained_culls[&5].culled);
    storage.recycle(first.frame, first.placements);
    let next = adapt(&current, &mut storage, &moved);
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
fn changed_box_same_plane_sides_recomputes_cull_and_reuses_camera_list() {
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
        !Arc::ptr_eq(&held_cull, &storage.retained_culls[&5].culled),
        "the cull is recomputed"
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
    let current = frame(vec![]);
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

fn assert_single_miss(reason: super::super::report::RetainedMiss) {
    use super::super::report::{RetainedMiss, RetainedMisses};
    let mut misses = RetainedMisses::default();
    misses.add(reason);
    let expected = match reason {
        RetainedMiss::NoHeldList => [1, 0, 0, 0, 0, 0, 0, 0],
        RetainedMiss::Context => [0, 1, 0, 0, 0, 0, 0, 0],
        RetainedMiss::CandidateSet => [0, 0, 1, 0, 0, 0, 0, 0],
        RetainedMiss::CandidateRevision => [0, 0, 0, 1, 0, 0, 0, 0],
        RetainedMiss::Usability => [0, 0, 0, 0, 1, 0, 0, 0],
        RetainedMiss::Materials => [0, 0, 0, 0, 0, 1, 0, 0],
        RetainedMiss::OverrideMaterial => [0, 0, 0, 0, 0, 0, 1, 0],
        RetainedMiss::MeshBounds => [0, 0, 0, 0, 0, 0, 0, 1],
    };
    assert_eq!(
        [
            misses.no_held,
            misses.context,
            misses.candidate_set,
            misses.candidate_revision,
            misses.usability,
            misses.materials,
            misses.override_material,
            misses.mesh_bounds
        ],
        expected
    );
}

#[test]
fn no_held_list_counter_is_exclusive() {
    assert_single_miss(super::super::report::RetainedMiss::NoHeldList);
}

#[test]
fn context_counter_is_exclusive() {
    assert_single_miss(super::super::report::RetainedMiss::Context);
}

#[test]
fn candidate_set_counter_is_exclusive() {
    assert_single_miss(super::super::report::RetainedMiss::CandidateSet);
}

#[test]
fn candidate_revision_counter_is_exclusive() {
    assert_single_miss(super::super::report::RetainedMiss::CandidateRevision);
}

#[test]
fn usability_counter_is_exclusive() {
    assert_single_miss(super::super::report::RetainedMiss::Usability);
}

#[test]
fn materials_counter_is_exclusive() {
    assert_single_miss(super::super::report::RetainedMiss::Materials);
}

#[test]
fn override_material_counter_is_exclusive() {
    assert_single_miss(super::super::report::RetainedMiss::OverrideMaterial);
}

#[test]
fn mesh_bounds_counter_is_exclusive() {
    assert_single_miss(super::super::report::RetainedMiss::MeshBounds);
}
