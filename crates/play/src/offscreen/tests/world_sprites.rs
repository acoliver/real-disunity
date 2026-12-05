//! A native `SpriteRenderer` uses authored lists, one indexed range, and the shared upload cache.
use std::collections::BTreeMap;

use glam::{Mat4, Vec3};
use worldrunner_disunity_runtime::MeshRange;
use worldrunner_render_program::ids::MeshId;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialEdit, RendererListDesc, RendererMesh,
};
use worldrunner_world_simulation::presentation::{Sprite, SpritePlacement, SpriteRenderer};
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, LocalTransform, MeshRenderer, ObjectDesc, World,
};

use super::super::{
    adapter::{Gpu, Settling},
    frame::Adapted,
    ui_mesh::{generated_channels, generated_generation},
};
use super::gpu::{MESH, Quad, shader};
use super::lists::{draw, drawing, lists, scene_with_planes};
use super::reclaim::Room;
use super::support::{renderer_with, snapshot, world};

const LAYER: u32 = 1 << 7;
const RENDERING_LAYER: u32 = 1 << 9;
const TINT: [f32; 4] = [0.75, 0.5, 0.25, 0.125];

fn sprite(world: &mut World) -> ComponentHandle {
    let shader = shader(world, "camera");
    let material = world.create_material(shader).unwrap();
    world
        .edit_material(material, MaterialEdit::RenderQueue(3100))
        .unwrap();
    let mesh = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(material)],
        sorting_layer: 4,
        rendering_layer_mask: RENDERING_LAYER,
        render_queue: Some(3100),
        ..MeshRenderer::default()
    };
    renderer_with(world, (0, true), MESH, mesh);
    let object = world
        .create_object(ObjectDesc {
            layer: 7,
            local_transform: LocalTransform {
                translation: Vec3::new(4., 0., 0.),
                ..LocalTransform::default()
            },
            ..ObjectDesc::default()
        })
        .unwrap();
    world
        .add_component(
            object,
            ComponentDesc::Sprite(SpriteRenderer {
                sprite: Some(Sprite {
                    identity: 0,
                    texture: 7,
                    rect: [2., 4., 8., 4.],
                    pivot: [0.5; 2],
                    pixels_per_unit: 4.,
                    texture_size: [16, 16],
                    placement: SpritePlacement::FullRect,
                }),
                color: TINT,
                material: Some(material),
                sorting_layer: 3,
                sorting_order: 20,
                rendering_layer_mask: RENDERING_LAYER,
                ..SpriteRenderer::default()
            }),
        )
        .unwrap()
}

fn list(world: &mut World, culling: u64, layer: u32, rendering: u32, tag: &str) {
    let mut desc = drawing(&[tag]);
    let RendererListDesc::Draw {
        cull,
        layer_mask,
        rendering_layer_mask,
        queue_min,
        queue_max,
        sorting,
        ..
    } = &mut desc
    else {
        unreachable!()
    };
    *cull = culling;
    *layer_mask = layer;
    *rendering_layer_mask = rendering;
    *queue_min = 3100;
    *queue_max = 3100;
    *sorting = 3;
    draw(world, desc);
}

fn frame(world: &mut World) -> GraphicsSnapshot {
    scene_with_planes(world, Mat4::IDENTITY, u32::MAX, vec![[-1., 0., 0., 3.5]]);
    super::lists::cull(world, 6, u32::MAX, vec![[-1., 0., 0., 2.5]]);
    list(world, 5, LAYER, RENDERING_LAYER, "Alpha");
    list(world, 5, u32::MAX, RENDERING_LAYER, "Alpha");
    list(world, 5, !LAYER, RENDERING_LAYER, "Alpha");
    list(world, 5, LAYER, !RENDERING_LAYER, "Alpha");
    list(world, 5, LAYER, RENDERING_LAYER, "MissingTag");
    list(world, 6, LAYER, RENDERING_LAYER, "Alpha");
    draw(
        world,
        RendererListDesc::Shadow {
            cull: 5,
            light_index: 0,
            planes: vec![],
            sphere: [0.; 4],
            objects_filter: 0,
            projection: 2,
            use_rendering_layer_mask_test: false,
        },
    );
    snapshot(world)
}

fn adapt(room: &mut Room, frame: &GraphicsSnapshot) -> Adapted {
    room.adapter.adapt(
        frame,
        &Quad,
        &mut Gpu {
            state: &mut room.state,
            runtime: &mut room.runtime,
        },
        false,
        &BTreeMap::new(),
        Settling::Wait,
    )
}

fn sequence(adapted: &Adapted) -> Vec<Vec<(MeshId, usize)>> {
    lists(adapted)
        .iter()
        .map(|list| {
            list.draws
                .iter()
                .map(|draw| (adapted.frame.renderers[&draw.renderer].mesh, draw.slot))
                .collect()
        })
        .collect()
}

#[test]
fn world_sprites_map_one_slot_through_filtered_sorted_lists_and_reuse_uploads() {
    let mut world = world();
    let component = sprite(&mut world);
    let mut room = Room::new(64 << 20);
    let original = frame(&mut world);
    let first = adapt(&mut room, &original);
    let seen = sequence(&first);
    assert_eq!(seen.len(), 3, "sprite-only list must produce one draw");
    let mesh = seen[0][0].0;
    assert_ne!(mesh, MeshId(MESH));
    assert_eq!(
        seen,
        [
            vec![(mesh, 0)],
            vec![(mesh, 0), (MeshId(MESH), 0)],
            vec![(MeshId(MESH), 0)]
        ]
    );
    assert_eq!(first.report.lists.draws_by_tag["Alpha"], 4);
    assert_eq!(first.report.lists.out_by_planes, 1);
    assert_eq!(
        first.report.lists.left_out["no pass with the list's tags"],
        1
    );
    assert_eq!(first.report.lists.left_out["casts no shadow"], 1);
    assert_eq!(first.report.lists.shadow_drawn, 0);
    assert_eq!(first.report.notes["generated mesh uploads"], 1);
    assert_range(&original);
    check_edits(&mut world, component, &mut room, mesh);
}

fn assert_range(frame: &GraphicsSnapshot) {
    let view = frame.renderers.iter().find(|v| v.layer == 7).unwrap();
    let RendererMesh::Generated {
        geometry,
        tint,
        colour,
        ..
    } = &view.mesh
    else {
        panic!("expected indexed sprite")
    };
    let mesh = generated_channels(
        geometry,
        *tint,
        *colour,
        generated_generation(geometry, *tint, *colour),
    );
    assert_eq!(mesh.vertex_count, 4);
    assert_eq!(
        mesh.ranges,
        [MeshRange {
            start: 0,
            count: 6,
            base_vertex: 0,
            topology: 0
        }]
    );
    let expected = [0.522_521_6, 0.214_041_14, 0.050_876_09, TINT[3]].repeat(4);
    for (actual, expected) in mesh
        .channels
        .iter()
        .find(|channel| channel.number == 3)
        .unwrap()
        .data
        .iter()
        .zip(expected)
    {
        assert!((actual - expected).abs() < 0.00001);
    }
}

fn check_edits(world: &mut World, handle: ComponentHandle, room: &mut Room, mesh: MeshId) {
    let object = world.component(handle).unwrap().object;
    world
        .set_local_transform(
            object,
            LocalTransform {
                translation: Vec3::new(4., 3., 0.),
                ..LocalTransform::default()
            },
        )
        .unwrap();
    let ComponentDesc::Sprite(mut renderer) = world.component(handle).unwrap().desc.clone() else {
        unreachable!()
    };
    let shader = shader(world, "camera");
    let material = world.create_material(shader).unwrap();
    world
        .edit_material(material, MaterialEdit::RenderQueue(3100))
        .unwrap();
    renderer.material = Some(material);
    renderer.sorting_layer = 5;
    renderer.sprite.as_mut().unwrap().texture = 8;
    for (flip_y, color, uploads) in [
        (false, TINT, 0),
        (true, TINT, 1),
        (true, [1.; 4], 1),
        (true, [1.; 4], 0),
    ] {
        renderer.flip_y = flip_y;
        renderer.color = color;
        world
            .set_component(handle, ComponentDesc::Sprite(renderer.clone()))
            .unwrap();
        let adapted = adapt(room, &frame(world));
        assert_eq!(sequence(&adapted)[0], [(mesh, 0)]);
        assert_eq!(sequence(&adapted)[1], [(MeshId(MESH), 0), (mesh, 0)]);
        assert_eq!(
            adapted
                .report
                .notes
                .get("generated mesh uploads")
                .copied()
                .unwrap_or(0),
            uploads
        );
    }
}

#[test]
fn world_sprite_tint_is_decoded_from_gamma_once_without_changing_alpha() {
    let mut world = world();
    sprite(&mut world);
    let frame = frame(&mut world);
    let view = frame.renderers.iter().find(|view| view.layer == 7).unwrap();
    let RendererMesh::Generated {
        geometry,
        tint,
        colour,
        ..
    } = &view.mesh
    else {
        panic!("expected generated sprite geometry")
    };
    let prepared = generated_channels(
        geometry,
        *tint,
        *colour,
        generated_generation(geometry, *tint, *colour),
    );
    let colours = &prepared
        .channels
        .iter()
        .find(|channel| channel.number == 3)
        .unwrap()
        .data;
    let expected = [0.522_521_6, 0.214_041_14, 0.050_876_09, TINT[3]];
    for colour in colours.chunks_exact(4) {
        for channel in 0..4 {
            assert!((colour[channel] - expected[channel]).abs() < 0.00001);
        }
    }
}
