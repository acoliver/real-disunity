//! The snapshot's lights come from the store's light index, not a walk of every component.
use super::super::light_views;
use crate::handles::arena_visits;
use crate::presentation::{GlobalLight2d, Light};
use crate::{
    ComponentDesc, LocalTransform, ObjectDesc, ObjectHandle, ParentSpace, World, WorldSettings,
};
use glam::Vec3;

fn object(world: &mut World) -> ObjectHandle {
    world.create_object(ObjectDesc::default()).unwrap()
}

fn light(world: &mut World, owner: ObjectHandle, enabled: bool) {
    let light = Light {
        enabled,
        ..Light::default()
    };
    world
        .add_component(owner, ComponentDesc::Light(light))
        .unwrap();
}

/// What the snapshot listed before the index: every enabled light on an active object found by
/// walking all published components.
fn walked(world: &World) -> Vec<(ObjectHandle, [f32; 16])> {
    world
        .published_components()
        .filter_map(|component| {
            let ComponentDesc::Light(light) = &component.desc else {
                return None;
            };
            let owner = component.object;
            (light.enabled && world.active_in_hierarchy(owner).unwrap())
                .then(|| (owner, world.world_matrix(owner).unwrap().to_cols_array()))
        })
        .collect()
}

fn listed(world: &World) -> Vec<(ObjectHandle, [f32; 16])> {
    let mut owners = Vec::new();
    let lights = light_views(world, |_, owner| owners.push(owner)).unwrap();
    owners
        .into_iter()
        .zip(lights)
        .map(|(owner, light)| (owner, light.world_matrix))
        .collect()
}

#[test]
fn snapshot_lights_do_not_walk_unrelated_component_slots() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    for _ in 0..16 {
        let owner = object(&mut world);
        world
            .add_component(
                owner,
                ComponentDesc::GlobalLight2d(GlobalLight2d::default()),
            )
            .unwrap();
    }
    let owner = object(&mut world);
    light(&mut world, owner, true);
    arena_visits();
    let lights = light_views(&world, |_, _| {}).unwrap();
    assert_eq!(
        arena_visits(),
        0,
        "snapshot lights walked the component arena"
    );
    assert_eq!(lights.len(), 1);
}

#[test]
fn snapshot_lights_match_the_component_walk_in_order() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let parent = object(&mut world);
    let mut owners = Vec::new();
    for (index, x) in (0..6).zip([0.0_f32, 1., 2., 3., 4., 5.]) {
        let owner = object(&mut world);
        if index % 2 == 0 {
            world
                .set_parent(owner, Some(parent), ParentSpace::KeepLocal)
                .unwrap();
        }
        world
            .set_local_transform(
                owner,
                LocalTransform {
                    translation: Vec3::new(x, 0., 0.),
                    ..LocalTransform::default()
                },
            )
            .unwrap();
        light(&mut world, owner, index != 3);
        owners.push(owner);
    }
    assert_eq!(listed(&world), walked(&world));
    world.set_active(parent, false).unwrap();
    assert_eq!(listed(&world), walked(&world));
    world.destroy_object(owners[1]).unwrap();
    let late = object(&mut world);
    light(&mut world, late, true);
    assert_eq!(listed(&world), walked(&world));
}
