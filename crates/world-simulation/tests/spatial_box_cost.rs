//! Release-mode timing probe for spatial box queries.

use std::{hint::black_box, time::Instant};

use glam::Vec3;
use worldrunner_world_simulation::{
    LocalTransform, ObjectDesc, ObjectHandle, World, WorldSettings,
};

fn lattice() -> World {
    let mut world = World::new(WorldSettings::default()).unwrap();
    for slot in 0u16..50_000 {
        let position = Vec3::new(
            f32::from(slot % 50),
            f32::from(slot / 50 % 50),
            f32::from(slot / 2500),
        ) * 4.0;
        world
            .create_object(ObjectDesc {
                local_transform: LocalTransform {
                    translation: position,
                    ..LocalTransform::default()
                },
                ..ObjectDesc::default()
            })
            .unwrap();
    }
    world.enable_spatial_index(8.0).unwrap();
    world
}

fn query(world: &World, min: Vec3, max: Vec3) -> Vec<ObjectHandle> {
    world
        .objects_in_box(black_box(min), black_box(max))
        .unwrap()
}

fn print_timing(world: &World, min: Vec3, max: Vec3) {
    const QUERIES: u32 = 200_000;
    let started = Instant::now();
    for _ in 0..QUERIES {
        black_box(query(world, min, max));
    }
    let ns = started.elapsed().as_secs_f64() * 1e9 / f64::from(QUERIES);
    println!("50k objects, small box across 8 cells: {ns:.1} ns/query ({QUERIES} queries)");
}

#[test]
fn small_box_spatial_query_50k_returns_expected_hits() {
    let world = lattice();
    let min = Vec3::splat(7.75);
    let max = Vec3::splat(8.25);
    print_timing(&world, min, max);

    let found = query(&world, min, max);
    assert_eq!(found.len(), 1);
    let found = query(&world, Vec3::splat(8.125), max);
    assert!(found.is_empty());
}
