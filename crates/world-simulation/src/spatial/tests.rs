use std::cell::Cell;

use glam::Vec3;

use crate::{LocalTransform, ObjectDesc, World, WorldSettings};

thread_local! {
    static EXAMINED: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn count_examined(entries: usize) {
    EXAMINED.set(EXAMINED.get() + entries);
}

#[test]
fn small_box_query_50k_examines_only_overlapping_cells() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    for slot in 0u16..50_000 {
        world
            .create_object(ObjectDesc {
                local_transform: LocalTransform {
                    translation: Vec3::X * (4.0 * f32::from(slot)),
                    ..LocalTransform::default()
                },
                ..ObjectDesc::default()
            })
            .unwrap();
    }
    world.enable_spatial_index(8.0).unwrap();
    EXAMINED.set(0);
    let found = world
        .objects_in_box(Vec3::new(7.75, 0.0, 0.0), Vec3::new(8.25, 0.0, 0.0))
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        EXAMINED.get(),
        4,
        "only the two touched cells have candidates"
    );
}
