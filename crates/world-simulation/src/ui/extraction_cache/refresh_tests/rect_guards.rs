//! The conditions under which a layout change must rebuild every row, each compared with a
//! partition built from nothing.
use super::*;
use crate::graphics::{MaterialId, ShaderSource, WorldShader};
use crate::{ComponentKind, ComponentSnapshot};

fn inputs_of<'a>(world: &'a World, fonts: &'a FontBook) -> inputs::RefreshInputs<'a> {
    inputs::RefreshInputs {
        world,
        fonts,
        viewport: [640, 480],
        camera: None,
    }
}

fn refresh(partition: &mut Partition, f: &Fixture, flags: u8) {
    let inputs = inputs_of(&f.world, &f.fonts);
    partition
        .refresh(&inputs, f.root, flags, &BTreeSet::new(), None)
        .unwrap();
}

fn cold_partition(f: &Fixture) -> Partition {
    let mut partition = Partition::default();
    refresh(&mut partition, f, TOPOLOGY);
    partition
}

fn build_rows(partition: &mut Partition, f: &Fixture, stale: Option<&BTreeSet<ObjectHandle>>) {
    let components: Vec<ComponentSnapshot> = f
        .world
        .owned_components(&partition.nodes)
        .into_iter()
        .filter_map(|handle| f.world.component_store().get(handle.0).cloned())
        .collect();
    let components: Vec<_> = components.iter().collect();
    partition.build_rows(&inputs_of(&f.world, &f.fonts), &components, stale);
}

/// Replaces the stored parent without the checks of `set_parent`, and returns the old one.
fn replace_parent(
    world: &mut World,
    object: ObjectHandle,
    parent: Option<ObjectHandle>,
) -> Option<ObjectHandle> {
    std::mem::replace(&mut world.objects.get_mut(object.0).unwrap().parent, parent)
}

/// An object of another world, which every ancestry walk in `world` rejects.
fn foreign_object(world: &World) -> ObjectHandle {
    let mut foreign = World::new(WorldSettings::default()).unwrap();
    let object = foreign.create_object(ObjectDesc::default()).unwrap();
    assert!(!world.object_alive(object));
    object
}

fn component_of(world: &World, object: ObjectHandle, kind: ComponentKind) -> ComponentHandle {
    world
        .owned_components(&[object])
        .into_iter()
        .find(|handle| world.component(*handle).unwrap().desc.kind() == kind)
        .unwrap()
}

fn move_rect(world: &mut World, object: ObjectHandle, x: f32) {
    let handle = component_of(world, object, ComponentKind::RectTransform);
    let ComponentDesc::RectTransform(mut rect) = world.component(handle).unwrap().desc else {
        unreachable!()
    };
    rect.anchored_position.x = x;
    world
        .set_component(handle, ComponentDesc::RectTransform(rect))
        .unwrap();
}

fn add_rect(world: &mut World, object: ObjectHandle) {
    let rect = ComponentDesc::RectTransform(RectTransform::default());
    world.add_component(object, rect).unwrap();
}

fn remove_rect(world: &mut World, object: ObjectHandle) {
    let handle = component_of(world, object, ComponentKind::RectTransform);
    world.destroy_component(handle).unwrap();
}

/// A drawn child of `parent` that has no rectangle yet, so it has no rows.
fn child_without_rect(world: &mut World, parent: ObjectHandle) -> ObjectHandle {
    let child = world.create_object(ObjectDesc::default()).unwrap();
    world
        .set_parent(child, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    world
        .add_component(child, ComponentDesc::CanvasRenderer(drawn_renderer()))
        .unwrap();
    child
}

/// Makes `object` a mask with a push and a pop draw.
fn make_mask(world: &mut World, object: ObjectHandle) {
    let shader = world
        .create_shader(WorldShader {
            name: "synthetic mask".into(),
            source: Some(ShaderSource {
                file: "synthetic-mask".into(),
                path_id: 1,
            }),
        })
        .unwrap();
    let [push, pop]: [MaterialId; 2] = [(); 2].map(|()| world.create_material(shader).unwrap());
    let handle = component_of(world, object, ComponentKind::CanvasRenderer);
    world
        .set_component(
            handle,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                material_count: 1,
                world_material: Some(push),
                pop_material_count: 1,
                pop_world_material: Some(pop),
                ..drawn_renderer()
            }),
        )
        .unwrap();
}

/// The hierarchy order of the single pop draw.
fn pop_order(partition: &Partition) -> usize {
    let mut pops = partition.rows.graphics.iter().map(|(_, row)| row);
    let pop = pops.find(|row| row.pop_of.is_some()).unwrap();
    assert!(pops.all(|row| row.pop_of.is_none()));
    pop.hierarchy_order
}

fn rect_order(partition: &Partition, object: ObjectHandle) -> usize {
    let layout = partition.layout.as_ref().unwrap().as_ref().unwrap();
    layout.rect(object).unwrap().hierarchy_order
}

#[test]
fn stored_error_rebuilds_rows() {
    let mut f = Fixture::new();
    let [sibling, broken] = f.leaves;
    let mut partition = cold_partition(&f);
    let foreign = foreign_object(&f.world);
    let parent = replace_parent(&mut f.world, broken, Some(foreign));
    build_rows(&mut partition, &f, None);
    assert!(partition.rows.graphic_error.is_some());

    replace_parent(&mut f.world, broken, parent);
    move_rect(&mut f.world, sibling, 11.0);
    refresh(&mut partition, &f, LAYOUT);
    assert!(
        partition.rows.graphic_error.is_none(),
        "STORED_GUARD: the repaired object still reports its error"
    );
    assert_eq!(
        partition.rows.graphics,
        cold_partition(&f).rows.graphics,
        "STORED_GUARD: the repaired object has no row"
    );
}

#[test]
fn fresh_error_rebuilds_rows() {
    let mut f = Fixture::new();
    let [first, second] = f.leaves;
    let mut partition = cold_partition(&f);
    let mut whole = cold_partition(&f);
    let foreign = foreign_object(&f.world);
    for leaf in [first, second] {
        replace_parent(&mut f.world, leaf, Some(foreign));
    }
    build_rows(&mut whole, &f, None);
    assert!(whole.rows.graphic_error.is_some());

    build_rows(&mut partition, &f, Some(&BTreeSet::from([second])));
    assert_eq!(
        format!("{:?}", partition.rows.graphic_error),
        format!("{:?}", whole.rows.graphic_error),
        "FRESH_GUARD: a partial build reports another error than a whole one"
    );
    assert_eq!(
        partition.rows.graphics, whole.rows.graphics,
        "FRESH_GUARD: a partial build with an error kept old rows"
    );
}

#[test]
fn consumed_clip_survives_retry() {
    let mut f = Fixture::new();
    let (root, edited) = (f.root, f.leaves[1]);
    f.prepare_initially();
    let before = f.orders.partitions[&root].rows.graphics.clone();
    let handle = component_of(&f.world, edited, ComponentKind::CanvasRenderer);
    f.world
        .set_component(
            handle,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                clip_rect: Some([-17.0, -9.0, 31.0, 27.0]),
                ..drawn_renderer()
            }),
        )
        .unwrap();
    f.orders
        .dirty_objects
        .insert(root, BTreeSet::from([edited]));
    f.orders.mark(root, LAYOUT);

    let foreign = foreign_object(&f.world);
    let parent = replace_parent(&mut f.world, root, Some(foreign));
    let failed = f
        .orders
        .refresh_dirty(&inputs_of(&f.world, &f.fonts), None, None, None);
    assert!(failed.is_err());
    assert!(f.orders.dirty_objects.is_empty());

    replace_parent(&mut f.world, root, parent);
    f.orders
        .refresh_dirty(&inputs_of(&f.world, &f.fonts), None, None, None)
        .unwrap();
    let after = &f.orders.partitions[&root].rows.graphics;
    assert_ne!(*after, before, "RETRY_GUARD: the clip edit was lost");
    assert_eq!(
        *after,
        cold_partition(&f).rows.graphics,
        "RETRY_GUARD: the retry differs from a cold build"
    );
}

/// The mask is last in the hierarchy, so its descendant only changes the number of rectangles.
#[test]
fn stationary_mask_tracks_descendant() {
    let mut f = Fixture::new();
    let [sibling, mask] = f.leaves;
    let descendant = child_without_rect(&mut f.world, mask);
    make_mask(&mut f.world, mask);
    let mut partition = cold_partition(&f);
    assert_eq!(pop_order(&partition), rect_order(&partition, mask));

    add_rect(&mut f.world, descendant);
    move_rect(&mut f.world, sibling, 6.0);
    refresh(&mut partition, &f, LAYOUT);
    assert_eq!(
        partition.rows.graphics,
        cold_partition(&f).rows.graphics,
        "MASK_GUARD: a gained descendant left old rows"
    );
    assert_eq!(pop_order(&partition), rect_order(&partition, descendant));

    remove_rect(&mut f.world, descendant);
    move_rect(&mut f.world, sibling, -8.0);
    refresh(&mut partition, &f, LAYOUT);
    assert_eq!(
        partition.rows.graphics,
        cold_partition(&f).rows.graphics,
        "MASK_GUARD: a lost descendant left old rows"
    );
    assert_eq!(pop_order(&partition), rect_order(&partition, mask));
}

/// One object loses its rectangle and another gains one, so their number stays the same.
#[test]
fn swapped_rects_rebuild_rows() {
    let mut f = Fixture::new();
    let [mask, sibling] = f.leaves;
    let losing = child_without_rect(&mut f.world, mask);
    let gaining = child_without_rect(&mut f.world, sibling);
    add_rect(&mut f.world, losing);
    make_mask(&mut f.world, mask);
    let mut partition = cold_partition(&f);
    assert_eq!(pop_order(&partition), rect_order(&partition, losing));

    remove_rect(&mut f.world, losing);
    add_rect(&mut f.world, gaining);
    refresh(&mut partition, &f, LAYOUT);
    assert_eq!(
        partition.rows.graphics,
        cold_partition(&f).rows.graphics,
        "SWAP_GUARD: swapped rectangles left old rows"
    );
    assert_eq!(pop_order(&partition), rect_order(&partition, mask));
}
