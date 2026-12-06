use crate::unpublished::PUBLICATION_PROBES;
use crate::{ObjectDesc, ObjectHandle, World, WorldSettings};

fn published(world: &World) -> (Vec<ObjectHandle>, usize) {
    PUBLICATION_PROBES.set(0);
    let owners = world
        .published_components()
        .map(|component| component.object)
        .collect();
    (owners, PUBLICATION_PROBES.get())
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
    let (during, probes) = published(&world);
    assert_eq!(during, [visible]);
    assert!(
        probes > 0,
        "an occupied unpublished set must filter pending owners"
    );

    world.destroy_object(destroyed).unwrap();
    world.discard_construction(rollback).unwrap();
    assert!(world.object(discarded).is_err());
    assert_eq!(published(&world).0, [visible]);
    world.publish_construction(publish).unwrap();
    let (after, after_probes) = published(&world);
    assert_eq!(after, [visible, pending]);
    assert!(world.object(destroyed).is_err());
    world.destroy_object(visible).unwrap();
    let (after_destroy, after_destroy_probes) = published(&world);
    assert_eq!(after_destroy, [pending]);
    assert_eq!(
        (
            initial_probes,
            empty_probes,
            after_probes,
            after_destroy_probes
        ),
        (0, 0, 0, 0)
    );
}
