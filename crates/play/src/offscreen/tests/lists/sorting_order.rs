//! Lists that sort by sorting layer: within a render queue, the renderers draw by sorting layer and
//! then by their order within it, lower first, before distance decides. Old World's terrain bake
//! layers its splats this way, each splat renderer's order set from its sorting offset.

use std::sync::Arc;

use glam::{Mat4, Quat, Vec2, Vec3};
use worldrunner_render_program::unity::offscreen::frame::{DrawList, Record};
use worldrunner_world_simulation::graphics::{
    MaterialEdit, MaterialId, OffscreenWork, RenderTextureId, RendererListDesc, TargetRef,
};
use worldrunner_world_simulation::presentation::{Camera, Sprite, SpritePlacement, SpriteRenderer};
use worldrunner_world_simulation::ui::{
    Canvas, CanvasRenderer, RectTransform, UiExtraUv, UiGeometry, UiVertex,
};
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, LocalTransform, MeshFilter, MeshRenderer, ObjectDesc,
    ObjectHandle, ParentSpace, SortingGroup, World,
};

use super::super::super::frame::{FrameStorage, Settings, adapt_retained};
use super::super::support::{object, render_texture, snapshot, world};
use super::{FORWARD, MESH, draw, drawing, lists, meshes, run, scene, setup, shaders, with_modes};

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
) -> ObjectHandle {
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

fn group_renderer(world: &mut World, group: ObjectHandle, member: ObjectHandle) {
    world
        .set_parent(member, Some(group), ParentSpace::KeepLocal)
        .unwrap();
}

/// A list of the forward renderers of every queue up to 5000 with the sort bits `sorting`.
fn sorting_list(sorting: u32) -> RendererListDesc {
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
    desc
}

/// The meshes a list with `sorting` bits draws, in order, from the renderers of `world`.
fn listed(world: &mut World, sorting: u32) -> Vec<u64> {
    scene(world, Mat4::IDENTITY, u32::MAX);
    draw(world, sorting_list(sorting));
    let adapted = run(world, |_| {});
    meshes(&adapted, lists(&adapted)[0])
        .into_iter()
        .map(|(mesh, _)| mesh)
        .collect()
}

/// Changes the settings of the mesh renderer on `object`.
fn edit_renderer(world: &mut World, object: ObjectHandle, edit: impl FnOnce(&mut MeshRenderer)) {
    let (handle, mut settings) = world
        .published_components()
        .find_map(|component| match &component.desc {
            ComponentDesc::MeshRenderer(settings) if component.object == object => {
                Some((component.handle, settings.clone()))
            }
            _ => None,
        })
        .unwrap();
    edit(&mut settings);
    world
        .set_component(handle, ComponentDesc::MeshRenderer(settings))
        .unwrap();
}

fn set_fudge(world: &mut World, object: ObjectHandle, fudge: f32) {
    edit_renderer(world, object, |settings| settings.sorting_fudge = fudge);
}

/// The draw order of renderers given as `(distance, fudge)`, all in one queue, layer and order.
fn fudged_order(sorting: u32, renderers: &[(f32, f32)]) -> Vec<u64> {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for (number, &(z, fudge)) in (0..).zip(renderers) {
        let object = sorted_renderer(&mut world, number, z, lit, 3000, (0, 0));
        set_fudge(&mut world, object, fudge);
    }
    listed(&mut world, sorting)
}

#[test]
fn sorting_fudge_offsets_the_distance_in_world_units() {
    // The keys are 4, -2 and 2. Squared distances would tie at 4.
    let renderers = [(1.0, 3.0), (3.0, -5.0), (2.0, 0.0)];
    assert_eq!(fudged_order(COMMON_TRANSPARENT, &renderers), [0, 2, 1]);
    assert_eq!(fudged_order(COMMON_FRONT_TO_BACK, &renderers), [1, 2, 0]);
}

#[test]
fn sorting_layer_and_order_take_precedence_over_fudge() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    let first = sorted_renderer(&mut world, 0, 1.0, lit, 3000, (0, 0));
    let second = sorted_renderer(&mut world, 1, 1.0, lit, 3000, (0, 1));
    let third = sorted_renderer(&mut world, 2, 1.0, lit, 3000, (1, -10));
    // By distance alone the order would be reversed.
    set_fudge(&mut world, first, -100.0);
    set_fudge(&mut world, second, 0.0);
    set_fudge(&mut world, third, 100.0);
    assert_eq!(listed(&mut world, COMMON_TRANSPARENT), [0, 1, 2]);
}

#[test]
fn a_kept_list_reorders_after_only_the_fudge_changes_like_a_cold_list() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    let near = sorted_renderer(&mut world, 0, 1.0, lit, 3000, (0, 0));
    sorted_renderer(&mut world, 1, 2.0, lit, 3000, (0, 0));
    let mut stage = Stage::new(&mut world);
    assert_eq!(stage.frame(&mut world).0, [1, 0]);
    let (held_order, held, _) = stage.frame(&mut world);
    assert_eq!(held_order, [1, 0]);
    set_fudge(&mut world, near, 3.0);
    let (retained_order, retained, _) = stage.frame(&mut world);
    assert_eq!(retained_order, [0, 1]);
    assert!(!Arc::ptr_eq(&held, &retained));
    let mut cold = Stage::new(&mut world);
    assert_eq!(cold.frame(&mut world).0, retained_order);
}

#[test]
fn a_group_member_uses_its_group_origin_without_its_own_fudge() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    let group = group_at(&mut world, None, 4.0, false);
    let member = member_at(&mut world, group, 0, 0.0, lit);
    sorted_renderer(&mut world, 1, 2.0, lit, 3000, (0, TIED));
    set_fudge(&mut world, member, -10.0);
    assert_eq!(listed(&mut world, COMMON_TRANSPARENT), [0, 1]);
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
    listed(&mut world, COMMON_TRANSPARENT)
}

/// The meshes a list with `sorting` bits draws, in order, from renderers given as
/// `(z, queue, (sorting layer, order))`; renderer `n` draws mesh `n`.
fn drawn(sorting: u32, renderers: &[(f32, i32, (i32, i32))]) -> Vec<u64> {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for (number, (z, queue, sorting_key)) in (0_u64..).zip(renderers) {
        sorted_renderer(&mut world, number, *z, lit, *queue, *sorting_key);
    }
    listed(&mut world, sorting)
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
    listed(&mut world, sorting)
}

#[test]
fn a_list_without_layer_sorting_keeps_distance_order_for_grouped_renderers() {
    let renderers = [(0, 1.0), (20, 4.0)];
    assert_eq!(grouped_drawn(QUEUE_AND_DISTANCE, &renderers), [1, 0]);
    assert_eq!(grouped_drawn(COMMON_TRANSPARENT, &renderers), [0, 1]);
}

#[test]
fn distance_orders_ungrouped_renderers_with_equal_keys() {
    let renderers = [(1.0, 3000, (0, 5)), (4.0, 3000, (0, 5))];
    assert_eq!(drawn(COMMON_TRANSPARENT, &renderers), [1, 0]);
}

/// The sort bits of a list that draws front to back within a sorting layer and render queue.
const COMMON_FRONT_TO_BACK: u32 = 1 | 2 | 8 | 16;
/// The order every group below has, and the order of the renderers they tie with.
const TIED: i32 = 5;
const SPRITE_TEXTURE: u64 = 7;

fn add_group(world: &mut World, object: ObjectHandle, sort_at_root: bool) {
    let group = SortingGroup {
        sorting_order: TIED,
        sort_at_root,
        ..SortingGroup::default()
    };
    world
        .add_component(object, ComponentDesc::SortingGroup(group))
        .unwrap();
}

fn move_to(world: &mut World, object: ObjectHandle, z: f32) {
    let local = LocalTransform {
        translation: Vec3::new(0.0, 0.0, z),
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };
    world.set_local_transform(object, local).unwrap();
}

/// A sorting group of order `TIED` on a new object under `parent`, at local place `z` along the
/// camera's axis.
fn group_at(
    world: &mut World,
    parent: Option<ObjectHandle>,
    z: f32,
    sort_at_root: bool,
) -> ObjectHandle {
    let group = world.create_object(ObjectDesc::default()).unwrap();
    add_group(world, group, sort_at_root);
    if let Some(parent) = parent {
        group_renderer(world, parent, group);
    }
    move_to(world, group, z);
    group
}

/// A renderer of mesh `MESH + number` in `group`, at local place `z`.
fn member_at(
    world: &mut World,
    group: ObjectHandle,
    number: u64,
    z: f32,
    material: MaterialId,
) -> ObjectHandle {
    let member = sorted_renderer(world, number, z, material, 3000, (0, 0));
    group_renderer(world, group, member);
    member
}

/// The meshes drawn for groups at the root given as `(group z, member z)`, both measured along the
/// camera's axis from the camera. Group `n` is created `n`th and holds the renderer of mesh `n`.
fn one_member_groups(sorting: u32, groups: &[(f32, f32)]) -> Vec<u64> {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for (number, &(group_z, member_z)) in (0_u64..).zip(groups) {
        let group = group_at(&mut world, None, group_z, false);
        member_at(&mut world, group, number, member_z - group_z, lit);
    }
    listed(&mut world, sorting)
}

#[test]
fn groups_of_equal_order_draw_by_the_distance_of_their_group_objects() {
    // In each case the members' own distances give the opposite order.
    let cases = [
        ([(1.0, 8.0), (4.0, 2.0)], [1, 0]),
        ([(4.0, 2.0), (1.0, 8.0)], [0, 1]),
    ];
    for (groups, expected) in cases {
        assert_eq!(
            one_member_groups(COMMON_TRANSPARENT, &groups),
            expected,
            "groups at {groups:?}"
        );
    }
}

#[test]
fn groups_of_equal_order_draw_front_to_back_by_their_group_objects() {
    let groups = [(4.0, 1.0), (1.0, 4.0)];
    assert_eq!(one_member_groups(COMMON_FRONT_TO_BACK, &groups), [1, 0]);
}

#[test]
fn a_group_and_an_ungrouped_renderer_of_equal_order_draw_by_distance() {
    // Mesh 0 is the group's member and mesh 1 the renderer outside it, at distance 2.
    for (group_z, member_z, expected) in [(4.0, 1.0, [0, 1]), (1.0, 4.0, [1, 0])] {
        let mut world = world();
        let [lit, ..] = shaders(&mut world);
        let group = group_at(&mut world, None, group_z, false);
        member_at(&mut world, group, 0, member_z - group_z, lit);
        sorted_renderer(&mut world, 1, 2.0, lit, 3000, (0, TIED));
        assert_eq!(
            listed(&mut world, COMMON_TRANSPARENT),
            expected,
            "group at {group_z}"
        );
    }
}

#[test]
fn members_of_one_group_keep_culling_order_whatever_their_own_distance() {
    for distances in [[1.0, 4.0], [4.0, 1.0]] {
        let mut world = world();
        let [lit, ..] = shaders(&mut world);
        let group = group_at(&mut world, None, 2.0, false);
        for (number, z) in (0_u64..).zip(distances) {
            member_at(&mut world, group, number, z - 2.0, lit);
        }
        assert_eq!(
            listed(&mut world, COMMON_TRANSPARENT),
            [0, 1],
            "members at {distances:?}"
        );
    }
}

#[test]
fn groups_at_one_distance_keep_their_members_together() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    let first = group_at(&mut world, None, 3.0, false);
    let second = group_at(&mut world, None, 3.0, false);
    // Culling order alternates between the groups.
    for (number, group, z) in [
        (0, first, 1.0),
        (1, second, 5.0),
        (2, first, 6.0),
        (3, second, 2.0),
    ] {
        member_at(&mut world, group, number, z - 3.0, lit);
    }
    assert_eq!(listed(&mut world, COMMON_TRANSPARENT), [0, 2, 1, 3]);
}

/// The meshes drawn for mesh 0, in a group at distance 2, and mesh 1, in a group nested in another.
/// `places` are the distances of the outer group, the inner group and the member of the inner one.
fn nested_drawn(sort_at_root: bool, places: [f32; 3]) -> Vec<u64> {
    let [outer_z, inner_z, member_z] = places;
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    let rival = group_at(&mut world, None, 2.0, false);
    member_at(&mut world, rival, 0, 0.0, lit);
    let outer = group_at(&mut world, None, outer_z, false);
    let inner = group_at(&mut world, Some(outer), inner_z - outer_z, sort_at_root);
    member_at(&mut world, inner, 1, member_z - inner_z, lit);
    listed(&mut world, COMMON_TRANSPARENT)
}

#[test]
fn a_nested_group_draws_at_the_distance_of_the_outer_group_object() {
    for (places, expected) in [([4.0, 1.0, 1.0], [1, 0]), ([1.0, 4.0, 4.0], [0, 1])] {
        assert_eq!(nested_drawn(false, places), expected, "places {places:?}");
    }
}

#[test]
fn a_nested_group_that_sorts_at_root_draws_at_the_distance_of_its_own_object() {
    for (places, expected) in [([1.0, 4.0, 1.0], [1, 0]), ([4.0, 1.0, 4.0], [0, 1])] {
        assert_eq!(nested_drawn(true, places), expected, "places {places:?}");
    }
}

/// The third of the [`shaders`], drawing forward, in the queue of the renderers here.
fn queued_material(world: &mut World) -> MaterialId {
    let [.., forward] = shaders(world);
    world
        .edit_material(forward, MaterialEdit::RenderQueue(3000))
        .unwrap();
    forward
}

/// The meshes drawn for the generated mesh of `component`, as mesh 0, and mesh 1, in no group at
/// distance 2 and of order `TIED`.
fn beside_generated(
    world: &mut World,
    component: ComponentHandle,
    material: MaterialId,
) -> Vec<u64> {
    sorted_renderer(world, 1, 2.0, material, 3000, (0, TIED));
    scene(world, Mat4::IDENTITY, u32::MAX);
    draw(world, sorting_list(COMMON_TRANSPARENT));
    let adapted = run(world, |available| {
        available.generated_meshes.insert(component, MESH);
        available.meshes.insert(MESH);
        available.textures.insert(SPRITE_TEXTURE);
    });
    meshes(&adapted, lists(&adapted)[0])
        .into_iter()
        .map(|(mesh, _)| mesh)
        .collect()
}

#[test]
fn a_grouped_sprite_draws_at_the_distance_of_its_group_object() {
    let mut world = world();
    let material = queued_material(&mut world);
    let group = group_at(&mut world, None, 4.0, false);
    let object = world.create_object(ObjectDesc::default()).unwrap();
    group_renderer(&mut world, group, object);
    // The pivot is at distance 1, nearer than the renderer outside the group.
    move_to(&mut world, object, -3.0);
    let sprite = Sprite {
        identity: 0,
        texture: SPRITE_TEXTURE,
        rect: [0.0, 0.0, 4.0, 4.0],
        pivot: [0.5; 2],
        pixels_per_unit: 4.0,
        texture_size: [16, 16],
        placement: SpritePlacement::FullRect,
    };
    let renderer = SpriteRenderer {
        sprite: Some(sprite),
        material: Some(material),
        ..SpriteRenderer::default()
    };
    let component = world
        .add_component(object, ComponentDesc::Sprite(renderer))
        .unwrap();
    assert_eq!(beside_generated(&mut world, component, material), [0, 1]);
}

/// A new object with a rectangle anchored at `position` in `parent`.
fn rect(world: &mut World, parent: Option<ObjectHandle>, position: Vec2) -> ObjectHandle {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    if let Some(parent) = parent {
        group_renderer(world, parent, object);
    }
    let rect = RectTransform {
        anchored_position: position,
        ..RectTransform::default()
    };
    world
        .add_component(object, ComponentDesc::RectTransform(rect))
        .unwrap();
    object
}

fn triangle() -> Arc<UiGeometry> {
    let vertices =
        [[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]].map(|position| UiVertex {
            position,
            normal: [0.0, 0.0, -1.0],
            uv: [0.0; 2],
            color: [1.0; 4],
            extra_uv: UiExtraUv::default(),
        });
    Arc::new(UiGeometry::new(vertices.into(), vec![0, 2, 1]).unwrap())
}

#[test]
fn a_grouped_canvas_leaf_draws_at_its_group_object_s_anchored_place() {
    let mut world = world();
    let material = queued_material(&mut world);
    let canvas = rect(&mut world, None, Vec2::ZERO);
    world
        .add_component(canvas, ComponentDesc::Canvas(Canvas::default()))
        .unwrap();
    // Only the anchors put the group object at distance 4. The canvas and the leaf stay at the
    // camera, nearer than the renderer outside the group.
    let group = rect(&mut world, Some(canvas), Vec2::new(4.0, 0.0));
    add_group(&mut world, group, false);
    let leaf = rect(&mut world, Some(group), Vec2::new(-4.0, 0.0));
    let renderer = CanvasRenderer {
        geometry: Some(triangle()),
        material_count: 1,
        world_material: Some(material),
        ..CanvasRenderer::default()
    };
    let component = world
        .add_component(leaf, ComponentDesc::CanvasRenderer(renderer))
        .unwrap();
    assert_eq!(beside_generated(&mut world, component, material), [0, 1]);
}

/// A camera and targets that stay from frame to frame, so that a later frame can take the list an
/// earlier one made.
struct Stage {
    camera: ComponentHandle,
    targets: [RenderTextureId; 2],
    storage: FrameStorage,
}

impl Stage {
    fn new(world: &mut World) -> Self {
        let object = object(world, 0, Vec3::ZERO, Quat::IDENTITY);
        let camera = world
            .add_component(object, ComponentDesc::Camera(Camera::default()))
            .unwrap();
        let targets = [render_texture(world, [8, 8]), render_texture(world, [2, 2])];
        Self {
            camera,
            targets,
            storage: FrameStorage::default(),
        }
    }

    fn record(&self, world: &mut World) {
        let [target, unrelated] = self.targets;
        let camera = self.camera;
        world
            .record_offscreen(OffscreenWork::CameraRender {
                camera,
                target: unrelated,
            })
            .unwrap();
        setup(world, camera, Mat4::IDENTITY, TargetRef::Render(target));
        let cull = OffscreenWork::Cull {
            id: 5,
            camera,
            culling_mask: u32::MAX,
            planes: Vec::new(),
            options: 0,
        };
        world.record_offscreen(cull).unwrap();
        draw(world, sorting_list(COMMON_TRANSPARENT));
    }

    /// Records and adapts a frame with one back-to-front list. Returns its meshes, the list and
    /// how many renderers were mapped again.
    fn frame(&mut self, world: &mut World) -> (Vec<u64>, Arc<DrawList>, usize) {
        self.record(world);
        let current = snapshot(world);
        let adapted = adapt_retained(
            (&current).into(),
            (&with_modes(&current)).into(),
            &Settings::default(),
            (false, None),
            &mut self.storage,
            None,
        );
        let list = adapted
            .frame
            .records
            .iter()
            .find_map(|record| match record {
                Record::Draws(list) => Some(Arc::clone(list)),
                _ => None,
            })
            .unwrap();
        let order = meshes(&adapted, &list)
            .into_iter()
            .map(|(mesh, _)| mesh)
            .collect();
        let remaps = adapted.report.renderer_remaps;
        self.storage.recycle(adapted.frame, adapted.placements);
        (order, list, remaps)
    }
}

/// Draws two one-member groups, then moves the farther one nearer than the other while its member
/// moves back by as much: by its group object, or by the object above that one.
fn resorted_after_a_move(move_the_parent: bool) {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    let parent = world.create_object(ObjectDesc::default()).unwrap();
    let moving = group_at(&mut world, Some(parent), 4.0, false);
    let member = member_at(&mut world, moving, 0, 0.0, lit);
    let still = group_at(&mut world, None, 2.0, false);
    member_at(&mut world, still, 1, 0.0, lit);
    let mut stage = Stage::new(&mut world);

    assert_eq!(stage.frame(&mut world).0, [0, 1]);
    let (_, held, _) = stage.frame(&mut world);
    let (_, unchanged, _) = stage.frame(&mut world);
    assert!(
        Arc::ptr_eq(&held, &unchanged),
        "an unchanged frame keeps its list, so the move below has a list to drop"
    );

    let (mover, from) = if move_the_parent {
        (parent, 0.0)
    } else {
        (moving, 4.0)
    };
    move_to(&mut world, mover, from - 3.0);
    move_to(&mut world, member, 3.0);
    let (order, _, remaps) = stage.frame(&mut world);
    assert_eq!(order, [1, 0]);
    assert_eq!(remaps, 0, "a group that moves maps no renderer again");
}

#[test]
fn a_moved_group_object_is_sorted_again_though_its_member_stays() {
    resorted_after_a_move(false);
}

#[test]
fn a_moved_parent_of_a_group_is_sorted_again_though_the_member_stays() {
    resorted_after_a_move(true);
}
