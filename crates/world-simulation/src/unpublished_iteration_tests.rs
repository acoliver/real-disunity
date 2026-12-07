use crate::unpublished::PUBLICATION_SLOT_PROBES;
use crate::{ObjectDesc, ObjectHandle, World, WorldSettings};

fn published(world: &World) -> (Vec<ObjectHandle>, usize) {
    PUBLICATION_SLOT_PROBES.set(0);
    let owners = world
        .published_components()
        .map(|component| component.object)
        .collect();
    (owners, PUBLICATION_SLOT_PROBES.get())
}

#[test]
fn published_component_iteration_elides_empty_set_probes() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let visible = world.create_object(ObjectDesc::default()).unwrap();
    let (initial, initial_probes) = published(&world);
    assert_eq!(initial, [visible]);

    let publish = world.begin_construction().unwrap();
    let (empty, empty_probes) = published(&world);
    assert_eq!(empty, [visible]);
    let pending = world
        .create_object_in(publish, ObjectDesc::default())
        .unwrap();
    let destroyed = world
        .create_object_in(publish, ObjectDesc::default())
        .unwrap();
    let rollback = world.begin_construction().unwrap();
    let discarded = world
        .create_object_in(rollback, ObjectDesc::default())
        .unwrap();
    let (during, _) = published(&world);
    assert_eq!(during, [visible]);
    world.destroy_object(destroyed).unwrap();
    world.discard_construction(rollback).unwrap();
    assert!(world.object(discarded).is_err());
    assert_eq!(published(&world).0, [visible]);
    world.publish_construction(publish).unwrap();
    let (after, after_probes) = published(&world);
    assert_eq!(after, [visible, pending]);
    assert_eq!(after_probes, 0, "published objects skip visibility lookups");
    assert!(world.object(destroyed).is_err());
    world.destroy_object(visible).unwrap();
    let (after_destroy, after_destroy_probes) = published(&world);
    assert_eq!(after_destroy, [pending]);
    assert_eq!(
        after_destroy_probes, 0,
        "the empty set skips visibility lookups"
    );
    assert_eq!((initial_probes, empty_probes), (0, 0));
}

#[test]
fn persistent_template_construction_uses_one_slot_probe_per_component() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let visible = world.create_object(ObjectDesc::default()).unwrap();
    let templates = world.begin_construction().unwrap();
    let template = world
        .create_object_in(templates, ObjectDesc::default())
        .unwrap();

    for _ in 0..16 {
        let (owners, slot_probes) = published(&world);
        assert_eq!(owners, [visible]);
        assert_eq!(slot_probes, 2, "each live component has one slot probe");
    }

    assert!(world.lifecycle.unpublished.has_objects());
    assert_eq!(world.object(template).unwrap().handle, template);
}
