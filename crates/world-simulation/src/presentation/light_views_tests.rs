use super::{LightView, extract_lights, view_basis};
use crate::handles::arena_visits;
use crate::presentation::{GlobalLight2d, Light};
use crate::{
    ComponentDesc, ComponentHandle, LocalTransform, ObjectDesc, ObjectHandle, ParentSpace, World,
    WorldSettings,
};
use glam::Vec3;

fn object(world: &mut World) -> ObjectHandle {
    world.create_object(ObjectDesc::default()).unwrap()
}

fn add_light(world: &mut World, owner: ObjectHandle) -> ComponentHandle {
    world
        .add_component(owner, ComponentDesc::Light(Light::default()))
        .unwrap()
}

fn whole_store_lights(world: &World) -> Vec<LightView> {
    world
        .published_components()
        .filter_map(|component| {
            let ComponentDesc::Light(light) = &component.desc else {
                return None;
            };
            let owner = component.object;
            (light.enabled && world.active_in_hierarchy(owner).unwrap()).then(|| LightView {
                object: owner,
                local_to_world: (view_basis() * world.presented_matrix(owner).unwrap())
                    .to_cols_array(),
                settings: light.settings,
            })
        })
        .collect()
}

fn check(world: &World, order: &[ObjectHandle]) -> Vec<LightView> {
    let actual = extract_lights(world).unwrap();
    assert_eq!(actual, whole_store_lights(world));
    assert!(
        actual
            .iter()
            .map(|light| light.object)
            .eq(order.iter().copied())
    );
    actual
}

#[test]
fn light_views_do_not_walk_unrelated_component_slots() {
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
    add_light(&mut world, owner);
    arena_visits();
    let lights = extract_lights(&world).unwrap();
    assert_eq!(
        arena_visits(),
        0,
        "3D light extraction walked the component arena"
    );
    assert!(matches!(lights.as_slice(), [light] if light.object == owner));
}

#[test]
fn light_views_match_the_store_walk_across_settings_and_hierarchy_edits() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let parent = object(&mut world);
    let child = object(&mut world);
    let other = object(&mut world);
    let lamp = add_light(&mut world, child);
    add_light(&mut world, other);
    world
        .set_parent(child, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    let initial = check(&world, &[child, other]);

    let mut light = Light {
        enabled: false,
        ..Light::default()
    };
    world
        .set_component(lamp, ComponentDesc::Light(light))
        .unwrap();
    check(&world, &[other]);
    light.enabled = true;
    light.settings.intensity = 3.;
    light.settings.culling_mask = 1 << 4;
    world
        .set_component(lamp, ComponentDesc::Light(light))
        .unwrap();
    assert_eq!(check(&world, &[child, other])[0].settings, light.settings);

    world.set_active(parent, false).unwrap();
    check(&world, &[other]);
    world.set_active(parent, true).unwrap();
    world
        .set_local_transform(
            parent,
            LocalTransform {
                translation: Vec3::Z,
                ..Default::default()
            },
        )
        .unwrap();
    let moved = check(&world, &[child, other]);
    // The view basis maps the parent's native +Z translation to -Y.
    assert_eq!(initial[0].local_to_world[13].to_bits(), 0_f32.to_bits());
    assert_eq!(moved[0].local_to_world[13].to_bits(), (-1_f32).to_bits());
    assert_eq!(moved[1], initial[1]);
}

#[test]
fn light_views_match_the_store_walk_across_publication_rollback_and_slot_reuse() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let first = object(&mut world);
    let replacement = object(&mut world);
    let removed = add_light(&mut world, first);
    let batch = world.begin_construction().unwrap();
    let second = world
        .create_object_in(batch, ObjectDesc::default())
        .unwrap();
    add_light(&mut world, second);
    check(&world, &[first]);
    world.publish_construction(batch).unwrap();
    let before = check(&world, &[first, second]);

    world.stage_for_test();
    let staged = add_light(&mut world, replacement);
    world
        .set_component(
            removed,
            ComponentDesc::Light(Light {
                enabled: false,
                ..Light::default()
            }),
        )
        .unwrap();
    check(&world, &[second, replacement]);
    world.roll_back_for_test();
    assert!(world.component(staged).is_err());
    assert_eq!(check(&world, &[first, second]), before);

    world.remove_component(removed).unwrap();
    check(&world, &[second]);
    let reused = add_light(&mut world, replacement);
    assert_eq!(removed.identity_parts().1, reused.identity_parts().1);
    assert_ne!(removed, reused);
    check(&world, &[replacement, second]);
}
