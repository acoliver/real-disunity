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
