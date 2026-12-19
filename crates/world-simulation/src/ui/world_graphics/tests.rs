use super::WorldGraphics;
use crate::handles::arena_visits;
use crate::ui::{Canvas, CanvasGroup, CanvasMode, CanvasRenderer, RectTransform};
use crate::{
    ComponentDesc, ComponentHandle, ObjectDesc, ObjectHandle, ParentSpace, World, WorldSettings,
};

fn object(world: &mut World, parent: Option<ObjectHandle>) -> ObjectHandle {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    if parent.is_some() {
        world
            .set_parent(object, parent, ParentSpace::KeepLocal)
            .unwrap();
    }
    object
}

#[test]
fn renderer_leaves_keep_depth_first_order_without_scanning_unrelated_objects() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let root = object(&mut world, None);
    let other_root = object(&mut world, None);
    let first = object(&mut world, Some(root));
    let second = object(&mut world, Some(root));
    let grandchild = object(&mut world, Some(first));
    for _ in 0..100 {
        object(&mut world, Some(other_root));
    }
    let mut renderer = |owner| {
        world
            .add_component(
                owner,
                ComponentDesc::CanvasRenderer(CanvasRenderer::default()),
            )
            .unwrap()
    };
    let d = renderer(other_root);
    let c = renderer(second);
    let b = renderer(grandchild);
    let a = renderer(first);
    let leaves = vec![(other_root, d), (second, c), (grandchild, b), (first, a)];
    arena_visits();
    assert_eq!(
        WorldGraphics::ordered(&world, leaves).collect::<Vec<_>>(),
        [a, b, c, d]
    );
    assert_eq!(
        arena_visits(),
        0,
        "ordering the selected renderers needs no full object walk"
    );
}

/// A frame-long ancestry cache must answer every question, including after an edit that changes
/// what a node reads: the component list, the owner or the active flag.
#[test]
fn a_shared_ancestry_cache_sees_mid_frame_edits() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let leaf = admitted_chain(&mut world);
    let mut ancestry = WorldGraphics::default();
    assert!(admits(&mut ancestry, &mut world, leaf));
    world.remove_component(rect_of(&world, leaf)).unwrap();
    assert!(
        !admits(&mut ancestry, &mut world, leaf),
        "a rect removed mid-frame stops the admit"
    );
}

#[test]
fn a_shared_ancestry_cache_sees_a_destroyed_owner() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let leaf = admitted_chain(&mut world);
    let mut ancestry = WorldGraphics::default();
    assert!(admits(&mut ancestry, &mut world, leaf));
    world.destroy_object(leaf).unwrap();
    assert!(
        !admits(&mut ancestry, &mut world, leaf),
        "a destroyed owner no longer admits"
    );
}

#[test]
fn a_shared_ancestry_cache_sees_an_active_change() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let leaf = admitted_chain(&mut world);
    let mut ancestry = WorldGraphics::default();
    assert!(admits(&mut ancestry, &mut world, leaf));
    world.set_active(leaf, false).unwrap();
    let root = world.parent(leaf).unwrap().unwrap();
    let leaf_active = world.live_object(leaf).unwrap().active;
    let root_active = world.live_object(root).unwrap().active;
    assert!(root_active && !leaf_active, "the owner is inactive");
    assert!(
        !admits(&mut ancestry, &mut world, leaf),
        "an inactive owner no longer admits"
    );
}

/// One cache reused across the edits, which is what a frame's records do.
fn admits(ancestry: &mut WorldGraphics, world: &mut World, leaf: ObjectHandle) -> bool {
    ancestry.admits(world, leaf, &CanvasRenderer::default())
}

fn rect_of(world: &World, object: ObjectHandle) -> ComponentHandle {
    world
        .published_components()
        .find(|stored| {
            stored.object == object && matches!(stored.desc, ComponentDesc::RectTransform(_))
        })
        .map(|stored| stored.handle)
        .expect("a rect")
}

fn admitted_chain(world: &mut World) -> ObjectHandle {
    let root = object(world, None);
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::WorldSpace,
                ..Default::default()
            }),
        )
        .unwrap();
    let leaf = object(world, Some(root));
    world
        .add_component(leaf, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    leaf
}
