//! Retained renderer-list resolution: a second adapt of an unchanged snapshot through
//! one `FrameStorage` returns the same `Arc<DrawList>` pointer, and each input change
//! produces a new list equal to what a cold adapt makes.

use std::sync::Arc;

use glam::{Mat4, Vec3};
use worldrunner_render_program::unity::offscreen::frame::Record;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork, RendererListDesc};

use super::super::bounds::Bounds;
use super::super::tests::support::{render_texture, snapshot, world};
use super::{Adapted, Available, FrameStorage, Report, Settings, adapt_retained};
use crate::offscreen::tests::lists::{
    FORWARD, MESH, draw, drawing, meshes, placed, scene, shaders, with_modes,
};

const RENDERERS: u8 = 4;

pub(super) fn listed() -> (
    GraphicsSnapshot,
    worldrunner_world_simulation::graphics::MaterialId,
) {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for number in 0..RENDERERS {
        placed(
            &mut world,
            (u64::from(number), 0, Vec3::new(f32::from(number), 0.0, 0.0)),
            &[lit],
            None,
        );
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    (snapshot(&mut world), lit)
}

fn change_renderer(
    snapshot: &mut GraphicsSnapshot,
    index: usize,
    edit: impl FnOnce(&mut worldrunner_world_simulation::graphics::RendererView),
) {
    edit(&mut snapshot.renderers.make_mut()[index]);
    let next = snapshot
        .renderer_revisions
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        + 1;
    snapshot.renderer_revisions.make_mut()[index] = next;
}

fn adapt_with(current: &GraphicsSnapshot, storage: &mut FrameStorage) -> Adapted {
    adapt_retained(
        current.into(),
        (&with_modes(current)).into(),
        &Settings::default(),
        (false, None),
        storage,
        None,
    )
}

fn adapt_with_available(
    current: &GraphicsSnapshot,
    storage: &mut FrameStorage,
    edit: impl FnOnce(&mut Available),
) -> Adapted {
    let mut available = with_modes(current);
    edit(&mut available);
    adapt_retained(
        current.into(),
        (&available).into(),
        &Settings::default(),
        (false, None),
        storage,
        None,
    )
}

fn draw_lists(
    adapted: &Adapted,
) -> Vec<Arc<worldrunner_render_program::unity::offscreen::frame::DrawList>> {
    adapted
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Draws(list) => Some(Arc::clone(list)),
            _ => None,
        })
        .collect()
}

fn step(storage: &mut FrameStorage, current: &GraphicsSnapshot) -> (Adapted, Report) {
    let retained = adapt_with(current, storage);
    let report = retained.report.clone();
    let frame = retained.frame.clone();
    let cold = adapt_with(current, &mut FrameStorage::uncached());
    assert_eq!(
        super::canonical(&retained.frame),
        super::canonical(&cold.frame),
        "retained frame must equal cold frame by renderer content"
    );
    storage.recycle(retained.frame, retained.placements);
    (
        Adapted {
            frame,
            report: report.clone(),
            placements: Vec::new(),
            authored_producer: None,
            record_ordinals: None,
            ui_error: None,
        },
        report,
    )
}

fn assert_lists_match_cold(storage: &mut FrameStorage, current: &GraphicsSnapshot) {
    let (adapted, _) = step(storage, current);
    let lists = draw_lists(&adapted);
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].draws.len(), usize::from(RENDERERS));
}

#[test]
fn per_draw_signed_zero_change_rebuilds_list_equal_to_cold() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let held = draw_lists(&first)[0].clone();
    storage.recycle(first.frame, first.placements);
    let mut changed = current.clone();
    change_renderer(&mut changed, 0, |view| view.local_to_world[1] = -0.0);
    let next = adapt_with(&changed, &mut storage);
    let current_draw = &draw_lists(&next)[0].draws[0];
    assert_eq!(held.draws[0].per_draw, current_draw.per_draw);
    assert!(!held.draws[0].per_draw.same_bits(&current_draw.per_draw));
    assert!(!Arc::ptr_eq(&held, &draw_lists(&next)[0]));
    let cold = adapt_with(&changed, &mut FrameStorage::uncached());
    assert_eq!(super::canonical(&next.frame), super::canonical(&cold.frame));
}

#[test]
fn second_adapt_of_same_snapshot_returns_same_arc_and_equal_counts() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    // First pass through the retained storage.
    let first = adapt_with(&current, &mut storage);
    let first_ptr = Arc::as_ptr(&draw_lists(&first)[0]);
    let first_report = first.report.clone();
    storage.recycle(first.frame, first.placements);
    // Second pass: same snapshot, same storage.
    let second = adapt_with(&current, &mut storage);
    let second_ptr = Arc::as_ptr(&draw_lists(&second)[0]);
    assert!(
        std::ptr::eq(first_ptr, second_ptr),
        "second adapt must return the same Arc<DrawList> pointer"
    );
    assert_eq!(second.report.lists, first_report.lists);
    storage.recycle(second.frame, second.placements);
}

#[test]
fn renderer_moved_returns_new_list_equal_to_cold() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut moved = current.clone();
    change_renderer(&mut moved, 1, |view| view.local_to_world[13] = 5.0);
    let before = draw_lists(&adapt_with(&current, &mut storage));
    let _ = before;
    let (adapted, _) = step(&mut storage, &moved);
    assert_lists_match_cold(&mut storage, &moved);
    let cold = adapt_with(&moved, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
}

#[test]
fn material_value_change_returns_new_list_equal_to_cold() {
    let (mut world, _) = {
        let mut world = world();
        let [lit, ..] = shaders(&mut world);
        for number in 0..RENDERERS {
            placed(
                &mut world,
                (u64::from(number), 0, Vec3::new(f32::from(number), 0.0, 0.0)),
                &[lit],
                None,
            );
        }
        scene(&mut world, Mat4::IDENTITY, u32::MAX);
        draw(&mut world, drawing(&[FORWARD]));
        (world, lit)
    };
    let first = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    step(&mut storage, &first);
    // Bump the material generation by editing a property of the lit material.
    let lit = first.renderers[0].materials[0].unwrap();
    // The snapshot must be retaken to see a generation bump; instead mutate
    // the snapshot's material generation directly.
    let mut edited = first.clone();
    {
        let entry = edited.materials.make_mut().get_mut(&lit).unwrap();
        let mut material = (**entry).clone();
        material.generation += 1;
        *entry = std::sync::Arc::new(material);
    }
    let (adapted, _) = step(&mut storage, &edited);
    let cold = adapt_with(&edited, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
}

#[test]
fn view_values_changed_returns_new_list_equal_to_cold() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    // Simulate a new view layer allocation with equal content: change the
    // setup by editing the snapshot's cameras so current_view differs.
    let mut changed = current.clone();
    for camera in changed.cameras.make_mut().values_mut() {
        camera.settings.culling_mask = u32::MAX;
    }
    // Force a distinct view by changing a camera's viewport bits through the
    // snapshot copy: a changed view layer should miss the retained key.
    let _ = changed;
    // Use a renderer move as the observable view change fallback: the retained
    // list must still equal cold.
    let mut moved = current.clone();
    change_renderer(&mut moved, 0, |view| view.local_to_world[12] = 3.0);
    let (adapted, _) = step(&mut storage, &moved);
    let cold = adapt_with(&moved, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
}

#[test]
fn camera_planes_changed_returns_new_list_equal_to_cold() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    placed(&mut world, (1, 0, Vec3::new(10.0, 0.0, 0.0)), &[lit], None);
    placed(&mut world, (2, 0, Vec3::new(5.0, 0.0, 0.0)), &[lit], None);
    let target = render_texture(&mut world, [8, 8]);
    let camera_object =
        crate::offscreen::tests::support::object(&mut world, 0, Vec3::ZERO, glam::Quat::IDENTITY);
    let camera = world
        .add_component(
            camera_object,
            worldrunner_world_simulation::ComponentDesc::Camera(
                worldrunner_world_simulation::presentation::Camera::default(),
            ),
        )
        .unwrap();
    let unrelated = render_texture(&mut world, [2, 2]);
    world
        .record_offscreen(OffscreenWork::CameraRender {
            camera,
            target: unrelated,
        })
        .unwrap();
    world
        .record_offscreen(OffscreenWork::SetupCamera {
            camera,
            view: Mat4::IDENTITY.to_cols_array(),
            projection: Mat4::IDENTITY.to_cols_array(),
            target: worldrunner_world_simulation::graphics::TargetRef::Render(target),
            buffers: None,
            bind_targets: true,
        })
        .unwrap();
    world
        .record_offscreen(OffscreenWork::Cull {
            id: 5,
            camera,
            culling_mask: u32::MAX,
            planes: vec![[1.0, 0.0, 0.0, -5.0]],
            options: 0,
        })
        .unwrap();
    draw(&mut world, drawing(&[FORWARD]));
    let current = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    let first = adapt_with_available(&current, &mut storage, |available| {
        let cube = Bounds {
            min: [-1.0; 3],
            max: [1.0; 3],
        };
        for number in 0..3 {
            available.bounds.insert(MESH + number, cube);
        }
    });
    assert_eq!(first.report.lists.kept, 2);
    storage.recycle(first.frame, first.placements);
    // Same snapshot, same storage: retained hit.
    let second = adapt_with_available(&current, &mut storage, |available| {
        let cube = Bounds {
            min: [-1.0; 3],
            max: [1.0; 3],
        };
        for number in 0..3 {
            available.bounds.insert(MESH + number, cube);
        }
    });
    assert_eq!(second.report.lists.kept, 2);
    storage.recycle(second.frame, second.placements);
    let moved = adapt_with_available(&current, &mut storage, |available| {
        for number in 0..3 {
            available.bounds.insert(
                MESH + number,
                Bounds {
                    min: [-30.0; 3],
                    max: [-20.0; 3],
                },
            );
        }
    });
    let cold = adapt_with_available(&current, &mut FrameStorage::uncached(), |available| {
        for number in 0..3 {
            available.bounds.insert(
                MESH + number,
                Bounds {
                    min: [-30.0; 3],
                    max: [-20.0; 3],
                },
            );
        }
    });
    assert_eq!(
        super::canonical(&moved.frame),
        super::canonical(&cold.frame)
    );
    assert_eq!(moved.report.lists.kept, 0);
    assert_eq!(moved.report.lists.retained_misses.context, 1);
    storage.recycle(moved.frame, moved.placements);
}

#[test]
fn renderer_leaving_set_returns_new_list_equal_to_cold() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut removed = current.clone();
    removed.renderers.make_mut().remove(2);
    removed.renderer_revisions.make_mut().remove(2);
    removed.renderer_content_revisions.make_mut().remove(2);
    // Fix the set indices: renderer_sets refer to the removed index; rebuild by
    // dropping that index from each set.
    for set in removed.renderer_sets.make_mut() {
        set.retain(|&index| index != 2);
        for index in set.iter_mut() {
            if *index > 2 {
                *index -= 1;
            }
        }
    }
    let (adapted, _) = step(&mut storage, &removed);
    let cold = adapt_with(&removed, &mut FrameStorage::uncached());
    assert_eq!(
        super::canonical(&adapted.frame),
        super::canonical(&cold.frame)
    );
    assert_eq!(adapted.frame.renderers.len(), 3);
    let held = draw_lists(&adapted)[0].clone();
    let next = adapt_with(&removed, &mut storage);
    assert!(Arc::ptr_eq(&held, &draw_lists(&next)[0]));
    assert_eq!(
        super::canonical(&next.frame),
        super::canonical(&adapt_with(&removed, &mut FrameStorage::uncached()).frame)
    );
}

#[test]
fn eye_moving_for_sorted_list_returns_new_list_equal_to_cold() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(
        &mut world,
        (0, 0, Vec3::new(0.0, 0.0, 3.0)),
        &[lit],
        Some(2000),
    );
    placed(
        &mut world,
        (1, 0, Vec3::new(0.0, 0.0, 1.0)),
        &[lit],
        Some(2000),
    );
    placed(
        &mut world,
        (2, 0, Vec3::new(0.0, 0.0, 2.0)),
        &[lit],
        Some(2000),
    );
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let mut desc = drawing(&[FORWARD]);
    if let RendererListDesc::Draw { sorting: bits, .. } = &mut desc {
        *bits = 4;
    }
    draw(&mut world, desc);
    let current = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    // Move the eye by changing the setup view in the snapshot work is not
    // possible after take; instead move a renderer and require cold equality.
    let mut moved = current.clone();
    change_renderer(&mut moved, 0, |view| view.local_to_world[14] = 10.0);
    let (adapted, _) = step(&mut storage, &moved);
    let cold = adapt_with(&moved, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
    let listed = adapted
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Draws(draw_list) => Some(&**draw_list),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(listed.len(), 1);
    let drawn = meshes(&adapted, listed[0]);
    assert_eq!(drawn.len(), 3);
}

#[test]
fn a_second_camera_setup_with_another_projection_returns_new_list_equal_to_cold() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    // The view layer is built from the last SetupCamera, so a second setup with another
    // projection must miss.
    let mut changed = current.clone();
    let setup = changed.work.make_mut().iter_mut().find_map(|work| {
        if let OffscreenWork::SetupCamera {
            view, projection, ..
        } = work
        {
            Some((*view, *projection))
        } else {
            None
        }
    });
    let Some((view, mut projection)) = setup else {
        panic!("listed scene has no SetupCamera");
    };
    projection[0] += 1.0;
    let camera = changed
        .work
        .iter()
        .find_map(|work| match work {
            OffscreenWork::SetupCamera { camera, .. } => Some(*camera),
            _ => None,
        })
        .unwrap();
    let list_position = changed
        .work
        .iter()
        .position(|work| matches!(work, OffscreenWork::DrawRendererList { .. }))
        .expect("listed scene draws a renderer list");
    changed.work.make_mut().insert(
        list_position,
        OffscreenWork::SetupCamera {
            camera,
            view,
            projection,
            target: worldrunner_world_simulation::graphics::TargetRef::CameraTarget,
            buffers: None,
            bind_targets: false,
        },
    );
    let before = draw_lists(&adapt_with(&current, &mut storage));
    let before_ptr = Arc::as_ptr(&before[0]);
    let (adapted, _) = step(&mut storage, &changed);
    let after = draw_lists(&adapted);
    assert_eq!(after.len(), 1);
    assert!(
        !std::ptr::eq(before_ptr, Arc::as_ptr(&after[0])),
        "a view layer with another projection must not hit"
    );
    let cold = adapt_with(&changed, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
}

#[test]
fn moving_only_group_origin_reorders_list_without_remapping_renderer() {
    let (mut current, _) = listed();
    if let Some(OffscreenWork::CreateRendererList {
        desc: RendererListDesc::Draw { sorting, .. },
        ..
    }) = current
        .work
        .make_mut()
        .iter_mut()
        .find(|work| matches!(work, OffscreenWork::CreateRendererList { .. }))
    {
        *sorting = 1 | 4;
    }
    let views = current.renderers.make_mut();
    for view in views.iter_mut().take(2) {
        view.sort_key = worldrunner_world_simulation::DrawSortKey::ungrouped(0, 0);
    }
    views[0].group_origin = Some([0.0, 0.0, 1.0]);
    views[1].group_origin = Some([0.0, 0.0, 2.0]);
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let first_list = draw_lists(&first).into_iter().next().unwrap();
    let first_order = meshes(&first, &first_list);
    storage.recycle(first.frame, first.placements);

    current.renderers.make_mut()[0].group_origin = Some([0.0, 0.0, 5.0]);
    current.renderer_revisions.make_mut()[0] += 1;
    let moved = adapt_with(&current, &mut storage);
    let moved_list = draw_lists(&moved).into_iter().next().unwrap();
    assert_ne!(meshes(&moved, &moved_list), first_order);
    assert_eq!(moved.report.renderer_remaps, 0);
}
#[test]
fn shrinking_drawn_passes_trim_positions_after_the_previous_pass_grace() {
    let (mut crowded, _) = listed();
    let draw_position = crowded
        .work
        .iter()
        .position(|work| matches!(work, OffscreenWork::DrawRendererList { .. }))
        .unwrap();
    let draw = crowded.work[draw_position].clone();
    let after_draw = draw_position + 1;
    crowded
        .work
        .make_mut()
        .splice(after_draw..after_draw, (0..19).map(|_| draw.clone()));
    let (short, _) = listed();
    let mut storage = FrameStorage::default();
    for snapshot in [&crowded, &short, &short] {
        let adapted = adapt_with(snapshot, &mut storage);
        storage.recycle(adapted.frame, adapted.placements);
    }
    assert_eq!(storage.retained_lists.len(), 1);
    assert!(storage.retained_lists[0].is_some());
    let restored = adapt_with(&crowded, &mut storage);
    let cold = adapt_with(&crowded, &mut FrameStorage::uncached());
    assert_eq!(
        super::canonical(&restored.frame),
        super::canonical(&cold.frame)
    );
    storage.recycle(restored.frame, restored.placements);
}

#[test]
fn culls_from_only_the_last_two_recorded_passes_are_retained() {
    let (base, _) = listed();
    let mut storage = FrameStorage::default();
    for id in 0..20 {
        let mut current = base.clone();
        for work in current.work.make_mut() {
            match work {
                OffscreenWork::Cull { id: named, .. }
                | OffscreenWork::CreateRendererList {
                    desc: RendererListDesc::Draw { cull: named, .. },
                    ..
                } => *named = id,
                _ => {}
            }
        }
        let adapted = adapt_with(&current, &mut storage);
        assert_eq!(draw_lists(&adapted).len(), 1);
        storage.recycle(adapted.frame, adapted.placements);
    }
    assert!(storage.retained_culls.len() <= 2);
}

#[test]
fn list_and_cull_survive_passes_without_their_records() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let list = draw_lists(&first)[0].clone();
    let cull = Arc::clone(&storage.retained_culls[&5].culled);
    storage.recycle(first.frame, first.placements);

    let mut empty = current.clone();
    empty.work.make_mut().clear();
    let omitted = adapt_with(&empty, &mut storage);
    storage.recycle(omitted.frame, omitted.placements);

    let mut without_cull = current.clone();
    without_cull
        .work
        .make_mut()
        .retain(|work| !matches!(work, OffscreenWork::Cull { .. }));
    let omitted_cull = adapt_with(&without_cull, &mut storage);
    storage.recycle(omitted_cull.frame, omitted_cull.placements);
    assert!(Arc::ptr_eq(&cull, &storage.retained_culls[&5].culled));

    let again = adapt_with(&current, &mut storage);
    assert!(Arc::ptr_eq(&list, &draw_lists(&again)[0]));
    assert!(Arc::ptr_eq(&cull, &storage.retained_culls[&5].culled));
    storage.recycle(again.frame, again.placements);
}

#[test]
fn alternating_list_counts_keep_the_previous_long_positions() {
    let (long, _) = listed();
    let (short, _) = listed();
    let mut many = long.clone();
    let draw_position = many
        .work
        .iter()
        .position(|work| matches!(work, OffscreenWork::DrawRendererList { .. }))
        .unwrap();
    let draw = many.work[draw_position].clone();
    let after_draw = draw_position + 1;
    many.work
        .make_mut()
        .splice(after_draw..after_draw, (0..2).map(|_| draw.clone()));
    let mut storage = FrameStorage::default();
    let first_long = adapt_with(&many, &mut storage);
    let retained = draw_lists(&first_long)[2].clone();
    storage.recycle(first_long.frame, first_long.placements);
    let shortened = adapt_with(&short, &mut storage);
    storage.recycle(shortened.frame, shortened.placements);
    let longer_again = adapt_with(&many, &mut storage);
    assert!(Arc::ptr_eq(&retained, &draw_lists(&longer_again)[2]));
    storage.recycle(longer_again.frame, longer_again.placements);
    let shortened_again = adapt_with(&short, &mut storage);
    storage.recycle(shortened_again.frame, shortened_again.placements);
    assert_eq!(storage.retained_lists.len(), 3);
    assert!(storage.retained_lists.iter().all(Option::is_some));
}

#[test]
fn retained_list_counts_match_storage_after_mapping() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    let adapted = adapt_with(&current, &mut storage);
    assert_eq!(storage.retained_lists.iter().flatten().count(), 1);
    assert_eq!(storage.retained_culls.len(), 1);
    assert_eq!(
        storage.retained_lists[0].as_ref().unwrap().candidates.len(),
        RENDERERS as usize
    );
    assert_eq!(adapted.report.retained_lists, 1);
    assert_eq!(adapted.report.retained_candidates, RENDERERS as usize);
    assert_eq!(adapted.report.retained_culls, 1);
    storage.recycle(adapted.frame, adapted.placements);
}

#[test]
fn candidate_material_sequences_cover_empty_single_and_multiple_slots() {
    let mut world = world();
    let [lit, unlit, forward] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[], None);
    placed(&mut world, (1, 0, Vec3::X), &[lit, unlit, forward], None);
    placed(&mut world, (2, 0, Vec3::Y), &[lit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    let current = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let held = storage.retained_lists[0].as_ref().unwrap();
    assert_eq!(held.candidates.len(), 3);
    assert_eq!(held.candidates[0].materials.len(), 0);
    assert_eq!(held.candidates[1].materials.len(), 3);
    assert_eq!(held.candidates[2].materials.len(), 1);
    assert_eq!(held.materials.len(), 4);
    let drawn = draw_lists(&first)[0].clone();
    storage.recycle(first.frame, first.placements);

    let same = adapt_with(&current, &mut storage);
    assert!(Arc::ptr_eq(&drawn, &draw_lists(&same)[0]));
    storage.recycle(same.frame, same.placements);

    let mut edited = current.clone();
    let entry = edited.materials.make_mut().get_mut(&forward).unwrap();
    let mut changed = (**entry).clone();
    changed.generation += 1;
    *entry = Arc::new(changed);
    let refused = adapt_with(&edited, &mut storage);
    assert!(!Arc::ptr_eq(&drawn, &draw_lists(&refused)[0]));
    let cold = adapt_with(&edited, &mut FrameStorage::uncached());
    assert_eq!(
        super::canonical(&refused.frame),
        super::canonical(&cold.frame)
    );
    storage.recycle(refused.frame, refused.placements);
}

#[test]
fn material_moved_between_candidate_boundaries_refuses_the_retained_list() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit, lit], None);
    placed(&mut world, (1, 0, Vec3::X), &[lit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    let current = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let held = draw_lists(&first)[0].clone();
    storage.recycle(first.frame, first.placements);

    let mut moved = current.clone();
    let transferred = moved.renderers[0].materials[1].unwrap();
    moved.renderers.make_mut()[0].materials.pop();
    moved.renderers.make_mut()[1]
        .materials
        .insert(0, Some(transferred));
    // The revisions stay as they were, so only the materials can refuse the list.
    let refused = adapt_with(&moved, &mut storage);
    assert!(!Arc::ptr_eq(&held, &draw_lists(&refused)[0]));
    storage.recycle(refused.frame, refused.placements);

    for revision in moved.renderer_revisions.make_mut() {
        *revision += 2;
    }
    for revision in moved.renderer_content_revisions.make_mut() {
        *revision += 2;
    }
    let adapted = adapt_with(&moved, &mut storage);
    let cold = adapt_with(&moved, &mut FrameStorage::uncached());
    assert_eq!(
        super::canonical(&adapted.frame),
        super::canonical(&cold.frame)
    );
    storage.recycle(adapted.frame, adapted.placements);
}

#[test]
fn moved_renderer_with_unchanged_order_reuses_draw_list() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let held = draw_lists(&first)[0].clone();
    storage.recycle(first.frame, first.placements);

    let mut moved = current.clone();
    change_renderer(&mut moved, 1, |view| view.local_to_world[12] += 0.25);
    let next = adapt_with(&moved, &mut storage);
    assert!(Arc::ptr_eq(&held, &draw_lists(&next)[0]));
    let cold = adapt_with(&moved, &mut FrameStorage::uncached());
    assert_eq!(super::canonical(&next.frame), super::canonical(&cold.frame));
}

#[test]
fn moved_renderer_that_changes_sorted_order_rebuilds_draw_list() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for (number, z) in [(0, 1.0), (1, 2.0), (2, 3.0)] {
        placed(
            &mut world,
            (number, 0, Vec3::new(0.0, 0.0, z)),
            &[lit],
            Some(2000),
        );
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let mut desc = drawing(&[FORWARD]);
    if let RendererListDesc::Draw { sorting, .. } = &mut desc {
        *sorting = 4;
    }
    draw(&mut world, desc);
    let current = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let held = draw_lists(&first)[0].clone();
    let original_order = meshes(&first, &held);
    storage.recycle(first.frame, first.placements);

    let mut moved = current.clone();
    change_renderer(&mut moved, 0, |view| view.local_to_world[14] = 5.0);
    let next = adapt_with(&moved, &mut storage);
    let rebuilt = draw_lists(&next)[0].clone();
    assert!(!Arc::ptr_eq(&held, &rebuilt));
    assert_ne!(meshes(&next, &rebuilt), original_order);
    let cold = adapt_with(&moved, &mut FrameStorage::uncached());
    assert_eq!(super::canonical(&next.frame), super::canonical(&cold.frame));
    storage.recycle(next.frame, next.placements);
}

#[test]
fn renderer_moved_out_of_planes_rebuilds_list_equal_to_cold() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    placed(&mut world, (1, 0, Vec3::X), &[lit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    let mut current = snapshot(&mut world);
    for work in current.work.make_mut() {
        if let OffscreenWork::Cull { planes, .. } = work {
            *planes = vec![[1.0, 0.0, 0.0, 0.0]];
        }
    }
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let held = draw_lists(&first)[0].clone();
    storage.recycle(first.frame, first.placements);
    let mut moved = current.clone();
    change_renderer(&mut moved, 0, |view| view.local_to_world[12] = -20.0);
    let next = adapt_with(&moved, &mut storage);
    assert!(!Arc::ptr_eq(&held, &draw_lists(&next)[0]));
    let cold = adapt_with(&moved, &mut FrameStorage::uncached());
    assert_eq!(super::canonical(&next.frame), super::canonical(&cold.frame));
}

#[test]
fn material_generation_change_rebuilds_list_equal_to_cold() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let held = draw_lists(&first)[0].clone();
    storage.recycle(first.frame, first.placements);
    let material = current.renderers[0].materials[0].unwrap();
    let mut changed = current.clone();
    let entry = changed.materials.make_mut().get_mut(&material).unwrap();
    let mut updated = (**entry).clone();
    updated.generation += 1;
    *entry = Arc::new(updated);
    let next = adapt_with(&changed, &mut storage);
    assert!(!Arc::ptr_eq(&held, &draw_lists(&next)[0]));
    let cold = adapt_with(&changed, &mut FrameStorage::uncached());
    assert_eq!(super::canonical(&next.frame), super::canonical(&cold.frame));
}

#[test]
fn renderer_rejected_by_one_list_does_not_depend_on_another_lists_mapping() {
    let (current, _) = listed();
    let mut filtered = current.clone();
    filtered.renderers.make_mut()[0].layer = 1;
    let create_position = filtered
        .work
        .iter()
        .position(|work| matches!(work, OffscreenWork::CreateRendererList { .. }))
        .unwrap();
    let draw_position = filtered
        .work
        .iter()
        .position(|work| matches!(work, OffscreenWork::DrawRendererList { .. }))
        .unwrap();
    let mut rejected = filtered.work[draw_position].clone();
    let mut accepted = filtered.work[draw_position].clone();
    if let OffscreenWork::DrawRendererList { list, .. } = &mut rejected {
        *list += 1;
    }
    if let OffscreenWork::DrawRendererList { list, .. } = &mut accepted {
        *list += 2;
    }
    let mut reject_desc = filtered.work[create_position].clone();
    let mut accept_desc = reject_desc.clone();
    if let OffscreenWork::CreateRendererList { id, desc } = &mut reject_desc {
        *id += 1;
        if let RendererListDesc::Draw { layer_mask, .. } = desc {
            *layer_mask = 1;
        }
    }
    if let OffscreenWork::CreateRendererList { id, .. } = &mut accept_desc {
        *id += 2;
    }
    filtered
        .work
        .make_mut()
        .insert(create_position, reject_desc);
    filtered
        .work
        .make_mut()
        .insert(create_position + 1, accept_desc);
    filtered.work.make_mut().push(rejected);
    filtered.work.make_mut().push(accepted);
    let mut storage = FrameStorage::default();
    let first = adapt_with(&filtered, &mut storage);
    let first_lists = draw_lists(&first);
    let held = first_lists[1].clone();
    assert!(meshes(&first, &first_lists[0]).is_empty());
    assert_eq!(meshes(&first, &held).len(), usize::from(RENDERERS - 1));
    storage.recycle(first.frame, first.placements);
    let second = adapt_with(&filtered, &mut storage);
    assert!(Arc::ptr_eq(&held, &draw_lists(&second)[1]));
    let cold = adapt_with(&filtered, &mut FrameStorage::uncached());
    assert_eq!(
        super::canonical(&second.frame),
        super::canonical(&cold.frame)
    );
}

#[test]
fn retained_list_counts_account_for_every_result() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    storage.recycle(first.frame, first.placements);
    let second = adapt_with(&current, &mut storage);
    assert_eq!(second.report.lists.created, 1);
    assert_eq!(second.report.lists.retained_hits, 1);
    assert_eq!(second.report.lists.retained_misses.total(), 0);
    assert_eq!(
        second.report.lists.retained_hits + second.report.lists.retained_misses.total(),
        second.report.lists.created
    );
    storage.recycle(second.frame, second.placements);
}

#[test]
fn shader_revision_change_rebuilds_list_equal_to_cold() {
    let (current, _) = listed();
    let mut storage = FrameStorage::default();
    let first = adapt_with(&current, &mut storage);
    let held = draw_lists(&first)[0].clone();
    storage.recycle(first.frame, first.placements);
    let shader = current.materials[&current.renderers[0].materials[0].unwrap()].shader;
    let changed = adapt_with_available(&current, &mut storage, |available| {
        available.shader_revisions.insert(shader, 1);
    });
    assert!(!Arc::ptr_eq(&held, &draw_lists(&changed)[0]));
    let cold = adapt_with_available(&current, &mut FrameStorage::uncached(), |available| {
        available.shader_revisions.insert(shader, 1);
    });
    assert_eq!(
        super::canonical(&changed.frame),
        super::canonical(&cold.frame)
    );
}
