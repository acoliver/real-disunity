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

fn order(world: &World) -> Vec<u64> {
    quads(world)
        .iter()
        .map(|quad| quad.texture.unwrap())
        .collect()
}

fn group(world: &mut World, object: ObjectHandle, order: i32, root: bool) -> ComponentHandle {
    world
        .add_component(
            object,
            ComponentDesc::SortingGroup(crate::SortingGroup {
                sorting_order: order,
                sort_at_root: root,
                ..Default::default()
            }),
        )
        .unwrap()
}

fn quads(world: &World) -> Vec<SpriteQuad> {
    extract_world(world, VIEWPORT).unwrap().quads
}

#[test]
fn a_group_keeps_its_members_together() {
    let mut world = world();
    let (a, ah) = sprite(&mut world);
    let (b, bh) = sprite(&mut world);
    let (_, oh) = sprite(&mut world);
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    adopt(&mut world, a, owner);
    adopt(&mut world, b, owner);
    group(&mut world, owner, 4, false);
    for (handle, id, sorting_order) in [(ah, 11, -20), (bh, 13, 20), (oh, 12, 0)] {
        let mut value = renderer(SpriteLighting::Unlit);
        value.sprite.as_mut().unwrap().texture = id;
        value.sorting_order = sorting_order;
        world
            .set_component(handle, ComponentDesc::Sprite(value))
            .unwrap();
    }
    assert_eq!(order(&world), [12, 11, 13]);
}

#[test]
fn changing_group_order_moves_every_member() {
    let mut world = world();
    let (member, mh) = sprite(&mut world);
    let (_, oh) = sprite(&mut world);
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    adopt(&mut world, member, owner);
    group(&mut world, owner, -10, false);
    for (handle, id) in [(mh, 21), (oh, 22)] {
        let mut value = renderer(SpriteLighting::Unlit);
        value.sprite.as_mut().unwrap().texture = id;
        world
            .set_component(handle, ComponentDesc::Sprite(value))
            .unwrap();
    }
    assert_eq!(order(&world), [21, 22]);
    let handle = world
        .published_components()
        .find(|item| item.object == owner && matches!(item.desc, ComponentDesc::SortingGroup(_)))
        .unwrap()
        .handle;
    world
        .set_component(
            handle,
            ComponentDesc::SortingGroup(crate::SortingGroup {
                sorting_order: 10,
                ..Default::default()
            }),
        )
        .unwrap();
    assert_eq!(order(&world), [22, 21]);
}

#[test]
fn nested_sort_at_root_escapes_parent_sort_position() {
    let mut world = world();
    let (outer_member, om) = sprite(&mut world);
    let (inner_member, im) = sprite(&mut world);
    let (_, outside_handle) = sprite(&mut world);
    let outer = world.create_object(ObjectDesc::default()).unwrap();
    let inner = world.create_object(ObjectDesc::default()).unwrap();
    adopt(&mut world, outer_member, outer);
    adopt(&mut world, inner, outer);
    adopt(&mut world, inner_member, inner);
    group(&mut world, outer, 10, false);
    let inner_group = group(&mut world, inner, -10, false);
    for (handle, id) in [(om, 31), (im, 32), (outside_handle, 33)] {
        let mut value = renderer(SpriteLighting::Unlit);
        value.sprite.as_mut().unwrap().texture = id;
        world
            .set_component(handle, ComponentDesc::Sprite(value))
            .unwrap();
    }
    assert_eq!(order(&world), [33, 32, 31]);
    world
        .set_component(
            inner_group,
            ComponentDesc::SortingGroup(crate::SortingGroup {
                sorting_order: -10,
                sort_at_root: true,
                ..Default::default()
            }),
        )
        .unwrap();
    assert_eq!(order(&world), [32, 33, 31]);
}

#[test]
fn equal_group_orders_keep_each_group_contiguous() {
    let mut world = world();
    let (a1, a1_renderer) = sprite(&mut world);
    let (b1, b1_renderer) = sprite(&mut world);
    let (_, outside_renderer) = sprite(&mut world);
    let (a2, a2_renderer) = sprite(&mut world);
    let (b2, b2_renderer) = sprite(&mut world);
    let group_a = world.create_object(ObjectDesc::default()).unwrap();
    let group_b = world.create_object(ObjectDesc::default()).unwrap();
    adopt(&mut world, a1, group_a);
    adopt(&mut world, a2, group_a);
    adopt(&mut world, b1, group_b);
    adopt(&mut world, b2, group_b);
    group(&mut world, group_a, 0, false);
    group(&mut world, group_b, 0, false);
    for (handle, id) in [
        (a1_renderer, 71),
        (b1_renderer, 72),
        (outside_renderer, 73),
        (a2_renderer, 74),
        (b2_renderer, 75),
    ] {
        let mut value = renderer(SpriteLighting::Unlit);
        value.sprite.as_mut().unwrap().texture = id;
        world
            .set_component(handle, ComponentDesc::Sprite(value))
            .unwrap();
    }
    assert_eq!(order(&world), [73, 71, 74, 72, 75]);
}

#[test]
fn disabled_groups_sort_as_absent() {
    let mut world = world();
    let (member, member_renderer) = sprite(&mut world);
    let (_, outside_renderer) = sprite(&mut world);
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    adopt(&mut world, member, owner);
    let handle = group(&mut world, owner, 10, false);
    for (component, id) in [(member_renderer, 81), (outside_renderer, 82)] {
        let mut value = renderer(SpriteLighting::Unlit);
        value.sprite.as_mut().unwrap().texture = id;
        world
            .set_component(component, ComponentDesc::Sprite(value))
            .unwrap();
    }
    world
        .set_component(
            handle,
            ComponentDesc::SortingGroup(crate::SortingGroup {
                enabled: false,
                sorting_order: 10,
                ..Default::default()
            }),
        )
        .unwrap();
    assert_eq!(order(&world), [81, 82]);
}

#[test]
fn pending_group_removal_uses_ungrouped_order() {
    let mut world = world();
    let (member, member_renderer) = sprite(&mut world);
    let (_, outside_renderer) = sprite(&mut world);
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    adopt(&mut world, member, owner);
    let group_handle = group(&mut world, owner, 10, false);
    for (handle, id, own_order) in [(member_renderer, 91, -10), (outside_renderer, 92, 0)] {
        let mut value = renderer(SpriteLighting::Unlit);
        value.sprite.as_mut().unwrap().texture = id;
        value.sorting_order = own_order;
        world
            .set_component(handle, ComponentDesc::Sprite(value))
            .unwrap();
    }
    assert_eq!(order(&world), [92, 91]);
    world.destroy_component(group_handle).unwrap();
    assert_eq!(order(&world), [91, 92]);
    assert_eq!(fresh_order(&world), [91, 92]);
    world.finish_phase();
    assert_eq!(order(&world), [91, 92]);

    let immediate = group(&mut world, owner, 10, false);
    assert_eq!(order(&world), [92, 91]);
    world.remove_component(immediate).unwrap();
    assert_eq!(order(&world), [91, 92]);
}

fn fresh_order(world: &World) -> Vec<u64> {
    let lighting = GlobalLighting::from_world(world).unwrap();
    let mut fresh = QuadReader {
        world,
        mask: u32::MAX,
        lighting: &lighting,
    }
    .read_all()
    .unwrap();
    fresh.sort_by(|a, b| (a.overlay, &a.sort_key).cmp(&(b.overlay, &b.sort_key)));
    fresh.iter().map(|quad| quad.texture.unwrap()).collect()
}

#[test]
fn no_group_preserves_renderer_sort_order() {
    let mut world = world();
    for (id, sorting_order) in [(41, 9), (42, -4), (43, 2)] {
        let (_, handle) = sprite(&mut world);
        let mut value = renderer(SpriteLighting::Unlit);
        value.sprite.as_mut().unwrap().texture = id;
        value.sorting_order = sorting_order;
        world
            .set_component(handle, ComponentDesc::Sprite(value))
            .unwrap();
    }
    assert_eq!(order(&world), [42, 43, 41]);
}

#[cfg(feature = "ui")]
#[test]
fn group_changes_refresh_cached_descendants_and_canvas_sprites() {
    use crate::ui::{Canvas, RectTransform};

    let mut world = world();
    let canvas = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(canvas, ComponentDesc::Canvas(Canvas::default()))
        .unwrap();
    world
        .add_component(
            canvas,
            ComponentDesc::RectTransform(RectTransform::default()),
        )
        .unwrap();
    let grouped = world.create_object(ObjectDesc::default()).unwrap();
    adopt(&mut world, grouped, canvas);
    let group_handle = group(&mut world, grouped, -1, false);
    let (canvas_child, canvas_sprite) = sprite(&mut world);
    adopt(&mut world, canvas_child, canvas);
    let (_, outside_sprite) = sprite(&mut world);
    for (handle, id, sorting_order) in [(canvas_sprite, 51, 0), (outside_sprite, 52, 0)] {
        let mut value = renderer(SpriteLighting::Unlit);
        value.sprite.as_mut().unwrap().texture = id;
        value.sorting_order = sorting_order;
        world
            .set_component(handle, ComponentDesc::Sprite(value))
            .unwrap();
    }
    assert_fresh_sprite_order(&world);

    let (reparented, child_sprite) = sprite(&mut world);
    let mut value = renderer(SpriteLighting::Unlit);
    value.sprite.as_mut().unwrap().texture = 53;
    world
        .set_component(child_sprite, ComponentDesc::Sprite(value))
        .unwrap();
    adopt(&mut world, reparented, grouped);
    assert_fresh_sprite_order(&world);

    for (enabled, sort_at_root) in [(false, false), (true, true)] {
        world
            .set_component(
                group_handle,
                ComponentDesc::SortingGroup(crate::SortingGroup {
                    enabled,
                    sorting_order: 2,
                    sort_at_root,
                    ..Default::default()
                }),
            )
            .unwrap();
        assert_fresh_sprite_order(&world);
    }
}

#[cfg(feature = "ui")]
fn assert_fresh_sprite_order(world: &World) {
    assert_eq!(order(world), fresh_order(world));
}

#[test]
fn enabled_group_cache_matches_a_full_read() {
    let mut world = world();
    let (child, child_handle) = sprite(&mut world);
    let (_, outside_handle) = sprite(&mut world);
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    adopt(&mut world, child, owner);
    let handle = group(&mut world, owner, i32::MAX, false);
    for (component, id) in [(child_handle, 61), (outside_handle, 62)] {
        let mut value = renderer(SpriteLighting::Unlit);
        value.sprite.as_mut().unwrap().texture = id;
        world
            .set_component(component, ComponentDesc::Sprite(value))
            .unwrap();
    }
    let _ = quads(&world);
    for enabled in [false, true] {
        world
            .set_component(
                handle,
                ComponentDesc::SortingGroup(crate::SortingGroup {
                    enabled,
                    sorting_order: i32::MAX,
                    ..Default::default()
                }),
            )
            .unwrap();
        let cached = quads(&world);
        let lighting = GlobalLighting::from_world(&world).unwrap();
        let mut fresh = QuadReader {
            world: &world,
            mask: u32::MAX,
            lighting: &lighting,
        }
        .read_all()
        .unwrap();
        fresh.sort_by(|a, b| (a.overlay, &a.sort_key).cmp(&(b.overlay, &b.sort_key)));
        assert_eq!(cached, fresh);
    }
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
fn a_grouped_tilemap_sorts_with_its_group() {
    let mut world = world();
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    adopt(&mut world, object, owner);
    let mut map = tilemap(2);
    map.tiles[0].sprite.as_mut().unwrap().texture = 101;
    world
        .add_component(object, ComponentDesc::Tilemap(map))
        .unwrap();
    let (_, outside) = sprite(&mut world);
    let mut value = renderer(SpriteLighting::Unlit);
    value.sprite.as_mut().unwrap().texture = 102;
    world
        .set_component(outside, ComponentDesc::Sprite(value))
        .unwrap();
    assert_eq!(order(&world), [101, 101, 102]);
    group(&mut world, owner, 5, false);
    assert_eq!(order(&world), [102, 101, 101]);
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
