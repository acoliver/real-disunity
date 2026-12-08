use super::*;
use crate::{LocalTransform, ObjectDesc, ParentSpace, WorldSettings, handles::arena_visits};

fn mesh(world: &mut World, owner: ObjectHandle) -> (ComponentHandle, ComponentHandle) {
    let renderer = world
        .add_component(owner, ComponentDesc::MeshRenderer(MeshRenderer::default()))
        .unwrap();
    let filter = world
        .add_component(
            owner,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 1,
                drawn_mesh: 1,
            }),
        )
        .unwrap();
    (renderer, filter)
}

fn world() -> World {
    World::new(WorldSettings::default()).unwrap()
}

fn object(world: &mut World) -> ObjectHandle {
    world.create_object(ObjectDesc::default()).unwrap()
}

fn captured(world: &mut World, mask: u32) -> Vec<ComponentHandle> {
    let index = world.set_for(mask);
    world.graphics.render_sets.sets[index as usize].clone()
}

fn check_masks(world: &mut World) {
    for mask in [0, 1, 1 << 4, u32::MAX] {
        let scan = world.drawable_renderers(mask);
        assert_eq!(captured(world, mask), scan, "mask {mask:#x}");
    }
}

#[test]
fn perf20_renderer_unchanged_update_does_not_scan_component_arena() {
    let mut world = world();
    let owner = object(&mut world);
    let (renderer, _) = mesh(&mut world, owner);
    for _ in 0..64 {
        object(&mut world);
    }
    assert_eq!(captured(&mut world, 1), [renderer]);
    world.graphics.begin_frame();
    world.enable_graphics_measurements();
    arena_visits();
    assert_eq!(captured(&mut world, 1), [renderer]);
    assert!(captured(&mut world, 1 << 4).is_empty());
    let visits = arena_visits();
    let scans = world.take_graphics_measurements().unwrap().renderer_scans;
    eprintln!("unchanged renderer update: {scans} scans, {visits} arena slots");
    assert_eq!((scans, visits), (0, 0));
}

#[test]
fn perf20_renderer_index_matches_scan_across_component_edits() {
    let mut world = world();
    let first = object(&mut world);
    let second = object(&mut world);
    let (a, filter) = mesh(&mut world, first);
    let (b, _) = mesh(&mut world, second);
    check_masks(&mut world);
    world.remove_component(a).unwrap();
    check_masks(&mut world);
    let mut renderer = MeshRenderer::default();
    let reused = world
        .add_component(first, ComponentDesc::MeshRenderer(renderer.clone()))
        .unwrap();
    assert_eq!(captured(&mut world, 1), [reused, b]);
    check_masks(&mut world);
    for enabled in [false, true] {
        renderer.switches.enabled = enabled;
        world
            .set_component(reused, ComponentDesc::MeshRenderer(renderer.clone()))
            .unwrap();
        check_masks(&mut world);
    }
    world
        .set_component(filter, ComponentDesc::MeshFilter(MeshFilter::default()))
        .unwrap();
    check_masks(&mut world);
    world
        .set_component(
            filter,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 2,
                drawn_mesh: 2,
            }),
        )
        .unwrap();
    check_masks(&mut world);
}

#[test]
fn perf20_renderer_index_matches_scan_across_object_edits() {
    let mut world = world();
    let root = object(&mut world);
    let first = object(&mut world);
    let second = object(&mut world);
    mesh(&mut world, first);
    mesh(&mut world, second);
    check_masks(&mut world);
    world.set_layer(first, 4).unwrap();
    check_masks(&mut world);
    world.set_active(root, false).unwrap();
    world
        .set_parent(first, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    check_masks(&mut world);
    world.set_active(root, true).unwrap();
    world
        .set_local_transform(
            root,
            LocalTransform {
                translation: glam::Vec3::X,
                ..Default::default()
            },
        )
        .unwrap();
    check_masks(&mut world);
    world.destroy_object(first).unwrap();
    check_masks(&mut world);
}

#[test]
fn perf20_renderer_index_handles_construction_staging_and_log_overflow() {
    let mut world = world();
    let construction = world.begin_construction().unwrap();
    let owner = world
        .create_object_in(construction, ObjectDesc::default())
        .unwrap();
    let (_, filter) = mesh(&mut world, owner);
    check_masks(&mut world);
    world.publish_construction(construction).unwrap();
    check_masks(&mut world);
    world.stage_for_test();
    world
        .set_component(filter, ComponentDesc::MeshFilter(MeshFilter::default()))
        .unwrap();
    check_masks(&mut world);
    world.roll_back_for_test();
    check_masks(&mut world);
    for i in 0..4100 {
        world
            .set_layer(owner, if i % 2 == 0 { 0 } else { 4 })
            .unwrap();
    }
    check_masks(&mut world);
}
