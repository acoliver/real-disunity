//! Renderer view revisions: a view keeps its revision while nothing about its renderer
//! changes, and takes a new one when any field of the view changes.
use super::*;

fn pair_with_handles() -> (
    Scene,
    ObjectHandle,
    ComponentHandle,
    ObjectHandle,
    ComponentHandle,
) {
    let mut scene = Scene::new();
    let a = object(&mut scene.world);
    let a_handle = renderer(&mut scene.world, a, scene.material);
    let b = object(&mut scene.world);
    let b_handle = renderer(&mut scene.world, b, scene.material);
    let _ = scene.frame();
    (scene, a, a_handle, b, b_handle)
}

fn edit_renderer(world: &mut World, handle: ComponentHandle, edit: impl FnOnce(&mut MeshRenderer)) {
    let ComponentDesc::MeshRenderer(mut settings) = world.component(handle).unwrap().desc.clone()
    else {
        panic!("not a mesh renderer");
    };
    edit(&mut settings);
    world
        .set_component(handle, ComponentDesc::MeshRenderer(settings))
        .unwrap();
}

#[test]
fn renderer_revision_keeps_when_unchanged_across_takes() {
    let (mut scene, _, _, _, _) = pair_with_handles();
    let first = scene.frame();
    let second = scene.frame();
    assert_eq!(
        second.renderer_revisions.as_slice(),
        first.renderer_revisions.as_slice()
    );
    assert_eq!(
        second.renderer_content_revisions.as_slice(),
        first.renderer_content_revisions.as_slice()
    );
}

#[test]
fn renderer_revision_changes_on_own_transform_move() {
    let (mut scene, a, _, _, _) = pair_with_handles();
    let first = scene.frame();
    move_to(&mut scene.world, a, Vec3::X);
    let moved = scene.frame();
    assert_ne!(
        moved.renderer_revisions[0], first.renderer_revisions[0],
        "own transform move must give a new revision"
    );
    assert_eq!(
        moved.renderer_content_revisions[0], first.renderer_content_revisions[0],
        "own transform move must keep its content revision"
    );
    assert_eq!(
        moved.renderer_content_revisions[1],
        first.renderer_content_revisions[1]
    );
    assert_eq!(
        moved.renderer_revisions[1], first.renderer_revisions[1],
        "the other renderer keeps its revision"
    );
}

#[test]
fn renderer_revision_changes_on_ancestor_transform_move() {
    let mut scene = Scene::new();
    let parent = object(&mut scene.world);
    let child = object(&mut scene.world);
    scene
        .world
        .set_parent(child, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    renderer(&mut scene.world, child, scene.material);
    let peer = object(&mut scene.world);
    renderer(&mut scene.world, peer, scene.material);
    let first = scene.frame();
    move_to(&mut scene.world, parent, Vec3::Y * 2.0);
    let moved = scene.frame();
    assert_ne!(moved.renderer_revisions[0], first.renderer_revisions[0]);
    assert_eq!(
        moved.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
    assert_eq!(moved.renderer_revisions[1], first.renderer_revisions[1]);
    assert_eq!(
        moved.renderer_content_revisions[1],
        first.renderer_content_revisions[1]
    );
}

#[test]
fn renderer_revision_changes_on_material_slot_change() {
    let (mut scene, _, a_handle, _, _) = pair_with_handles();
    let first = scene.frame();
    let shader = scene.world.material(scene.material).unwrap().shader;
    let other = scene.world.create_material(shader).unwrap();
    scene.frame();
    edit_renderer(&mut scene.world, a_handle, |settings| {
        settings.slot_materials = vec![Some(other)];
    });
    let edited = scene.frame();
    assert_ne!(edited.renderer_revisions[0], first.renderer_revisions[0]);
    assert_ne!(
        edited.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
    assert_eq!(edited.renderer_revisions[1], first.renderer_revisions[1]);
    assert_eq!(
        edited.renderer_content_revisions[1],
        first.renderer_content_revisions[1]
    );
}

#[test]
fn renderer_revision_changes_on_property_block_change() {
    let (mut scene, _, _, _, b_handle) = pair_with_handles();
    let first = scene.frame();
    let mut block = ShaderProperties::default();
    block
        .set(PropertyValue::Float("_Strength".into(), 4.0))
        .unwrap();
    edit_renderer(&mut scene.world, b_handle, |settings| {
        settings.property_block = Some(block);
    });
    let edited = scene.frame();
    assert_ne!(edited.renderer_revisions[1], first.renderer_revisions[1]);
    assert_ne!(
        edited.renderer_content_revisions[1],
        first.renderer_content_revisions[1]
    );
    assert_eq!(edited.renderer_revisions[0], first.renderer_revisions[0]);
    assert_eq!(
        edited.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
}

#[test]
fn renderer_revision_changes_on_layer_change() {
    let (mut scene, a, _, _, _) = pair_with_handles();
    let first = scene.frame();
    scene.world.set_layer(a, 2).unwrap();
    let layered = scene.frame();
    assert_ne!(layered.renderer_revisions[0], first.renderer_revisions[0]);
    assert_ne!(
        layered.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
    assert_eq!(layered.renderer_revisions[1], first.renderer_revisions[1]);
    assert_eq!(
        layered.renderer_content_revisions[1],
        first.renderer_content_revisions[1]
    );
}

#[test]
fn unrelated_renderer_change_leaves_revision_alone() {
    let (mut scene, _, _, _, b_handle) = pair_with_handles();
    let first = scene.frame();
    edit_renderer(&mut scene.world, b_handle, |settings| {
        settings.sorting_order = 9;
    });
    let edited = scene.frame();
    assert_eq!(edited.renderer_revisions[0], first.renderer_revisions[0]);
    assert_eq!(
        edited.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
    assert_ne!(edited.renderer_revisions[1], first.renderer_revisions[1]);
    assert_ne!(
        edited.renderer_content_revisions[1],
        first.renderer_content_revisions[1]
    );
}

/// Creates a material no renderer uses, which makes the next take read every renderer again.
fn create_unused_material(scene: &mut Scene) {
    let shader = scene
        .world
        .create_shader(WorldShader {
            name: "Unused".into(),
            source: None,
        })
        .unwrap();
    scene.world.create_material(shader).unwrap();
}

fn assert_full_read(scene: &Scene) {
    let rebuilds = &scene.world.graphics.snapshot_rebuilds;
    assert!(rebuilds.contains(&"renderers"), "rebuilt {rebuilds:?}");
}

#[test]
fn full_read_keeps_moved_content_revision_and_updates_edited_renderer() {
    let (mut scene, a, _, _, b_handle) = pair_with_handles();
    let first = scene.frame();
    move_to(&mut scene.world, a, Vec3::X);
    edit_renderer(&mut scene.world, b_handle, |settings| {
        settings.sorting_order = 13;
    });
    create_unused_material(&mut scene);
    let reread = scene.frame();
    assert_full_read(&scene);
    assert_ne!(reread.renderer_revisions[0], first.renderer_revisions[0]);
    assert_eq!(
        reread.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
    assert_ne!(
        reread.renderer_content_revisions[1],
        first.renderer_content_revisions[1]
    );
}

#[test]
fn merged_table_content_equals_full_read() {
    // The verify-graphics-snapshot path compares every take against a fresh read;
    // this asserts content equality still holds after a merge that reuses views,
    // and that revisions ignore content equality (they may differ freely).
    let (mut scene, _, _, _, _) = pair_with_handles();
    let _ = scene.frame();
    let added = object(&mut scene.world);
    renderer(&mut scene.world, added, scene.material);
    let merged = scene.frame();
    assert_eq!(merged.renderers.len(), 3);
    assert_eq!(merged.renderer_revisions.len(), merged.renderers.len());
    assert_eq!(
        merged.renderer_content_revisions.len(),
        merged.renderers.len()
    );
    // Two consecutive takes of the same content are equal, including revisions.
    let again = scene.frame();
    assert_eq!(again, merged);
    let mut identity_only = merged.clone();
    identity_only.renderer_revisions.make_mut()[0] += 1;
    identity_only.renderer_content_revisions.make_mut()[0] += 1;
    assert_eq!(identity_only, merged);
    assert_eq!(
        again.renderer_revisions.as_slice(),
        merged.renderer_revisions.as_slice()
    );
}

#[test]
fn a_move_changes_the_revision_when_every_renderer_is_read_again() {
    let (mut scene, a, _, _, _) = pair_with_handles();
    let first = scene.frame();
    move_to(&mut scene.world, a, Vec3::X);
    create_unused_material(&mut scene);
    let moved = scene.frame();
    assert_full_read(&scene);
    assert_ne!(moved.renderer_revisions[0], first.renderer_revisions[0]);
}

#[test]
fn an_edit_changes_the_revision_when_every_renderer_is_read_again() {
    let (mut scene, _, _, _, b_handle) = pair_with_handles();
    let first = scene.frame();
    edit_renderer(&mut scene.world, b_handle, |settings| {
        settings.sorting_order = 9;
    });
    create_unused_material(&mut scene);
    let edited = scene.frame();
    assert_full_read(&scene);
    assert_ne!(edited.renderer_revisions[1], first.renderer_revisions[1]);
}

#[test]
fn a_move_changes_the_revision_across_a_resync() {
    let (mut scene, a, _, _, _) = pair_with_handles();
    let first = scene.frame();
    move_to(&mut scene.world, a, Vec3::X);
    force_resync(&mut scene);
    let moved = scene.frame();
    assert_ne!(moved.renderer_revisions[0], first.renderer_revisions[0]);
    assert_eq!(
        moved.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
}

#[test]
fn a_move_changes_the_revision_while_bodies_interpolate() {
    let (mut scene, a, _, _, _) = pair_with_handles();
    let falling = object(&mut scene.world);
    scene
        .world
        .add_component(
            falling,
            ComponentDesc::Body2d(crate::physics2d::Body2d {
                interpolation: crate::physics2d::Interpolation::Interpolate,
                ..Default::default()
            }),
        )
        .unwrap();
    scene
        .world
        .advance(crate::TimeSpan::new(2, 100).unwrap())
        .unwrap();
    assert!(scene.world.has_step_poses());
    let first = scene.frame();
    move_to(&mut scene.world, a, Vec3::X);
    let moved = scene.frame();
    assert_full_read(&scene);
    assert_ne!(moved.renderer_revisions[0], first.renderer_revisions[0]);
    assert_eq!(
        moved.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
}

#[test]
fn group_origin_move_changes_full_revision_without_changing_content_revision() {
    let mut scene = Scene::new();
    let group = object(&mut scene.world);
    scene
        .world
        .add_component(
            group,
            ComponentDesc::SortingGroup(crate::SortingGroup::default()),
        )
        .unwrap();
    let child = object(&mut scene.world);
    scene
        .world
        .set_parent(child, Some(group), ParentSpace::KeepLocal)
        .unwrap();
    renderer(&mut scene.world, child, scene.material);
    let first = scene.frame();
    move_to(&mut scene.world, group, Vec3::X);
    let moved = scene.frame();
    assert_ne!(moved.renderer_revisions[0], first.renderer_revisions[0]);
    assert_eq!(
        moved.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
}

#[test]
fn sorting_group_order_change_changes_content_revision() {
    let mut scene = Scene::new();
    let group = object(&mut scene.world);
    let group_handle = scene
        .world
        .add_component(
            group,
            ComponentDesc::SortingGroup(crate::SortingGroup::default()),
        )
        .unwrap();
    let child = object(&mut scene.world);
    scene
        .world
        .set_parent(child, Some(group), ParentSpace::KeepLocal)
        .unwrap();
    renderer(&mut scene.world, child, scene.material);
    let first = scene.frame();
    scene
        .world
        .set_component(
            group_handle,
            ComponentDesc::SortingGroup(crate::SortingGroup {
                sorting_order: 1,
                ..Default::default()
            }),
        )
        .unwrap();
    let changed = scene.frame();
    assert_ne!(changed.renderer_revisions[0], first.renderer_revisions[0]);
    assert_ne!(
        changed.renderer_content_revisions[0],
        first.renderer_content_revisions[0]
    );
}

#[test]
fn unchanged_renderers_keep_their_revisions_when_every_renderer_is_read_again() {
    let (mut scene, a, _, _, _) = pair_with_handles();
    move_to(&mut scene.world, a, Vec3::X);
    let first = scene.frame();
    create_unused_material(&mut scene);
    let reread = scene.frame();
    assert_full_read(&scene);
    assert_eq!(
        reread.renderer_revisions.as_slice(),
        first.renderer_revisions.as_slice()
    );
}
