use super::*;
use crate::WorldSettings;
use crate::presentation::extraction::extract_world;
use crate::presentation::{
    Camera, GlobalLight2d, Sprite, SpriteLighting, SpritePlacement, SpriteRenderer,
};
use crate::tilemap::{Tile, TileCell, Tilemap};
use crate::{ComponentHandle, LocalTransform, ObjectDesc, ObjectHandle, ParentSpace};
use glam::Vec3;

const VIEWPORT: [u32; 2] = [64, 64];

fn world() -> World {
    World::new(WorldSettings::default()).unwrap()
}

fn art() -> Sprite {
    Sprite {
        identity: 0,
        texture: 7,
        rect: [0., 0., 8., 8.],
        pivot: [0.5, 0.5],
        pixels_per_unit: 8.,
        texture_size: [8, 8],
        placement: SpritePlacement::FullRect,
    }
}

fn renderer(lighting: SpriteLighting) -> SpriteRenderer {
    SpriteRenderer {
        sprite: Some(art()),
        lighting,
        ..Default::default()
    }
}

fn sprite_with(world: &mut World, lighting: SpriteLighting) -> (ObjectHandle, ComponentHandle) {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let handle = world
        .add_component(object, ComponentDesc::Sprite(renderer(lighting)))
        .unwrap();
    (object, handle)
}

fn sprite(world: &mut World) -> (ObjectHandle, ComponentHandle) {
    sprite_with(world, SpriteLighting::Unlit)
}

fn adopt(world: &mut World, child: ObjectHandle, parent: ObjectHandle) {
    world
        .set_parent(child, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
}

fn move_to(world: &mut World, object: ObjectHandle, translation: Vec3) {
    world
        .set_local_transform(
            object,
            LocalTransform {
                translation,
                ..Default::default()
            },
        )
        .unwrap();
}

fn quads(world: &World) -> Vec<SpriteQuad> {
    extract_world(world, VIEWPORT).unwrap().quads
}

/// The sprite and tilemap components read by one extraction of the world plan.
fn reads(world: &World) -> usize {
    READS.set(Some(0));
    extract_world(world, VIEWPORT).unwrap();
    READS.replace(None).unwrap()
}

#[test]
fn an_unchanged_world_reads_no_sprite() {
    let mut world = world();
    for _ in 0..3 {
        sprite(&mut world);
    }
    assert_eq!(reads(&world), 3, "the first extraction reads every sprite");
    assert_eq!(reads(&world), 0, "an idle extraction reads none");
    assert_eq!(quads(&world).len(), 3);
}

#[test]
fn an_edit_reads_only_the_sprites_it_can_change() {
    let mut world = world();
    let (root, _) = sprite(&mut world);
    let (branch, _) = sprite(&mut world);
    let (leaf, leaf_sprite) = sprite(&mut world);
    let (unrelated, unrelated_sprite) = sprite(&mut world);
    adopt(&mut world, branch, root);
    adopt(&mut world, leaf, branch);
    assert_eq!(reads(&world), 4);

    move_to(&mut world, leaf, Vec3::X);
    assert_eq!(reads(&world), 1, "a moved leaf");
    move_to(&mut world, root, Vec3::Y);
    assert_eq!(reads(&world), 3, "a moved root carries its subtree");
    world
        .set_component(
            unrelated_sprite,
            ComponentDesc::Sprite(SpriteRenderer {
                color: [0.5, 0.5, 0.5, 1.],
                ..renderer(SpriteLighting::Unlit)
            }),
        )
        .unwrap();
    assert_eq!(reads(&world), 1, "a colour edit");
    world.set_active(branch, false).unwrap();
    assert_eq!(reads(&world), 2, "a deactivated branch and its leaf");
    assert_eq!(quads(&world).len(), 2);
    world.set_layer(unrelated, 3).unwrap();
    assert_eq!(reads(&world), 1, "a layer edit");
    world.remove_component(leaf_sprite).unwrap();
    assert_eq!(reads(&world), 0, "a removed sprite leaves nothing to read");
    assert_eq!(quads(&world).len(), 2, "the removed sprite was inactive");
    world.set_active(branch, true).unwrap();
    assert_eq!(quads(&world).len(), 3, "the leaf has no sprite to show");
}

#[test]
fn a_reused_slot_keeps_component_order() {
    let mut world = world();
    let (first, _) = sprite(&mut world);
    let (second, _) = sprite(&mut world);
    move_to(&mut world, first, Vec3::X);
    move_to(&mut world, second, Vec3::Y);
    let before = quads(&world);
    world.destroy_object(first).unwrap();
    let (third, _) = sprite(&mut world);
    move_to(&mut world, third, Vec3::Z);
    let after = quads(&world);
    assert_eq!(after.len(), 2);
    assert_eq!(after[1], before[1], "the surviving sprite is unchanged");
    assert_ne!(after[0], before[0]);
}

fn tilemap(cells: usize) -> Tilemap {
    Tilemap {
        tiles: vec![Tile {
            sprite: Some(art()),
            ..Default::default()
        }],
        cells: (0..cells)
            .map(|x| TileCell {
                position: [i32::try_from(x).unwrap(), 0],
                tile: 0,
            })
            .collect(),
        ..Default::default()
    }
}

#[test]
fn a_tilemap_edit_reaches_the_quads() {
    let mut world = world();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let handle = world
        .add_component(object, ComponentDesc::Tilemap(tilemap(1)))
        .unwrap();
    sprite(&mut world);
    assert_eq!(reads(&world), 2);
    assert_eq!(quads(&world).len(), 2);
    world
        .set_component(handle, ComponentDesc::Tilemap(tilemap(3)))
        .unwrap();
    assert_eq!(reads(&world), 1, "only the edited tilemap is read again");
    assert_eq!(quads(&world).len(), 4);
    world
        .set_component(
            handle,
            ComponentDesc::Tilemap(Tilemap {
                enabled: false,
                ..tilemap(3)
            }),
        )
        .unwrap();
    assert_eq!(quads(&world).len(), 1);
}

#[test]
fn a_global_light_edit_tints_lit_sprites_again() {
    let mut world = world();
    let (_, lit) = sprite_with(&mut world, SpriteLighting::Global);
    let (_, unlit) = sprite(&mut world);
    let lamp = world.create_object(ObjectDesc::default()).unwrap();
    let light = world
        .add_component(lamp, ComponentDesc::GlobalLight2d(GlobalLight2d::default()))
        .unwrap();
    let colors = |world: &World| quads(world).iter().map(|q| q.color).collect::<Vec<_>>();
    assert_eq!(colors(&world), [[1.; 4]; 2]);
    world
        .set_component(
            light,
            ComponentDesc::GlobalLight2d(GlobalLight2d {
                color: [0.5, 0.25, 1., 1.],
                ..Default::default()
            }),
        )
        .unwrap();
    assert_eq!(colors(&world), [[0.5, 0.25, 1., 1.], [1.; 4]]);
    world.set_active(lamp, false).unwrap();
    assert_eq!(colors(&world), [[1.; 4]; 2]);
    let _ = (lit, unlit);
}

#[test]
fn the_camera_mask_culls_cached_sprites() {
    let mut world = world();
    let (near, _) = sprite(&mut world);
    sprite(&mut world);
    world.set_layer(near, 2).unwrap();
    assert_eq!(quads(&world).len(), 2, "no camera culls nothing");
    let eye = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(
            eye,
            ComponentDesc::Camera(Camera {
                culling_mask: 1,
                ..Default::default()
            }),
        )
        .unwrap();
    assert_eq!(quads(&world).len(), 1, "layer 2 is outside the mask");
    world
        .set_component(
            camera,
            ComponentDesc::Camera(Camera {
                culling_mask: 0b101,
                ..Default::default()
            }),
        )
        .unwrap();
    assert_eq!(quads(&world).len(), 2);
    world.set_layer(near, 1).unwrap();
    assert_eq!(quads(&world).len(), 1);
}
