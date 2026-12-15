use super::*;
use crate::graphics::{MaterialEdit, PropertyValue, WorldShader};
use crate::presentation::Camera;
use crate::{
    ComponentHandle, LocalTransform, MeshFilter, MeshRenderer, ObjectDesc, ParentSpace,
    WorldSettings,
};
use glam::Vec3;

fn object(world: &mut World) -> ObjectHandle {
    world.create_object(ObjectDesc::default()).unwrap()
}

fn add_filter(world: &mut World, owner: ObjectHandle) -> ComponentHandle {
    world
        .add_component(owner, ComponentDesc::MeshFilter(filter(1)))
        .unwrap()
}

fn filter(mesh: u64) -> MeshFilter {
    MeshFilter {
        mesh,
        drawn_mesh: mesh,
    }
}

fn add_renderer(world: &mut World, owner: ObjectHandle) -> ComponentHandle {
    world
        .add_component(owner, ComponentDesc::MeshRenderer(MeshRenderer::default()))
        .unwrap()
}

fn mesh(world: &mut World) -> ObjectHandle {
    let owner = object(world);
    add_filter(world, owner);
    add_renderer(world, owner);
    owner
}

fn parent(world: &mut World, child: ObjectHandle, parent: ObjectHandle) {
    world
        .set_parent(child, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
}

fn move_to(world: &mut World, owner: ObjectHandle, translation: Vec3) {
    world
        .set_local_transform(
            owner,
            LocalTransform {
                translation,
                ..Default::default()
            },
        )
        .unwrap();
}

fn check(world: &World, order: &[ObjectHandle]) {
    let actual = extract_mesh_objects(world).unwrap();
    let full = MeshExtraction::new(
        world,
        ScreenCamera::new(world)
            .selected()
            .unwrap()
            .map_or(u32::MAX, |selected| selected.camera.culling_mask),
    )
    .read_all()
    .unwrap();
    assert_eq!(actual, full);
    assert_eq!(
        actual.iter().map(|mesh| mesh.object).collect::<Vec<_>>(),
        order
    );
}

#[test]
fn mesh_cursor_matches_fresh_extraction_and_component_slot_order_after_each_edit() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let child = object(&mut world);
    let child_filter = add_filter(&mut world, child);
    let root = mesh(&mut world);
    let renderer = add_renderer(&mut world, child);
    let other = mesh(&mut world);
    parent(&mut world, child, root);
    let order = [root, child, other];
    check(&world, &order);

    move_to(&mut world, root, Vec3::X);
    check(&world, &order);
    move_to(&mut world, child, Vec3::Y);
    check(&world, &order);
    parent(&mut world, child, other);
    check(&world, &order);
    world.set_active(other, false).unwrap();
    check(&world, &[root]);
    world.set_active(other, true).unwrap();
    check(&world, &order);
    let without_child = [root, other];
    for enabled in [false, true] {
        edit_renderer(&mut world, renderer, |r| r.switches.enabled = enabled);
        check(&world, if enabled { &order[..] } else { &without_child });
    }
    change_material(&mut world, renderer, &order);
    world
        .set_component(child_filter, ComponentDesc::MeshFilter(filter(2)))
        .unwrap();
    check(&world, &order);
    change_camera_visibility(&mut world, child, root, other);

    world.remove_component(renderer).unwrap();
    check(&world, &[root, other]);
    add_renderer(&mut world, child);
    check(&world, &order);
    world.destroy_object(root).unwrap();
    check(&world, &[child, other]);
    let replacement = mesh(&mut world);
    assert_ne!(root, replacement);
    check(&world, &[replacement, child, other]);
}

fn edit_renderer(world: &mut World, handle: ComponentHandle, edit: impl FnOnce(&mut MeshRenderer)) {
    let ComponentDesc::MeshRenderer(mut renderer) = world.component(handle).unwrap().desc.clone()
    else {
        panic!("expected mesh renderer");
    };
    edit(&mut renderer);
    world
        .set_component(handle, ComponentDesc::MeshRenderer(renderer))
        .unwrap();
}

fn change_material(world: &mut World, renderer: ComponentHandle, order: &[ObjectHandle]) {
    let shader = world
        .create_shader(WorldShader {
            name: "Test".into(),
            source: None,
        })
        .unwrap();
    let material = world.create_material(shader).unwrap();
    edit_renderer(world, renderer, |r| {
        r.material_count = 1;
        r.slot_materials = vec![Some(material)];
    });
    check(world, order);
    world
        .edit_material(
            material,
            MaterialEdit::Property(PropertyValue::Vector(MAIN_COLOR.into(), [0.25; 4])),
        )
        .unwrap();
    check(world, order);
    assert_eq!(
        extract_mesh_objects(world).unwrap()[1].slots[0]
            .color
            .map(f32::to_bits),
        [0.25_f32.to_bits(); 4]
    );
    world.destroy_material(material).unwrap();
    check(world, order);
}

fn change_camera_visibility(
    world: &mut World,
    child: ObjectHandle,
    root: ObjectHandle,
    other: ObjectHandle,
) {
    let camera_owner = object(world);
    let camera = Camera {
        culling_mask: 1,
        ..Default::default()
    };
    let handle = world
        .add_component(camera_owner, ComponentDesc::Camera(camera))
        .unwrap();
    check(world, &[root, child, other]);
    world.set_layer(child, 4).unwrap();
    check(world, &[root, other]);
    world
        .set_component(
            handle,
            ComponentDesc::Camera(Camera {
                culling_mask: u32::MAX,
                ..camera
            }),
        )
        .unwrap();
    check(world, &[root, child, other]);
}

fn count(world: &World) -> usize {
    RECOMPUTED.set(Some(0));
    extract_mesh_objects(world).unwrap();
    RECOMPUTED.replace(None).unwrap()
}

#[test]
fn mesh_cursor_recomputes_only_changed_meshes_and_rebuilds_after_log_overflow() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let root = mesh(&mut world);
    let branch = mesh(&mut world);
    let leaf = mesh(&mut world);
    let unrelated = mesh(&mut world);
    parent(&mut world, branch, root);
    parent(&mut world, leaf, branch);

    let first = count(&world);
    let idle = count(&world);
    move_to(&mut world, leaf, Vec3::X);
    let moved_leaf = count(&world);
    move_to(&mut world, root, Vec3::Y);
    let moved_parent = count(&world);
    for index in 0_u32..5000 {
        world
            .set_layer(unrelated, if index % 2 == 0 { 1 } else { 2 })
            .unwrap();
    }
    let resynced = count(&world);
    let idle_after_resync = count(&world);
    assert_eq!(
        [
            first,
            idle,
            moved_leaf,
            moved_parent,
            resynced,
            idle_after_resync
        ],
        [4, 0, 1, 3, 4, 0]
    );
}

#[cfg(feature = "ui")]
mod held_frames {
    use super::*;

    fn mesh_frames() -> [crate::presentation::frame::PresentationFrame; 3] {
        use crate::presentation::frame::extract_frame;
        use crate::ui::{FontBook, UiLimits};

        let mut world = World::new(WorldSettings::default()).unwrap();
        let fonts = FontBook::new(UiLimits::default()).unwrap();
        let root = object(&mut world);
        let [steady, leaf] = [object(&mut world), object(&mut world)];
        for owner in [steady, leaf] {
            add_filter(&mut world, owner);
            let renderer = add_renderer(&mut world, owner);
            edit_renderer(&mut world, renderer, |r| r.material_count = 2);
        }
        parent(&mut world, leaf, root);

        [Vec3::ZERO, Vec3::ZERO, Vec3::X].map(|translation| {
            if translation != Vec3::ZERO {
                move_to(&mut world, leaf, translation);
            }
            let frame = extract_frame(&mut world, &fonts, [80, 60]).unwrap();
            let fresh = MeshExtraction::new(&world, u32::MAX).read_all().unwrap();
            assert_eq!(
                fresh.iter().map(|entry| entry.object).collect::<Vec<_>>(),
                [steady, leaf]
            );
            assert!(
                frame
                    .mesh_objects
                    .iter()
                    .map(std::sync::Arc::as_ref)
                    .eq(&fresh)
            );
            assert!(
                frame
                    .mesh_objects
                    .iter()
                    .all(|entry| !entry.slots.is_empty())
            );
            frame
        })
    }

    #[test]
    fn mesh_frames_match_fresh_values_and_keep_the_old_pose_after_a_leaf_moves() {
        let [first, idle, moved] = mesh_frames();
        assert_eq!(first.mesh_objects, idle.mesh_objects);
        assert_eq!(first.mesh_objects[0], moved.mesh_objects[0]);
        assert_eq!(first.mesh_objects[1].slots, moved.mesh_objects[1].slots);
        let leaf_x = |mesh: &MeshObject| mesh.local_to_world[12].to_bits();
        assert_eq!(leaf_x(&first.mesh_objects[1]), 0_f32.to_bits());
        assert_eq!(leaf_x(&moved.mesh_objects[1]), 1_f32.to_bits());
    }

    fn shares_slots(before: &MeshObject, after: &MeshObject) -> bool {
        std::ptr::eq(before.slots.as_ptr(), after.slots.as_ptr())
    }

    #[test]
    fn mesh_frames_share_slot_payloads_until_the_renderer_changes() {
        let [first, idle, moved] = mesh_frames();
        let [steady, leaf] = [0, 1];
        assert_eq!(
            [
                shares_slots(&first.mesh_objects[steady], &idle.mesh_objects[steady]),
                shares_slots(&first.mesh_objects[leaf], &idle.mesh_objects[leaf]),
                shares_slots(&idle.mesh_objects[steady], &moved.mesh_objects[steady]),
                shares_slots(&idle.mesh_objects[leaf], &moved.mesh_objects[leaf]),
            ],
            [true, true, true, false],
            "held frame slots must share the unchanged renderer payloads"
        );
    }
}
