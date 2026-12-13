use super::graphics_world::{camera, material, object, renderer, shader, snapshot, world};
use super::{MESH, decode, encode};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::sync::Arc;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId, OffscreenWork, RendererMesh,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::ui::{
    Canvas, CanvasGroup, CanvasMode, CanvasRenderer, RectTransform, UiExtraUv, UiGeometry, UiVertex,
};
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, LocalTransform, ObjectHandle, ParentSpace, World,
};

const LAYER: u8 = 13;
const MASK: u32 = 1 | (1 << LAYER);

fn geometry(marker: f32) -> Arc<UiGeometry> {
    Arc::new(
        UiGeometry::new(
            [Vec3::ZERO, Vec3::X, Vec3::Y]
                .map(|p| UiVertex {
                    position: p.to_array(),
                    normal: [0., 0., -1.],
                    uv: [0.125, 0.75],
                    color: [1., 0.5, 0.25, 0.125],
                    extra_uv: UiExtraUv {
                        uv0_zw: [2., 3.],
                        uv1: [4., 5., 6., marker],
                    },
                })
                .into(),
            vec![2, 1, 0],
        )
        .unwrap(),
    )
}

fn rect(
    world: &mut World,
    layer: u8,
    parent: Option<ObjectHandle>,
    rect: RectTransform,
) -> ObjectHandle {
    let node = object(world, layer, Vec3::ZERO, Quat::IDENTITY);
    world
        .set_parent(node, parent, ParentSpace::KeepLocal)
        .unwrap();
    world
        .add_component(node, ComponentDesc::RectTransform(rect))
        .unwrap();
    node
}

fn cull(world: &mut World, id: u64, mask: u32) {
    let camera = camera(
        world,
        Camera {
            culling_mask: mask,
            ..Camera::default()
        },
        Vec3::ZERO,
        Quat::IDENTITY,
    );
    world
        .record_offscreen(OffscreenWork::Cull {
            id,
            camera,
            culling_mask: mask,
            planes: vec![],
            options: 0,
        })
        .unwrap();
}

fn recorded(frame: &GraphicsSnapshot, record: u32) -> &[u32] {
    &frame.renderer_sets[frame.record_sets[&record] as usize]
}

#[test]
fn world_canvas_membership_is_captured_and_geometry_is_live() {
    let (mut world, scene) = scene();
    let Scene {
        ui,
        draw,
        canvas,
        group,
        settings,
        leaf,
        nested,
        screen,
        mat,
    } = scene;
    cull(&mut world, 1, MASK);
    cull(&mut world, 2, 1);
    world
        .set_component(
            draw,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                geometry: Some(geometry(9.)),
                ..ui.clone()
            }),
        )
        .unwrap();
    cull(&mut world, 3, MASK);
    change_membership(
        &mut world,
        &ui,
        [draw, canvas, group],
        settings,
        [leaf, nested, screen],
    );
    let frame = snapshot(&mut world);
    assert_eq!(
        recorded(&frame, 0),
        [0, 1],
        "the world leaf belongs to the first cull"
    );
    assert_eq!(frame.record_sets[&0], frame.record_sets[&2]);
    for record in [1, 3, 4, 5, 6, 7] {
        assert_eq!(recorded(&frame, record), [0], "record {record}");
    }
    assert_eq!(recorded(&frame, 8), [0, 1]);
    assert_view(&frame, draw, mat);

    cull(&mut world, 10, MASK);
    world
        .set_component(
            draw,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                geometry: None,
                ..ui.clone()
            }),
        )
        .unwrap();
    assert_eq!(recorded(&snapshot(&mut world), 0), [0]);
    world
        .set_component(draw, ComponentDesc::CanvasRenderer(ui))
        .unwrap();
    cull(&mut world, 11, MASK);
    world.destroy_object(leaf).unwrap();
    assert_eq!(recorded(&snapshot(&mut world), 0), [0]);
}

struct Scene {
    ui: CanvasRenderer,
    draw: ComponentHandle,
    canvas: ComponentHandle,
    group: ComponentHandle,
    settings: Canvas,
    leaf: ObjectHandle,
    nested: ObjectHandle,
    screen: ObjectHandle,
    mat: MaterialId,
}

fn scene() -> (World, Scene) {
    let mut world = world();
    let shade = shader(&mut world, "Canvas");
    let mat = material(&mut world, shade);
    renderer(&mut world, 0, MESH, vec![Some(mat)]);
    let root = rect(&mut world, 0, None, RectTransform::default());
    let settings = Canvas {
        sorting_layer: 2,
        sorting_order: 3,
        ..Canvas::default()
    };
    let canvas = world
        .add_component(root, ComponentDesc::Canvas(settings))
        .unwrap();
    let nested = rect(&mut world, 0, Some(root), RectTransform::default());
    world
        .add_component(
            nested,
            ComponentDesc::Canvas(Canvas {
                sorting_layer: -7,
                sorting_order: 19,
                override_sorting: true,
                ..Canvas::default()
            }),
        )
        .unwrap();
    let leaf = rect(
        &mut world,
        LAYER,
        Some(nested),
        RectTransform {
            anchor_min: Vec2::ONE,
            anchor_max: Vec2::ONE,
            anchored_position: Vec2::new(2., 4.),
            ..RectTransform::default()
        },
    );
    let scale = Vec3::new(-2., 4., 1.);
    world
        .set_local_transform(
            leaf,
            LocalTransform {
                scale,
                ..LocalTransform::default()
            },
        )
        .unwrap();
    let ui = CanvasRenderer {
        geometry: Some(geometry(7.)),
        material_count: 1,
        world_material: Some(mat),
        color: [0.5, 1., 1., 0.5],
        clip_rect: Some([44., 50., 4., 8.]),
        ..CanvasRenderer::default()
    };
    let draw = world
        .add_component(leaf, ComponentDesc::CanvasRenderer(ui.clone()))
        .unwrap();
    let screen = rect(&mut world, 0, None, RectTransform::default());
    world
        .add_component(
            screen,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                ..settings
            }),
        )
        .unwrap();
    let nested_screen = rect(&mut world, 0, Some(screen), RectTransform::default());
    world
        .add_component(nested_screen, ComponentDesc::Canvas(settings))
        .unwrap();
    for parent in [screen, nested_screen] {
        let child = rect(&mut world, LAYER, Some(parent), RectTransform::default());
        world
            .add_component(child, ComponentDesc::CanvasRenderer(ui.clone()))
            .unwrap();
    }
    let group = world
        .add_component(
            root,
            ComponentDesc::CanvasGroup(CanvasGroup {
                alpha: 0.5,
                ..CanvasGroup::default()
            }),
        )
        .unwrap();
    (
        world,
        Scene {
            ui,
            draw,
            canvas,
            group,
            settings,
            leaf,
            nested,
            screen,
            mat,
        },
    )
}

fn assert_view(frame: &GraphicsSnapshot, draw: ComponentHandle, mat: MaterialId) {
    let scale = Vec3::new(-2., 4., 1.);
    let view = &frame.renderers[1];
    assert_eq!(
        Mat4::from_cols_array(&view.local_to_world),
        Mat4::from_scale_rotation_translation(scale, Quat::IDENTITY, Vec3::new(52., 54., 0.))
    );
    assert_eq!(
        (
            view.layer,
            view.rendering_layer_mask,
            view.shadow_casting_mode
        ),
        (u32::from(LAYER), 1, 0)
    );
    assert_eq!(
        (view.sorting_layer, view.sorting_order, view.render_queue),
        (-7, 19, None)
    );
    assert_eq!(view.materials, [Some(mat)]);
    assert!(frame.materials.contains_key(&mat));
    assert_eq!(
        view.property_block.as_ref().unwrap().vector("_ClipRect"),
        Some([2., -1., 4., 1.])
    );
    assert_eq!(decode(&encode(frame).unwrap()).unwrap(), *frame);

    for snapshot in [frame.clone(), decode(&encode(frame).unwrap()).unwrap()] {
        let RendererMesh::Generated {
            component,
            geometry: data,
            tint,
            ..
        } = &snapshot.renderers[1].mesh
        else {
            panic!("expected a canvas leaf")
        };
        assert_eq!(*component, draw);
        assert_eq!(
            tint.map(f32::to_bits),
            [0.5_f32, 1., 1., 0.25].map(f32::to_bits)
        );
        assert_eq!(data.vertices(), geometry(9.).vertices());
        assert_eq!(data.indices(), [2, 1, 0]);
    }
}

#[test]
fn unsupported_relative_clip_skips_only_its_leaf() {
    let (mut world, scene) = scene();
    let mut local = world.local_transform(scene.leaf).unwrap();
    local.rotation = Quat::from_rotation_z(0.4);
    world.set_local_transform(scene.leaf, local).unwrap();
    cull(&mut world, 1, MASK);
    cull(&mut world, 2, MASK);
    let frame = snapshot(&mut world);
    assert_eq!(recorded(&frame, 0), [0]);
    assert_eq!(recorded(&frame, 1), [0]);
    assert_eq!(frame.canvas_unsupported_clips, 1);
    assert_eq!(decode(&encode(&frame).unwrap()).unwrap(), frame);
}

fn change_membership(
    world: &mut World,
    ui: &CanvasRenderer,
    [draw, canvas, group]: [ComponentHandle; 3],
    settings: Canvas,
    [leaf, nested, screen]: [ObjectHandle; 3],
) {
    let updated = CanvasRenderer {
        geometry: Some(geometry(9.)),
        ..ui.clone()
    };
    let mut hidden = updated.clone();
    hidden.flags.cull = true;
    world
        .set_component(draw, ComponentDesc::CanvasRenderer(hidden))
        .unwrap();
    cull(world, 4, MASK);
    world
        .set_component(draw, ComponentDesc::CanvasRenderer(updated))
        .unwrap();
    world
        .set_component(
            canvas,
            ComponentDesc::Canvas(Canvas {
                enabled: false,
                ..settings
            }),
        )
        .unwrap();
    cull(world, 5, MASK);
    world
        .set_component(
            canvas,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                ..settings
            }),
        )
        .unwrap();
    cull(world, 6, MASK);
    world
        .set_component(canvas, ComponentDesc::Canvas(settings))
        .unwrap();
    world
        .set_component(
            group,
            ComponentDesc::CanvasGroup(CanvasGroup {
                alpha: 0.,
                ..CanvasGroup::default()
            }),
        )
        .unwrap();
    cull(world, 7, MASK);
    world
        .set_component(
            group,
            ComponentDesc::CanvasGroup(CanvasGroup {
                alpha: 0.5,
                ..CanvasGroup::default()
            }),
        )
        .unwrap();
    world
        .set_parent(leaf, Some(screen), ParentSpace::KeepLocal)
        .unwrap();
    world.set_layer(leaf, LAYER + 1).unwrap();
    cull(world, 8, MASK);
    world
        .set_parent(leaf, Some(nested), ParentSpace::KeepLocal)
        .unwrap();
    world.set_layer(leaf, LAYER).unwrap();
    cull(world, 9, MASK);
}

#[test]
fn world_canvas_snapshot_keeps_root_translation_under_a_plain_parent() {
    let mut world = world();
    let parent_offset = Vec3::new(10., 0., -20.);
    let parent = object(&mut world, 0, parent_offset, Quat::IDENTITY);
    let root = rect(&mut world, 0, Some(parent), RectTransform::default());
    let translation = Vec3::new(14., 6.81, -27.);
    let scale = Vec3::splat(0.01);
    let rotation = Quat::from_rotation_y(0.5);
    world
        .set_local_transform(
            root,
            LocalTransform {
                translation,
                scale,
                rotation,
            },
        )
        .unwrap();
    world
        .add_component(root, ComponentDesc::Canvas(Canvas::default()))
        .unwrap();
    let leaf = rect(
        &mut world,
        LAYER,
        Some(root),
        RectTransform {
            anchored_position: Vec2::new(0., 50.),
            ..RectTransform::default()
        },
    );
    world
        .add_component(
            leaf,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                geometry: Some(geometry(1.)),
                ..CanvasRenderer::default()
            }),
        )
        .unwrap();
    cull(&mut world, 1, MASK);
    let frame = snapshot(&mut world);
    let [view] = frame.renderers.as_slice() else {
        panic!("expected one canvas leaf")
    };
    let expected =
        Mat4::from_scale_rotation_translation(scale, rotation, parent_offset + translation)
            * Mat4::from_translation(Vec3::Y * 50.);
    assert_eq!(Mat4::from_cols_array(&view.local_to_world), expected);
    let layout = world
        .ui_layout(
            glam::UVec2::new(1280, 720),
            &worldrunner_world_simulation::ui::UiLayoutRules::default(),
        )
        .unwrap();
    assert_eq!(layout.rect(leaf).unwrap().local_to_world, expected);
}

#[test]
fn world_canvas_tints_are_clamped_for_hostile_authoring_and_the_renderer_keeps_its_values() {
    let (mut world, scene) = scene();
    let hostile = CanvasRenderer {
        color: [-1., f32::NAN, 3., 9.],
        alpha: 7.,
        ..scene.ui.clone()
    };
    world
        .set_component(scene.draw, ComponentDesc::CanvasRenderer(hostile.clone()))
        .unwrap();
    cull(&mut world, 1, MASK);
    let frame = snapshot(&mut world);
    for snapshot in [frame.clone(), decode(&encode(&frame).unwrap()).unwrap()] {
        let tint = snapshot
            .renderers
            .iter()
            .find_map(|view| match &view.mesh {
                RendererMesh::Generated {
                    component, tint, ..
                } if *component == scene.draw => Some(*tint),
                _ => None,
            })
            .expect("the world leaf is drawn");
        assert_eq!(tint.map(f32::to_bits), [0., 0., 3., 0.5].map(f32::to_bits));
    }
    let ComponentDesc::CanvasRenderer(kept) = world.component(scene.draw).unwrap().desc.clone()
    else {
        panic!("expected a canvas renderer")
    };
    assert_eq!(
        kept.color.map(f32::to_bits),
        hostile.color.map(f32::to_bits)
    );
    assert_eq!(kept.alpha.to_bits(), 7_f32.to_bits());
}
