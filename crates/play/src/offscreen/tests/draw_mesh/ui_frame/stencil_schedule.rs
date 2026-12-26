use super::*;
use crate::offscreen::frame::adapt_snapshot;
use crate::offscreen::ids;
use crate::offscreen::ui_frame::scratch_id;
use crate::offscreen::{FrameWork, Settings};
use worldrunner_render_program::unity::offscreen::frame::Record;
use worldrunner_world_simulation::graphics::{MaterialEdit, OffscreenWork, RendererListDesc};

fn camera_list(world: &mut World, camera: ComponentHandle, cull: u64, queue: (i32, i32)) {
    world
        .record_offscreen(OffscreenWork::Cull {
            id: cull,
            camera,
            culling_mask: u32::MAX,
            planes: Vec::new(),
            options: 0,
        })
        .unwrap();
    let list = world
        .create_renderer_list(RendererListDesc::Draw {
            cull,
            pass_tags: vec!["Alpha".into()],
            queue_min: queue.0,
            queue_max: queue.1,
            layer_mask: u32::MAX,
            rendering_layer_mask: u32::MAX,
            sorting: 0,
            per_object: 0,
            override_material: None,
            override_pass: 0,
        })
        .unwrap();
    world
        .record_offscreen(OffscreenWork::DrawRendererList { list })
        .unwrap();
}

fn camera_world() -> (World, ComponentHandle) {
    let mut world = world();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    (world, camera)
}

fn adapted(
    world: &mut World,
    presentation: &UiPresentation,
    layers: &UiLayers,
) -> crate::offscreen::frame::Adapted {
    let (frame, snapshot, _) = frame_snapshot(world, presentation, layers);
    let mut ready = available(&snapshot, 1, &[]);
    for mesh in frame.meshes() {
        ready.meshes.insert(mesh);
        ready.sub_meshes.insert(mesh, vec![6]);
    }
    adapt_snapshot(
        FrameWork {
            snapshot: &snapshot,
            ui: Some(&frame),
            batch: crate::offscreen::UiBatch::Whole,
        },
        &ready,
        &Settings::default(),
        false,
        None,
    )
}

#[test]
fn scratch_depth_stencil_is_cleared_once_for_multiple_camera_work_positions() {
    let (mut world, camera) = camera_world();
    let red = flat(&mut world, [1., 0., 0., 1.]);
    let green = flat(&mut world, [0., 1., 0., 1.]);
    world
        .edit_material(red, MaterialEdit::RenderQueue(2000))
        .unwrap();
    world
        .edit_material(green, MaterialEdit::RenderQueue(3000))
        .unwrap();
    camera_list(&mut world, camera, 1, (0, 2500));
    camera_list(&mut world, camera, 2, (2501, 5000));
    let owner = Some(CanvasCamera {
        camera,
        layer: 0,
        world_per_pixel: 1.,
    });
    let mut a = quad(Some(material(&world, red)), None, [0., 0., 4., 4.]);
    let mut b = quad(Some(material(&world, green)), None, [4., 0., 4., 4.]);
    a.canvas_camera = owner;
    b.canvas_camera = owner;
    let (presentation, layers) = plan(vec![a, b]);
    let result = adapted(&mut world, &presentation, &layers);
    assert!(result.ui_error.is_none(), "{:?}", result.ui_error);
    let target = ids::render_texture(scratch_id());
    assert!(
        result
            .frame
            .records
            .iter()
            .filter(|r| matches!(r, Record::Draws(_)) && r.target() == Some(target))
            .count()
            >= 2
    );
    let clears = result.frame.records.iter().filter(|record| matches!(record,
        Record::Clear { target: attachments, clear }
            if attachments.colors[0].texture == target && clear.depth == Some(1.) && clear.stencil == Some(0) && clear.color.is_none()
    )).count();
    assert_eq!(
        clears, 1,
        "one combined depth/stencil clear, without clearing scratch colour"
    );
}

#[test]
fn camera_canvas_mask_child_and_pop_keep_canvas_order_in_one_list() {
    let (mut world, camera) = camera_world();
    let ids_material = [
        flat(&mut world, [1., 0., 0., 1.]),
        flat(&mut world, [0., 1., 0., 1.]),
        flat(&mut world, [0., 0., 1., 1.]),
    ];
    for id in ids_material {
        world
            .edit_material(id, MaterialEdit::RenderQueue(3000))
            .unwrap();
    }
    camera_list(&mut world, camera, 1, (2501, 5000));
    let owner = Some(CanvasCamera {
        camera,
        layer: 0,
        world_per_pixel: 1.,
    });
    let mut draws: Vec<_> = ids_material
        .into_iter()
        .enumerate()
        .map(|(order, id)| {
            let mut draw = quad(Some(material(&world, id)), None, [0., 0., 4., 4.]);
            draw.canvas_camera = owner;
            draw.hierarchy_order = order;
            draw
        })
        .collect();
    draws[2].pop_of = Some(0);
    let (presentation, layers) = plan(draws);
    let result = adapted(&mut world, &presentation, &layers);
    assert!(result.ui_error.is_none(), "{:?}", result.ui_error);
    let target = ids::render_texture(scratch_id());
    let actual: Vec<_> = result
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Draws(list) if list.target.colors[0].texture == target => Some(
                list.draws
                    .iter()
                    .filter_map(|draw| draw.material)
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(actual, ids_material.map(ids::material));
}
