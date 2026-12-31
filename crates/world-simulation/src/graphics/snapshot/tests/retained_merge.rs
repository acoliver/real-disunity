//! A take whose captured handle list changed, or whose attributed layout bumps a refresh has not
//! taken, rebuilds the renderer table by merging: it re-reads only the renderers a change can have
//! altered and reuses the held view of the rest. Every take is compared with a fresh read, so a
//! merge that differs shows up there; these tests add the rebuild label and the read counts the
//! merge path must produce.
use super::super::renderers::{renderer_view_reads, reset_renderer_view_reads};
use super::retained_edits::{mesh_object, pair, x_of};
use super::*;

fn renderer_work(scene: &Scene) -> Vec<&'static str> {
    scene
        .world
        .graphics
        .snapshot_rebuilds
        .iter()
        .copied()
        .filter(|section| section.starts_with("renderer"))
        .collect()
}

/// A captured mesh renderer: a mesh filter for its mesh, then the renderer.
fn mesh_on(scene: &mut Scene, object: ObjectHandle) {
    mesh_object(&mut scene.world, object, scene.material);
}

fn warm_table() -> Scene {
    let mut scene = Scene::new();
    for _ in 0..8 {
        let added = object(&mut scene.world);
        mesh_on(&mut scene, added);
    }
    assert_eq!(scene.frame().renderers.len(), 8);
    reset_renderer_view_reads();
    scene
}

#[test]
fn group_order_changes_refresh_only_its_renderer_view() {
    let mut pair = pair();
    let group = pair
        .scene
        .world
        .add_component(
            pair.a,
            ComponentDesc::SortingGroup(crate::SortingGroup::default()),
        )
        .unwrap();
    let first = pair.scene.frame();
    pair.scene
        .world
        .set_component(
            group,
            ComponentDesc::SortingGroup(crate::SortingGroup {
                sorting_order: 12,
                ..Default::default()
            }),
        )
        .unwrap();
    reset_renderer_view_reads();
    let after = pair.scene.frame();
    assert_ne!(after.renderers[0].sort_key, first.renderers[0].sort_key);
    assert_eq!(after.renderers[1], first.renderers[1]);
    assert_eq!(renderer_view_reads(), 1);
    let mut actual: Vec<_> = after.renderers.iter().collect();
    actual.sort_by(|left, right| left.sort_key.cmp(&right.sort_key));
    assert_eq!(actual[0].component, after.renderers[1].component);
}

#[test]
fn adding_a_renderer_to_a_warm_table_reads_only_the_new_one() {
    let mut scene = warm_table();
    let first = scene.frame();
    reset_renderer_view_reads();
    let added = object(&mut scene.world);
    mesh_on(&mut scene, added);
    let merged = scene.frame();
    assert_eq!(merged.renderers.len(), 9);
    assert_eq!(merged.renderers[..8], first.renderers[..]);
    assert_eq!(renderer_work(&scene), ["renderer merge"]);
    assert_eq!(renderer_view_reads(), 1, "only the added renderer is read");
}

#[test]
fn deactivating_one_captured_object_merges_and_reuses_the_others() {
    let mut scene = Scene::new();
    let objects = [
        object(&mut scene.world),
        object(&mut scene.world),
        object(&mut scene.world),
    ];
    for object in objects {
        mesh_on(&mut scene, object);
    }
    let first = scene.frame();
    assert_eq!(first.renderers.len(), 3);
    reset_renderer_view_reads();
    scene.world.set_active(objects[1], false).unwrap();
    let merged = scene.frame();
    assert_eq!(merged.renderers.len(), 2);
    assert_eq!(merged.renderers[0], first.renderers[0]);
    assert_eq!(merged.renderers[1], first.renderers[2]);
    assert_eq!(renderer_work(&scene), ["renderer merge"]);
    assert!(
        renderer_view_reads() <= 1,
        "the others are reused, so at most one handle is read"
    );
}

#[test]
fn reparenting_a_captured_object_merges_and_later_parent_moves_follow() {
    let mut scene = Scene::new();
    let a = object(&mut scene.world);
    mesh_on(&mut scene, a);
    let b = object(&mut scene.world);
    mesh_on(&mut scene, b);
    let first = scene.frame();
    let parent = object(&mut scene.world);
    move_to(&mut scene.world, parent, Vec3::X * 5.0);
    scene.frame();
    assert_eq!(renderer_work(&scene), [] as [&str; 0]);

    reset_renderer_view_reads();
    scene
        .world
        .set_parent(b, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    let merged = scene.frame();
    assert_eq!(x_of(&merged.renderers[1]), 5.0_f32.to_bits());
    assert_eq!(merged.renderers[0], first.renderers[0]);
    assert_eq!(renderer_work(&scene), ["renderer merge"]);
    assert_eq!(
        renderer_view_reads(),
        1,
        "only the reparented renderer is read"
    );

    // A later move of the new parent follows through the merged dependencies.
    reset_renderer_view_reads();
    move_to(&mut scene.world, parent, Vec3::X * 7.0);
    let moved = scene.frame();
    assert_eq!(x_of(&moved.renderers[1]), 7.0_f32.to_bits());
    assert_eq!(renderer_work(&scene), ["renderer entries"]);
    assert_eq!(renderer_view_reads(), 1);
}

#[test]
fn a_removed_and_recycled_slot_merges_to_a_fresh_read() {
    let mut pair = pair();
    pair.scene.frame();
    pair.scene.world.destroy_object(pair.a).unwrap();
    let replacement = object(&mut pair.scene.world);
    assert_eq!(pair.a.0.slot, replacement.0.slot);
    let handle = mesh_object(&mut pair.scene.world, replacement, pair.scene.material)[0];
    assert_ne!(handle, pair.a_renderer);
    reset_renderer_view_reads();
    let merged = pair.scene.frame();
    assert_eq!(merged.renderers.len(), 2);
    assert_eq!(renderer_work(&pair.scene), ["renderer merge"]);
    assert_eq!(renderer_view_reads(), 1, "only the recycled handle is read");
}

#[test]
fn an_unattributed_layout_bump_still_rebuilds_the_table() {
    let mut pair = pair();
    pair.scene.frame();
    reset_renderer_view_reads();
    pair.scene.world.notify_sibling_order(pair.a).unwrap();
    let rebuilt = pair.scene.frame();
    assert_eq!(rebuilt.renderers.len(), 2);
    assert_eq!(renderer_work(&pair.scene), ["renderers"]);
    assert_eq!(
        renderer_view_reads(),
        2,
        "a full re-read touches every handle"
    );
}

fn take_culls(scene: &mut Scene, masks: [u32; 2]) -> GraphicsSnapshot {
    for (id, culling_mask) in [1, 2].into_iter().zip(masks) {
        scene
            .world
            .record_offscreen(OffscreenWork::Cull {
                id,
                camera: scene.camera,
                culling_mask,
                planes: Vec::new(),
                options: 0,
            })
            .unwrap();
    }
    GraphicsSnapshot::take(&mut scene.world).unwrap()
}

fn full_culls() -> (Scene, GraphicsSnapshot) {
    let mut scene = Scene::new();
    let components = [0, 1, 0, 1].map(|layer| {
        let owner = object(&mut scene.world);
        scene.world.set_layer(owner, layer).unwrap();
        mesh_object(&mut scene.world, owner, scene.material)[0]
    });
    reset_renderer_view_reads();
    let held = take_culls(&mut scene, [0b11, 0b11]);
    assert_eq!(renderer_view_reads(), 4);
    assert_eq!(
        held.renderers
            .iter()
            .map(|view| view.component)
            .collect::<Vec<_>>(),
        components
    );
    assert_eq!(held.record_sets, BTreeMap::from([(0, 0), (1, 0)]));
    assert_eq!(held.renderer_sets.as_slice(), [vec![0, 1, 2, 3]]);
    reset_renderer_view_reads();
    (scene, held)
}

fn assert_cull_order(held: &GraphicsSnapshot, current: &GraphicsSnapshot, order: &[usize]) {
    assert_eq!(renderer_view_reads(), 0);
    assert_eq!(current.renderers.len(), order.len());
    assert_eq!(current.renderer_revisions.len(), order.len());
    assert_eq!(current.renderer_content_revisions.len(), order.len());
    for (index, &old) in order.iter().enumerate() {
        assert_eq!(current.renderers[index], held.renderers[old]);
        assert_eq!(
            current.renderer_revisions[index],
            held.renderer_revisions[old]
        );
        assert_eq!(
            current.renderer_content_revisions[index],
            held.renderer_content_revisions[old]
        );
    }
    assert_eq!(held.record_sets, BTreeMap::from([(0, 0), (1, 0)]));
    assert_eq!(held.renderer_sets.as_slice(), [vec![0, 1, 2, 3]]);
}

#[test]
fn remapping_the_second_cull_shares_the_ordered_views_and_revisions() {
    let (mut scene, held) = full_culls();
    let remapped = take_culls(&mut scene, [0b11, 0b10]);
    assert_cull_order(&held, &remapped, &[0, 1, 2, 3]);
    assert_eq!(remapped.record_sets, BTreeMap::from([(0, 0), (1, 1)]));
    assert_eq!(
        remapped.renderer_sets.as_slice(),
        [vec![0, 1, 2, 3], vec![1, 3]]
    );
    assert_eq!(remapped.record_renderers(0), Some(&[0, 1, 2, 3][..]));
    assert_eq!(remapped.record_renderers(1), Some(&[1, 3][..]));
    assert!(!remapped.renderer_sets.ptr_eq(&held.renderer_sets));
    assert!(!remapped.record_sets.ptr_eq(&held.record_sets));
    assert_eq!(
        [
            remapped.renderers.ptr_eq(&held.renderers),
            remapped.renderer_revisions.ptr_eq(&held.renderer_revisions),
            remapped
                .renderer_content_revisions
                .ptr_eq(&held.renderer_content_revisions)
        ],
        [true; 3],
        "only the cull mappings changed"
    );
}

#[test]
fn a_subset_first_cull_reorders_views_and_both_revisions() {
    let (mut scene, held) = full_culls();
    let reordered = take_culls(&mut scene, [0b10, 0b11]);
    assert_cull_order(&held, &reordered, &[1, 3, 0, 2]);
    assert_eq!(reordered.record_sets, BTreeMap::from([(0, 0), (1, 1)]));
    assert_eq!(
        reordered.renderer_sets.as_slice(),
        [vec![0, 1], vec![2, 0, 3, 1]]
    );
}

#[test]
fn repeated_subset_culls_keep_only_the_selected_views_and_revisions() {
    let (mut scene, held) = full_culls();
    let reduced = take_culls(&mut scene, [0b10, 0b10]);
    assert_cull_order(&held, &reduced, &[1, 3]);
    assert_eq!(reduced.record_sets, BTreeMap::from([(0, 0), (1, 0)]));
    assert_eq!(reduced.renderer_sets.as_slice(), [vec![0, 1]]);
}

#[test]
fn remapping_the_second_cull_refreshes_a_moved_mesh_once() {
    let (mut scene, held) = full_culls();
    let prior_revision = held.renderer_revisions[1];
    let moved_object = scene
        .world
        .component(held.renderers[1].component)
        .unwrap()
        .object;
    move_to(&mut scene.world, moved_object, Vec3::X);

    let remapped = take_culls(&mut scene, [0b11, 0b10]);
    assert_eq!(renderer_view_reads(), 1);
    assert_eq!(remapped.record_sets, BTreeMap::from([(0, 0), (1, 1)]));
    assert_eq!(remapped.record_renderers(0), Some(&[0, 1, 2, 3][..]));
    assert_eq!(remapped.record_renderers(1), Some(&[1, 3][..]));
    assert_eq!(remapped.renderers.len(), 4);
    assert_eq!(remapped.renderers[1].component, held.renderers[1].component);
    assert_eq!(x_of(&remapped.renderers[1]), 1.0_f32.to_bits());
    assert_ne!(remapped.renderer_revisions[1], prior_revision);
    assert_eq!(
        remapped.renderer_content_revisions,
        held.renderer_content_revisions
    );
    for index in [0, 2, 3] {
        assert_eq!(remapped.renderers[index], held.renderers[index]);
        assert_eq!(
            remapped.renderer_revisions[index],
            held.renderer_revisions[index]
        );
    }
    assert_eq!(held.renderer_revisions[1], prior_revision);
    assert_eq!(x_of(&held.renderers[1]), 0.0_f32.to_bits());
    assert_eq!(held.record_renderers(1), Some(&[0, 1, 2, 3][..]));
}
