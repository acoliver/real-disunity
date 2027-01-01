//! A native canvas leaf through the ordinary renderer-list mapper and mesh cache.
use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Mat4, Vec2, Vec3};
use worldrunner_disunity_runtime::PlayerTexture;
use worldrunner_render_plan::SceneTexture;
use worldrunner_render_program::ids::{MeshId, TextureId};
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_world_simulation::graphics::{
    GeneratedColour, GraphicsSnapshot, MaterialEdit, OffscreenWork, RendererListDesc,
};
use worldrunner_world_simulation::ui::{
    Canvas, CanvasRenderer, RectTransform, UiExtraUv, UiGeometry, UiVertex,
};
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, DrawSortKey, LocalTransform, MeshRenderer, ObjectDesc,
    ParentSpace, World,
};

use super::super::{adapter::Settling, assets::texture_of, frame::Adapted};
use super::gpu::{MESH, Quad, shader};
use super::lists::{draw, drawing, lists, scene_with_planes};
use super::reclaim::Room;
use super::support::{renderer_with, snapshot, world};
use crate::textures::{BlockPath, player_scene_texture};

const MASK: u32 = 1 << 7;
const CLIP: [f32; 4] = [-1., -0.5, 0.5, 1.];

fn geometry(marker: f32) -> Arc<UiGeometry> {
    let vertices = [[-1., -0.5, 0.], [0.5, -0.5, 0.], [0., 1., 0.]].map(|position| UiVertex {
        position,
        normal: [0., 0., -1.],
        uv: [0.125, 0.75],
        color: [0.25, 0.5, 0.75, 1.],
        extra_uv: UiExtraUv {
            uv0_zw: [3., 4.],
            uv1: [5., 6., 7., marker],
        },
    });
    Arc::new(UiGeometry::new(vertices.into(), vec![2, 0, 1]).unwrap())
}

fn canvas(world: &mut World) -> ComponentHandle {
    let root = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                sorting_layer: 5,
                sorting_order: 4,
                ..Canvas::default()
            }),
        )
        .unwrap();
    let leaf = world
        .create_object(ObjectDesc {
            layer: 7,
            local_transform: LocalTransform {
                scale: Vec3::new(-2., 2., 1.),
                ..LocalTransform::default()
            },
            ..ObjectDesc::default()
        })
        .unwrap();
    world
        .set_parent(leaf, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    world
        .add_component(
            leaf,
            ComponentDesc::RectTransform(RectTransform {
                anchored_position: Vec2::new(4., 2.),
                ..RectTransform::default()
            }),
        )
        .unwrap();
    let shade = shader(world, "untagged");
    let mat = world.create_material(shade).unwrap();
    world
        .edit_material(mat, MaterialEdit::RenderQueue(3100))
        .unwrap();
    world
        .add_component(
            leaf,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                geometry: Some(geometry(8.)),
                material_count: 1,
                world_material: Some(mat),
                clip_rect: Some([3., 1., 3., 3.]),
                color: [1., 0.5, 1., 0.5],
                ..CanvasRenderer::default()
            }),
        )
        .unwrap()
}

fn add_list(world: &mut World, layer: u32, cull_id: u64, criteria: u32) {
    let mut desc = drawing(&["SRPDefaultUnlit"]);
    let RendererListDesc::Draw {
        cull,
        layer_mask,
        queue_min,
        queue_max,
        sorting,
        ..
    } = &mut desc
    else {
        unreachable!()
    };
    *cull = cull_id;
    *layer_mask = layer;
    *queue_min = 3000;
    *queue_max = 3999;
    *sorting = criteria;
    draw(world, desc);
}

fn frame(world: &mut World) -> GraphicsSnapshot {
    scene_with_planes(world, Mat4::IDENTITY, u32::MAX, vec![[-1., 0., 0., 3.5]]);
    // The leaf origin x=4 is outside cull 5, but its box reaches x=3. Cull 6 rejects the entire box.
    let camera = super::support::camera(
        world,
        worldrunner_world_simulation::presentation::Camera::default(),
        Vec3::ZERO,
        glam::Quat::IDENTITY,
    );
    world
        .record_offscreen(OffscreenWork::Cull {
            id: 6,
            camera,
            culling_mask: u32::MAX,
            planes: vec![[-1., 0., 0., 2.5]],
            options: 0,
        })
        .unwrap();
    add_list(world, MASK, 5, 3);
    add_list(world, !MASK, 5, 3);
    add_list(world, u32::MAX, 5, 3);
    add_list(world, MASK, 6, 3);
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
    let mut gpu = super::super::adapter::Gpu {
        state: &mut room.state,
        runtime: &mut room.runtime,
    };
    room.adapter.adapt(
        frame,
        &Quad,
        &mut gpu,
        false,
        &BTreeMap::new(),
        Settling::Wait,
    )
}

fn mesh_sequence(adapted: &Adapted) -> Vec<Vec<(MeshId, usize)>> {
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
fn a_canvas_keeps_its_generated_mesh_until_eviction_and_gets_a_fresh_id_on_return() {
    let mut world = world();
    let idle = snapshot(&mut world);
    canvas(&mut world);
    let visible = frame(&mut world);
    let mut room = Room::new(64 << 20);
    let first = mesh_sequence(&adapt(&mut room, &visible))[0][0].0;

    adapt(&mut room, &idle);
    let warm = adapt(&mut room, &visible);
    assert_eq!(mesh_sequence(&warm)[0][0].0, first);
    assert!(!warm.report.notes.contains_key("generated mesh uploads"));
    drop(warm);

    adapt(&mut room, &idle);
    let budget = room.runtime.budget().0;
    let reclaimed =
        room.adapter
            .make_room_for(&mut room.state, &mut room.runtime, budget, Settling::Wait);
    assert_eq!(reclaimed.meshes, 1);
    assert_eq!(room.adapter.mesh_metadata_counts(), (0, 0, 0));
    let reloaded = adapt(&mut room, &visible);
    assert_ne!(mesh_sequence(&reloaded)[0][0].0, first);
    assert_eq!(reloaded.report.notes["generated mesh uploads"], 1);
}

#[test]
fn world_canvas_lists_bounds_sorting_clip_and_cache() {
    let mut world = world();
    let leaf = canvas(&mut world);
    let shade = shader(&mut world, "untagged");
    let material = world.create_material(shade).unwrap();
    renderer_with(
        &mut world,
        (0, true),
        MESH,
        MeshRenderer {
            material_count: 1,
            slot_materials: vec![Some(material)],
            render_queue: Some(3200),
            sorting_layer: 5,
            sorting_order: 3,
            ..MeshRenderer::default()
        },
    );
    let mut room = Room::new(64 << 20);
    let original = frame(&mut world);
    let first = adapt(&mut room, &original);
    let sequence = mesh_sequence(&first);
    let count = sequence.first().map_or(0, |list| {
        list.iter().filter(|(id, _)| *id != MeshId(MESH)).count()
    });
    assert_eq!(count, 1, "canvas-only list must have one uploaded draw");
    let canvas_mesh = sequence[0][0].0;
    assert_ne!(canvas_mesh, MeshId(MESH));
    assert_eq!(
        sequence,
        [
            vec![(canvas_mesh, 0)],
            vec![(MeshId(MESH), 0)],
            vec![(canvas_mesh, 0), (MeshId(MESH), 0)]
        ]
    );
    assert_eq!(first.report.lists.out_by_planes, 1);
    assert_eq!(first.report.lists.left_out["casts no shadow"], 1);
    let held = first
        .frame
        .renderers
        .values()
        .find(|view| view.mesh == canvas_mesh)
        .unwrap();
    assert_eq!(
        held.block.values.get("_ClipRect"),
        Some(&PropertyValue::Vector(CLIP))
    );
    assert_eq!(first.report.notes["generated mesh uploads"], 1);

    check_sort_ties_and_reuse(&mut room, original, canvas_mesh);
    check_geometry_edits(&mut room, &mut world, leaf, canvas_mesh);
}

fn bump_renderer_revision(snapshot: &mut GraphicsSnapshot, index: usize) {
    let next = snapshot
        .renderer_revisions
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        + 1;
    snapshot.renderer_revisions.make_mut()[index] = next;
    snapshot.renderer_content_revisions.make_mut()[index] = next;
}

fn check_sort_ties_and_reuse(room: &mut Room, mut tied: GraphicsSnapshot, canvas_mesh: MeshId) {
    let ordinary = tied
        .renderers
        .iter()
        .position(|view| view.layer == 0)
        .unwrap();
    tied.renderers.make_mut()[ordinary].render_queue = Some(3100);
    bump_renderer_revision(&mut tied, ordinary);
    let same_layer = adapt(room, &tied);
    assert_eq!(
        mesh_sequence(&same_layer)[2],
        [(MeshId(MESH), 0), (canvas_mesh, 0)]
    );
    let view = &mut tied.renderers.make_mut()[ordinary];
    view.sorting_layer = 6;
    view.sort_key = DrawSortKey::ungrouped(6, view.sorting_order);
    bump_renderer_revision(&mut tied, ordinary);
    let higher_layer = adapt(room, &tied);
    assert_eq!(
        mesh_sequence(&higher_layer)[2],
        [(canvas_mesh, 0), (MeshId(MESH), 0)]
    );
    assert!(
        !higher_layer
            .report
            .notes
            .contains_key("generated mesh uploads")
    );
}

fn check_geometry_edits(
    room: &mut Room,
    world: &mut World,
    leaf: ComponentHandle,
    canvas_mesh: MeshId,
) {
    for (marker, wanted_uploads) in [(9., 1), (9., 0)] {
        let ComponentDesc::CanvasRenderer(mut ui) = world.component(leaf).unwrap().desc.clone()
        else {
            unreachable!()
        };
        ui.geometry = Some(geometry(marker));
        world
            .set_component(leaf, ComponentDesc::CanvasRenderer(ui))
            .unwrap();
        let revised = adapt(room, &frame(world));
        assert_eq!(mesh_sequence(&revised)[0], [(canvas_mesh, 0)]);
        assert_eq!(
            revised
                .report
                .notes
                .get("generated mesh uploads")
                .copied()
                .unwrap_or(0),
            wanted_uploads
        );
    }
}

#[test]
fn world_canvas_packs_native_channels_and_index_order() {
    use super::super::ui_mesh::{generated_channels, generated_generation};
    use worldrunner_disunity_runtime::MeshRange;

    let geometry = geometry(8.);
    let tint = [1., 0.5, 1., 0.25];
    let colour = GeneratedColour::CanvasGamma;
    let packed = generated_channels(
        &geometry,
        tint,
        colour,
        generated_generation(&geometry, tint, colour),
    )
    .unwrap();
    assert_eq!(packed.vertex_count, 3);
    assert_eq!(packed.indices, [2, 0, 1]);
    assert_eq!(
        packed.ranges,
        [MeshRange {
            start: 0,
            count: 3,
            base_vertex: 0,
            topology: 0
        }]
    );
    let colours = &packed.channels[2];
    assert_eq!((colours.number, colours.dimension), (3, 4));
    assert_eq!(colours.data.len(), 12);
    for rgba in colours.data.chunks_exact(4) {
        super::support::assert_close(&rgba[..3], &[0.050_876_09, 0.050_876_09, 0.522_521_6]);
        assert_eq!(rgba[3].to_bits(), 0.25_f32.to_bits());
    }
    let channels: Vec<_> = packed
        .channels
        .iter()
        .filter(|channel| channel.number != 3)
        .map(|channel| (channel.number, channel.dimension, channel.data.as_slice()))
        .collect();
    assert_eq!(
        channels,
        [
            (0, 3, &[-1., -0.5, 0., 0.5, -0.5, 0., 0., 1., 0.][..]),
            (1, 3, &[0., 0., -1.].repeat(3)),
            (4, 4, &[0.125, 0.75, 3., 4.].repeat(3)),
            (5, 4, &[5., 6., 7., 8.].repeat(3)),
        ]
    );
}

#[test]
fn world_canvas_authored_alpha8_is_raw_while_stock_uses_coverage() {
    let texture = PlayerTexture {
        format: 1,
        width: 2,
        height: 1,
        distance_spread: 4,
        bytes: vec![112, 144],
        ..PlayerTexture::default()
    };
    let uploaded = texture_of(TextureId(1), &texture, None, false).unwrap();
    assert_eq!(uploaded.bytes, [255, 255, 255, 112, 255, 255, 255, 144]);
    let SceneTexture::Texels { bytes, .. } =
        player_scene_texture(&texture, BlockPath::Rgba8).unwrap()
    else {
        panic!("expected stock RGBA texels")
    };
    assert_eq!(bytes.as_ref(), [255, 255, 255, 4, 255, 255, 255, 255]);
}

#[test]
fn world_canvas_transparent_sort_preserves_mask_before_its_child() {
    let mut world = world();
    let mask = canvas(&mut world);
    let mask = world.component(mask).unwrap();
    let object = mask.object;
    let graphic = mask.desc.clone();
    let child = world
        .create_object(ObjectDesc {
            layer: 7,
            ..ObjectDesc::default()
        })
        .unwrap();
    world
        .set_parent(child, Some(object), ParentSpace::KeepLocal)
        .unwrap();
    world
        .add_component(
            child,
            ComponentDesc::RectTransform(RectTransform {
                anchored_position: Vec2::new(-8., 0.),
                ..RectTransform::default()
            }),
        )
        .unwrap();
    world.add_component(child, graphic).unwrap();
    scene_with_planes(&mut world, Mat4::IDENTITY, MASK, vec![]);
    add_list(&mut world, MASK, 5, 3);
    add_list(&mut world, MASK, 5, 23);
    let mut room = Room::new(64 << 20);
    let adapted = adapt(&mut room, &snapshot(&mut world));
    let sequence = mesh_sequence(&adapted);
    assert_eq!(sequence[0].len(), 2);
    assert_ne!(sequence[0][0], sequence[0][1]);
    assert_eq!(
        sequence[1], sequence[0],
        "a canvas child must not be drawn before its mask by distance sorting"
    );
}

#[test]
fn world_canvas_vertex_colours_are_bounded_before_packing() {
    use super::super::ui_mesh::{generated_channels, generated_generation};

    let vertex = |color| UiVertex {
        position: [0.; 3],
        normal: [0., 0., -1.],
        uv: [0.; 2],
        color,
        extra_uv: UiExtraUv::default(),
    };
    // A NaN vertex colour is refused when the mesh is built, so packing never sees one.
    let nan: [UiVertex; 3] = std::array::from_fn(|_| vertex([0.5, f32::NAN, 0.5, 1.]));
    assert!(UiGeometry::new(nan.into(), vec![0, 1, 2]).is_err());
    let vertices = [
        [f32::INFINITY, 2., -1., 2.],
        [f32::NEG_INFINITY, f32::MAX, 0.5, -3.],
        [0.5, 0.5, 0.5, f32::NEG_INFINITY],
    ]
    .map(vertex);
    let geometry = UiGeometry::new(vertices.into(), vec![0, 1, 2]).unwrap();
    let tint = [1., 1., 1., 1.];
    for colour in [GeneratedColour::CanvasGamma, GeneratedColour::Linear] {
        let generation = generated_generation(&geometry, tint, colour);
        let packed = generated_channels(&geometry, tint, colour, generation).unwrap();
        let colours = packed.channels.iter().find(|c| c.number == 3).unwrap();
        for rgba in colours.data.chunks_exact(4) {
            assert!(rgba.iter().all(|c| c.is_finite() && *c >= 0.), "{rgba:?}");
            assert!(rgba[3] <= 1., "{rgba:?}");
        }
        assert_eq!(colours.data[3].to_bits(), 1_f32.to_bits());
        assert_eq!(colours.data[7].to_bits(), 0_f32.to_bits());
        assert_eq!(colours.data[11].to_bits(), 0_f32.to_bits());
    }
}
