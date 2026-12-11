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

const UNBOUNDED_Z: f32 = 3.0e9;

fn object_at(world: &mut World, translation: Vec3) -> crate::ObjectHandle {
    world
        .create_object(ObjectDesc {
            local_transform: LocalTransform {
                translation,
                ..LocalTransform::default()
            },
            ..ObjectDesc::default()
        })
        .unwrap()
}

/// 100 x 100 columns four units apart, each with five objects stacked 100 units apart.
fn column_field(world: &mut World) -> Vec<(crate::ObjectHandle, Vec3)> {
    let mut all = Vec::new();
    for x in 0u16..100 {
        for y in 0u16..100 {
            for layer in 0u16..5 {
                let position = Vec3::new(
                    4.0 * f32::from(x),
                    4.0 * f32::from(y),
                    100.0 * f32::from(layer),
                );
                all.push((object_at(world, position), position));
            }
        }
    }
    all
}

#[test]
fn unbounded_height_box_examines_only_the_touched_columns() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    column_field(&mut world);
    world.enable_spatial_index(8.0).unwrap();
    EXAMINED.set(0);
    let found = world
        .objects_in_box(
            Vec3::new(0.0, 0.0, -UNBOUNDED_Z),
            Vec3::new(16.0, 16.0, UNBOUNDED_Z),
        )
        .unwrap();
    assert_eq!(found.len(), 5 * 5 * 5);
    // The box touches three cells on x and y, which hold 6 x 6 columns of five objects.
    assert!(
        EXAMINED.get() <= 6 * 6 * 5,
        "examined {} of 50000 objects",
        EXAMINED.get()
    );
}

#[test]
fn unbounded_height_box_outside_the_occupied_cells_examines_nothing() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    column_field(&mut world);
    world.enable_spatial_index(8.0).unwrap();
    EXAMINED.set(0);
    let found = world
        .objects_in_box(
            Vec3::new(5000.0, 0.0, -UNBOUNDED_Z),
            Vec3::new(5100.0, 16.0, UNBOUNDED_Z),
        )
        .unwrap();
    assert!(found.is_empty());
    assert_eq!(EXAMINED.get(), 0);
}

#[test]
fn occupied_bounds_follow_objects_that_moved_away() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let objects = column_field(&mut world);
    world.enable_spatial_index(8.0).unwrap();
    for (index, (handle, position)) in objects.iter().enumerate() {
        if index % 2 == 0 {
            let moved = *position + Vec3::new(4000.0, -2000.0, 70.0);
            world.set_world_position(*handle, moved).unwrap();
        }
    }
    world.refresh_spatial_index();
    let boxes = [
        (Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 40.0, 1000.0)),
        (
            Vec3::new(3990.0, -2010.0, -UNBOUNDED_Z),
            Vec3::new(4030.0, -1970.0, UNBOUNDED_Z),
        ),
        (
            Vec3::new(-UNBOUNDED_Z, -UNBOUNDED_Z, -UNBOUNDED_Z),
            Vec3::splat(UNBOUNDED_Z),
        ),
        (
            Vec3::new(2000.0, -1000.0, -UNBOUNDED_Z),
            Vec3::new(2100.0, -900.0, UNBOUNDED_Z),
        ),
    ];
    for (min, max) in boxes {
        let expected: Vec<_> = {
            let mut handles: Vec<_> = objects
                .iter()
                .filter_map(|(handle, _)| {
                    let position = world.world_position(*handle).unwrap();
                    (position.cmpge(min).all() && position.cmple(max).all()).then_some(*handle)
                })
                .collect();
            handles.sort_unstable();
            handles
        };
        assert_eq!(world.objects_in_box(min, max).unwrap(), expected);
    }
}
