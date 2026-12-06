use super::WorldGraphics;
use crate::handles::arena_visits;
use crate::ui::CanvasRenderer;
use crate::{ComponentDesc, ObjectDesc, ObjectHandle, ParentSpace, World, WorldSettings};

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
