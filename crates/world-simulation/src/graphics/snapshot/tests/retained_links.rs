//! The retained link table visits shared ancestors once and keeps following current ancestry.
use super::super::renderers::{
    renderer_link_visits, renderer_view_reads, reset_renderer_link_visits,
    reset_renderer_view_reads, take_renderer_below_walks,
};
use super::retained_edits::mesh_object;
use super::*;
use crate::{RendererKind, SkinRoot};

fn mesh_on(scene: &mut Scene, owner: ObjectHandle) {
    mesh_object(&mut scene.world, owner, scene.material);
}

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

#[test]
fn shared_ancestor_chains_are_linked_once() {
    let mut scene = Scene::new();
    let chain: Vec<_> = (0..12).map(|_| object(&mut scene.world)).collect();
    for pair in chain.windows(2) {
        scene
            .world
            .set_parent(pair[1], Some(pair[0]), ParentSpace::KeepLocal)
            .unwrap();
    }
    for _ in 0..20 {
        let leaf = object(&mut scene.world);
        scene
            .world
            .set_parent(leaf, chain.last().copied(), ParentSpace::KeepLocal)
            .unwrap();
        mesh_on(&mut scene, leaf);
    }
    reset_renderer_link_visits();
    assert_eq!(scene.frame().renderers.len(), 20);
    assert!(
        renderer_link_visits() <= 12 + 40,
        "shared ancestors should be visited once, got {} visits",
        renderer_link_visits()
    );
}

/// A renderer on the last object of a chain of 32, after its first take.
fn deep_chain() -> (Scene, Vec<ObjectHandle>) {
    let mut scene = Scene::new();
    let chain: Vec<_> = (0..32).map(|_| object(&mut scene.world)).collect();
    for pair in chain.windows(2) {
        scene
            .world
            .set_parent(pair[1], Some(pair[0]), ParentSpace::KeepLocal)
            .unwrap();
    }
    mesh_on(&mut scene, chain[31]);
    scene.frame();
    (scene, chain)
}

#[test]
fn moving_every_ancestor_walks_each_object_once() {
    let (mut scene, chain) = deep_chain();
    for &moved in &chain {
        move_to(&mut scene.world, moved, Vec3::X);
    }
    take_renderer_below_walks();
    reset_renderer_view_reads();
    scene.frame();
    assert_eq!(renderer_work(&scene), ["renderer entries"]);
    assert_eq!(renderer_view_reads(), 1);
    assert_eq!(take_renderer_below_walks(), chain.len());
}

#[test]
fn moving_and_switching_every_ancestor_walks_each_object_once() {
    let (mut scene, chain) = deep_chain();
    for &changed in &chain {
        move_to(&mut scene.world, changed, Vec3::X);
        scene.world.set_active(changed, false).unwrap();
        scene.world.set_active(changed, true).unwrap();
    }
    take_renderer_below_walks();
    reset_renderer_view_reads();
    assert_eq!(scene.frame().renderers.len(), 1);
    assert_eq!(renderer_work(&scene), ["renderer merge"]);
    assert_eq!(renderer_view_reads(), 1);
    assert_eq!(take_renderer_below_walks(), chain.len());
}

#[test]
fn adding_and_removing_one_renderer_only_link_its_chain() {
    let mut scene = Scene::new();
    let root = object(&mut scene.world);
    let mut leaves = Vec::new();
    for _ in 0..16 {
        let leaf = object(&mut scene.world);
        scene
            .world
            .set_parent(leaf, Some(root), ParentSpace::KeepLocal)
            .unwrap();
        mesh_on(&mut scene, leaf);
        leaves.push(leaf);
    }
    scene.frame();
    scene.world.set_active(leaves[0], false).unwrap();
    reset_renderer_link_visits();
    assert_eq!(scene.frame().renderers.len(), 15);
    assert!(renderer_link_visits() <= 2);

    scene.world.set_active(leaves[0], true).unwrap();
    scene.frame();
    let added = object(&mut scene.world);
    scene
        .world
        .set_parent(added, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    mesh_on(&mut scene, added);
    reset_renderer_link_visits();
    assert_eq!(scene.frame().renderers.len(), 17);

    assert!(renderer_link_visits() <= 2);
}

#[test]
fn two_objects_can_swap_parent_and_child_positions_and_keep_links() {
    let mut scene = Scene::new();
    let a = object(&mut scene.world);
    let b = object(&mut scene.world);
    let leaf_a = object(&mut scene.world);
    let leaf_b = object(&mut scene.world);
    scene
        .world
        .set_parent(b, Some(a), ParentSpace::KeepLocal)
        .unwrap();
    scene
        .world
        .set_parent(leaf_a, Some(a), ParentSpace::KeepLocal)
        .unwrap();
    scene
        .world
        .set_parent(leaf_b, Some(b), ParentSpace::KeepLocal)
        .unwrap();
    mesh_on(&mut scene, leaf_a);
    mesh_on(&mut scene, leaf_b);
    scene.frame();

    scene
        .world
        .set_parent(b, None, ParentSpace::KeepLocal)
        .unwrap();
    scene
        .world
        .set_parent(a, Some(b), ParentSpace::KeepLocal)
        .unwrap();
    let merged = scene.frame();
    assert_eq!(merged.renderers.len(), 2);
    reset_renderer_view_reads();
    move_to(&mut scene.world, b, Vec3::X * 3.0);
    assert_eq!(scene.frame().renderers.len(), 2);
    assert!(renderer_view_reads() > 0);
    assert_eq!(renderer_work(&scene), ["renderer entries"]);
}

#[test]
fn removing_a_linked_ancestor_subtree_does_not_leave_stale_children() {
    let mut scene = Scene::new();
    let root = object(&mut scene.world);
    let middle = object(&mut scene.world);
    let leaf = object(&mut scene.world);
    scene
        .world
        .set_parent(middle, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    scene
        .world
        .set_parent(leaf, Some(middle), ParentSpace::KeepLocal)
        .unwrap();
    mesh_on(&mut scene, leaf);
    let survivor = object(&mut scene.world);
    mesh_on(&mut scene, survivor);
    assert_eq!(scene.frame().renderers.len(), 2);
    scene.world.destroy_object(root).unwrap();
    let after = scene.frame();
    assert_eq!(after.renderers.len(), 1);
    move_to(&mut scene.world, survivor, Vec3::Y * 2.0);
    assert_eq!(scene.frame().renderers.len(), 1);
}

#[test]
fn changing_a_skin_root_replaces_the_old_bone_links() {
    let mut scene = Scene::new();
    let old_bone = object(&mut scene.world);
    let new_bone = object(&mut scene.world);
    let old_parent = object(&mut scene.world);
    let new_parent = object(&mut scene.world);
    scene
        .world
        .set_parent(old_bone, Some(old_parent), ParentSpace::KeepLocal)
        .unwrap();
    scene
        .world
        .set_parent(new_bone, Some(new_parent), ParentSpace::KeepLocal)
        .unwrap();
    let skinned = object(&mut scene.world);
    let bone_root = |bone| {
        Some(SkinRoot {
            bone,
            bind_pose: Mat4::IDENTITY.to_cols_array(),
        })
    };
    let handle = scene
        .world
        .add_component(
            skinned,
            ComponentDesc::MeshRenderer(MeshRenderer {
                kind: RendererKind::Skinned,
                material_count: 1,
                slot_materials: vec![Some(scene.material)],
                skin: crate::SkinBinding {
                    drawn_mesh: 7,
                    root: bone_root(old_bone),
                },
                ..Default::default()
            }),
        )
        .unwrap();
    scene.frame();
    let ComponentDesc::MeshRenderer(mut renderer) =
        scene.world.component(handle).unwrap().desc.clone()
    else {
        panic!("renderer component changed type");
    };
    renderer.skin.root = bone_root(new_bone);
    scene
        .world
        .set_component(handle, ComponentDesc::MeshRenderer(renderer))
        .unwrap();
    scene.frame();

    reset_renderer_view_reads();
    move_to(&mut scene.world, old_parent, Vec3::X * 4.0);
    scene.frame();
    assert_eq!(renderer_view_reads(), 0);
    reset_renderer_view_reads();
    move_to(&mut scene.world, new_parent, Vec3::Y * 5.0);
    scene.frame();
    assert_eq!(renderer_view_reads(), 1);
}

#[test]
fn reparenting_a_renderer_ancestor_replaces_its_old_chain() {
    let mut scene = Scene::new();
    let former_parent = object(&mut scene.world);
    let ancestor = object(&mut scene.world);
    scene
        .world
        .set_parent(ancestor, Some(former_parent), ParentSpace::KeepLocal)
        .unwrap();
    for _ in 0..2 {
        let leaf = object(&mut scene.world);
        scene
            .world
            .set_parent(leaf, Some(ancestor), ParentSpace::KeepLocal)
            .unwrap();
        mesh_on(&mut scene, leaf);
    }
    scene.frame();
    let new_parent = object(&mut scene.world);
    scene
        .world
        .set_parent(ancestor, Some(new_parent), ParentSpace::KeepLocal)
        .unwrap();
    assert_eq!(scene.frame().renderers.len(), 2);
    reset_renderer_view_reads();
    move_to(&mut scene.world, new_parent, Vec3::X * 2.0);
    scene.frame();
    assert_eq!(renderer_view_reads(), 2);
    reset_renderer_view_reads();
    move_to(&mut scene.world, former_parent, Vec3::Y * 8.0);
    scene.frame();
    assert_eq!(renderer_view_reads(), 0);
}

#[test]
fn a_renderer_in_a_reused_slot_follows_only_its_own_ancestors() {
    let mut scene = Scene::new();
    let [former, current] = [(); 2].map(|()| object(&mut scene.world));
    let survivor = object(&mut scene.world);
    mesh_on(&mut scene, survivor);
    let removed = object(&mut scene.world);
    scene
        .world
        .set_parent(removed, Some(former), ParentSpace::KeepLocal)
        .unwrap();
    mesh_on(&mut scene, removed);
    scene.frame();
    scene.world.destroy_object(removed).unwrap();
    let replacement = object(&mut scene.world);
    assert_eq!(removed.0.slot, replacement.0.slot);
    scene
        .world
        .set_parent(replacement, Some(current), ParentSpace::KeepLocal)
        .unwrap();
    mesh_on(&mut scene, replacement);
    assert_eq!(scene.frame().renderers.len(), 2);
    reset_renderer_view_reads();
    move_to(&mut scene.world, former, Vec3::X);
    scene.frame();
    assert_eq!(renderer_view_reads(), 0);
    move_to(&mut scene.world, current, Vec3::X);
    scene.frame();
    assert_eq!(renderer_view_reads(), 1);
}

fn is_at_or_below(world: &World, start: ObjectHandle, ancestor: ObjectHandle) -> bool {
    let mut node = Some(start);
    while let Some(current) = node {
        if current == ancestor {
            return true;
        }
        node = world.parent(current).unwrap();
    }
    false
}

fn skinned_on(scene: &mut Scene, owner: ObjectHandle, bone: ObjectHandle) -> ComponentHandle {
    let renderer = MeshRenderer {
        kind: RendererKind::Skinned,
        material_count: 1,
        slot_materials: vec![Some(scene.material)],
        skin: crate::SkinBinding {
            drawn_mesh: 7,
            root: Some(SkinRoot {
                bone,
                bind_pose: Mat4::IDENTITY.to_cols_array(),
            }),
        },
        ..Default::default()
    };
    scene
        .world
        .add_component(owner, ComponentDesc::MeshRenderer(renderer))
        .unwrap()
}

fn set_bone(scene: &mut Scene, handle: ComponentHandle, bone: ObjectHandle) {
    let ComponentDesc::MeshRenderer(mut renderer) =
        scene.world.component(handle).unwrap().desc.clone()
    else {
        panic!("renderer component changed type");
    };
    renderer.skin.root = Some(SkinRoot {
        bone,
        bind_pose: Mat4::IDENTITY.to_cols_array(),
    });
    scene
        .world
        .set_component(handle, ComponentDesc::MeshRenderer(renderer))
        .unwrap();
}

/// Each take is compared with a fresh read, so a link the edits lose shows as a stale view.
#[test]
fn a_long_sequence_of_edits_keeps_every_take_equal_to_a_fresh_read() {
    let mut scene = Scene::new();
    let mut objects: Vec<_> = (0..12).map(|_| object(&mut scene.world)).collect();
    for &owner in &objects[6..] {
        mesh_on(&mut scene, owner);
    }
    let skinned = object(&mut scene.world);
    let mut bone = objects[0];
    let skin = skinned_on(&mut scene, skinned, bone);
    scene.frame();
    let mut seed = 9_341_u32;
    let mut next = |bound: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % bound
    };
    for step in 0_u8..240 {
        // One to three edits reach each take, so edits of one frame also meet each other.
        for _ in 0..=next(3) {
            let target = objects[next(objects.len())];
            let other = objects[next(objects.len())];
            match next(7) {
                0 | 1 if !is_at_or_below(&scene.world, other, target) => {
                    scene
                        .world
                        .set_parent(target, Some(other), ParentSpace::KeepLocal)
                        .unwrap();
                }
                2 => {
                    scene.world.set_active(target, next(3) > 0).unwrap();
                }
                3 => move_to(&mut scene.world, target, Vec3::splat(f32::from(step))),
                4 => {
                    let added = object(&mut scene.world);
                    scene
                        .world
                        .set_parent(added, Some(target), ParentSpace::KeepLocal)
                        .unwrap();
                    mesh_on(&mut scene, added);
                    objects.push(added);
                }
                5 if objects.len() > 8 && !is_at_or_below(&scene.world, bone, target) => {
                    scene.world.destroy_object(target).unwrap();
                    objects.retain(|&held| scene.world.parent(held).is_ok());
                }
                6 => {
                    bone = target;
                    set_bone(&mut scene, skin, bone);
                }
                _ => {}
            }
        }
        scene.frame();
    }
}
