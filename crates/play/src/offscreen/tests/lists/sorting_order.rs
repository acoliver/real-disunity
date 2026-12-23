//! Lists that sort by sorting layer: within a render queue, the renderers draw by sorting layer and
//! then by their order within it, lower first, before distance decides. Old World's terrain bake
//! layers its splats this way, each splat renderer's order set from its sorting offset.

use glam::{Mat4, Quat, Vec3};
use worldrunner_world_simulation::graphics::{MaterialId, RendererListDesc};
use worldrunner_world_simulation::{
    ComponentDesc, LocalTransform, MeshFilter, MeshRenderer, ObjectDesc, ParentSpace, SortingGroup,
    World,
};

use super::super::support::world;
use super::{FORWARD, MESH, draw, drawing, lists, meshes, run, scene, shaders};

/// The sort bits of a list that draws transparent renderers: sorting layer, render queue, back to
/// front and state grouping.
const COMMON_TRANSPARENT: u32 = 1 | 2 | 4 | 16;
const QUEUE_AND_DISTANCE: u32 = 2 | 4;

/// A renderer of mesh `MESH + number` at `z` along the camera's axis in `queue`, with sorting
/// layer id `layer` and `order` within it.
fn sorted_renderer(
    world: &mut World,
    number: u64,
    z: f32,
    material: MaterialId,
    queue: i32,
    (layer, order): (i32, i32),
) -> worldrunner_world_simulation::ObjectHandle {
    let desc = ObjectDesc {
        local_transform: LocalTransform {
            translation: Vec3::new(0.0, 0.0, z),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        },
        ..ObjectDesc::default()
    };
    let object = world.create_object(desc).unwrap();
    let filter = MeshFilter {
        mesh: 3,
        drawn_mesh: MESH + number,
    };
    world
        .add_component(object, ComponentDesc::MeshFilter(filter))
        .unwrap();
    let renderer = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(material)],
        render_queue: Some(queue),
        sorting_layer: layer,
        sorting_order: order,
        ..MeshRenderer::default()
    };
    world
        .add_component(object, ComponentDesc::MeshRenderer(renderer))
        .unwrap();
    object
}

fn group_renderer(
    world: &mut World,
    group: worldrunner_world_simulation::ObjectHandle,
    member: worldrunner_world_simulation::ObjectHandle,
) {
    world
        .set_parent(member, Some(group), ParentSpace::KeepLocal)
        .unwrap();
}

fn group_order_drawn() -> Vec<u64> {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    let group = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            group,
            ComponentDesc::SortingGroup(SortingGroup {
                sorting_order: 5,
                ..SortingGroup::default()
            }),
        )
        .unwrap();
    let first = sorted_renderer(&mut world, 0, 4.0, lit, 3000, (0, 0));
    let second = sorted_renderer(&mut world, 1, 1.0, lit, 3000, (0, 20));
    group_renderer(&mut world, group, first);
    group_renderer(&mut world, group, second);
    sorted_renderer(&mut world, 2, 2.0, lit, 3000, (0, 10));
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let mut desc = drawing(&[FORWARD]);
    if let RendererListDesc::Draw {
        sorting, queue_max, ..
    } = &mut desc
    {
        *sorting = COMMON_TRANSPARENT;
        *queue_max = 5000;
    }
    draw(&mut world, desc);
    let adapted = run(&mut world, |_| {});
    meshes(&adapted, lists(&adapted)[0])
        .into_iter()
        .map(|(mesh, _)| mesh)
        .collect()
}

/// The meshes a list with `sorting` bits draws, in order, from renderers given as
/// `(z, queue, (sorting layer, order))`; renderer `n` draws mesh `n`.
fn drawn(sorting: u32, renderers: &[(f32, i32, (i32, i32))]) -> Vec<u64> {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for (number, (z, queue, sorting_key)) in (0_u64..).zip(renderers) {
        sorted_renderer(&mut world, number, *z, lit, *queue, *sorting_key);
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let mut desc = drawing(&[FORWARD]);
    if let RendererListDesc::Draw {
        sorting: bits,
        queue_max,
        ..
    } = &mut desc
    {
        *bits = sorting;
        *queue_max = 5000;
    }
    draw(&mut world, desc);
    let adapted = run(&mut world, |_| {});
    let listed = lists(&adapted);
    meshes(&adapted, listed[0])
        .into_iter()
        .map(|(mesh, _)| mesh)
        .collect()
}

#[test]
fn a_transparent_list_draws_a_queue_by_sorting_order_before_distance() {
    // Back to front alone would draw 0 (distance 4), 1 (3), 2 (2), 3 (1). The orders are 302, 300,
    // 0 and 150, as a river's water colour, its shore, a base tile and a field splat: the base
    // tile draws first and the water colour last, whatever their distance.
    let renderers = [
        (4.0, 3000, (0, 302)),
        (3.0, 3000, (0, 300)),
        (2.0, 3000, (0, 0)),
        (1.0, 3000, (0, 150)),
    ];
    assert_eq!(drawn(2 | 4, &renderers), [0, 1, 2, 3]);
    assert_eq!(drawn(COMMON_TRANSPARENT, &renderers), [2, 3, 1, 0]);
}

#[test]
fn renderers_of_one_sorting_order_still_draw_back_to_front() {
    let renderers = [
        (1.0, 3000, (0, 5)),
        (3.0, 3000, (0, 5)),
        (2.0, 3000, (0, 5)),
    ];
    assert_eq!(drawn(COMMON_TRANSPARENT, &renderers), [1, 2, 0]);
}

#[test]
fn a_list_that_does_not_sort_by_sorting_layer_ignores_the_order() {
    let renderers = [
        (4.0, 3000, (0, 302)),
        (3.0, 3000, (0, 300)),
        (2.0, 3000, (0, 0)),
    ];
    assert_eq!(drawn(2 | 4, &renderers), [0, 1, 2]);
}

#[test]
fn the_sorting_layer_comes_before_the_order_within_it() {
    // Layer id 1 draws after layer id 0, whatever the orders; back to front alone would draw 0, 2,
    // 1.
    let renderers = [
        (4.0, 3000, (1, -10)),
        (1.0, 3000, (0, 40)),
        (2.0, 3000, (0, 7)),
    ];
    assert_eq!(drawn(2 | 4, &renderers), [0, 2, 1]);
    assert_eq!(drawn(COMMON_TRANSPARENT, &renderers), [2, 1, 0]);
}

#[test]
fn the_render_queue_comes_before_the_sorting_order() {
    let renderers = [(1.0, 3000, (0, 0)), (2.0, 2000, (0, 9))];
    assert_eq!(drawn(COMMON_TRANSPARENT, &renderers), [1, 0]);
}

#[test]
fn group_order_keeps_members_together_across_an_outside_renderer() {
    assert_eq!(group_order_drawn(), [0, 1, 2]);
}

fn grouped_drawn(sorting: u32, group_orders: &[(i32, f32)]) -> Vec<u64> {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for (number, &(order, z)) in group_orders.iter().enumerate() {
        let group = world.create_object(ObjectDesc::default()).unwrap();
        world
            .add_component(
                group,
                ComponentDesc::SortingGroup(SortingGroup {
                    sorting_order: order,
                    ..SortingGroup::default()
                }),
            )
            .unwrap();
        let member = sorted_renderer(&mut world, number as u64, z, lit, 3000, (0, 0));
        group_renderer(&mut world, group, member);
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let mut desc = drawing(&[FORWARD]);
    if let RendererListDesc::Draw {
        sorting: bits,
        queue_max,
        ..
    } = &mut desc
    {
        *bits = sorting;
        *queue_max = 5000;
    }
    draw(&mut world, desc);
    let adapted = run(&mut world, |_| {});
    meshes(&adapted, lists(&adapted)[0])
        .into_iter()
        .map(|(mesh, _)| mesh)
        .collect()
}

#[test]
fn a_list_without_layer_sorting_keeps_distance_order_for_grouped_renderers() {
    let renderers = [(0, 1.0), (20, 4.0)];
    assert_eq!(grouped_drawn(QUEUE_AND_DISTANCE, &renderers), [1, 0]);
    assert_eq!(grouped_drawn(COMMON_TRANSPARENT, &renderers), [0, 1]);
}

#[test]
fn equal_group_keys_follow_group_handle_order_not_distance() {
    let renderers = [(5, 1.0), (5, 4.0)];
    assert_eq!(grouped_drawn(COMMON_TRANSPARENT, &renderers), [0, 1]);
}

#[test]
fn distance_orders_equal_keys_inside_one_group() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    let group = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(group, ComponentDesc::SortingGroup(SortingGroup::default()))
        .unwrap();
    for (number, z) in [(0, 1.0), (1, 4.0)] {
        let member = sorted_renderer(&mut world, number, z, lit, 3000, (0, 0));
        group_renderer(&mut world, group, member);
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let mut desc = drawing(&[FORWARD]);
    if let RendererListDesc::Draw {
        sorting, queue_max, ..
    } = &mut desc
    {
        *sorting = COMMON_TRANSPARENT;
        *queue_max = 5000;
    }
    draw(&mut world, desc);
    let adapted = run(&mut world, |_| {});
    let drawn = meshes(&adapted, lists(&adapted)[0])
        .into_iter()
        .map(|(mesh, _)| mesh)
        .collect::<Vec<_>>();
    assert_eq!(drawn, [1, 0]);
}

#[test]
fn distance_orders_ungrouped_renderers_with_equal_keys() {
    let renderers = [(1.0, 3000, (0, 5)), (4.0, 3000, (0, 5))];
    assert_eq!(drawn(COMMON_TRANSPARENT, &renderers), [1, 0]);
}
