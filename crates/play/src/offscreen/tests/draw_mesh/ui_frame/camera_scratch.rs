use worldrunner_world_simulation::graphics::{OffscreenWork, TargetRef};

use crate::offscreen::ui_frame::scratch_id;

use super::super::{material as shader_material, record};
use super::{
    CanvasCamera, ComponentDesc, FrameWork, MESH, Mat4, ObjectDesc, Record, Settings, World,
    adapt_snapshot, atlas_id, available, draw_camera_list, draw_mesh, flat, frame_snapshot, ids,
    material, plan, quad, scene, set_ui_queue,
};
use worldrunner_world_simulation::presentation::Camera;

const VIEWPORT: [f32; 4] = [1., 1., 3., 3.];
const SCISSOR: [f32; 4] = [2., 2., 2., 2.];

fn setup_camera(world: &mut World, target: TargetRef) -> CanvasCamera {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    for work in [
        OffscreenWork::SetupCamera {
            camera,
            view: Mat4::from_translation(glam::Vec3::new(0.25, -0.5, -2.)).to_cols_array(),
            projection: Mat4::from_scale(glam::Vec3::new(0.5, 0.75, 0.25)).to_cols_array(),
            target,
            buffers: None,
        },
        OffscreenWork::SetViewport { rect: VIEWPORT },
        OffscreenWork::EnableScissor { rect: SCISSOR },
        OffscreenWork::SetDepthBias {
            bias: 3.,
            slope_bias: 2.,
        },
    ] {
        record(world, work);
    }
    CanvasCamera { camera, layer: 0 }
}

#[test]
fn camera_scratch_draw_and_copy_preserve_the_following_host_draw_state() {
    let (mut world, output) = scene();
    let owner = setup_camera(&mut world, TargetRef::Render(output));
    let blue = flat(&mut world, [0., 0., 1., 1.]);
    draw_mesh(&mut world, MESH, Mat4::IDENTITY, blue, 0, -1);
    draw_camera_list(&mut world, owner.camera);
    draw_mesh(&mut world, MESH, Mat4::IDENTITY, blue, 0, -1);
    let screen = shader_material(&mut world, "ui_screen_position", [1.; 4], [0.; 4]);
    set_ui_queue(&mut world, screen);
    let mut draw = quad(Some(material(&world, screen)), None, [3., 2., 2., 2.]);
    draw.canvas_camera = Some(owner);
    let (plan, layers) = plan(vec![draw]);
    let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
    let mut available = available(&snapshot, 1, &[]);
    for mesh in frame.meshes().chain([MESH]) {
        available.meshes.insert(mesh);
        available.sub_meshes.insert(mesh, vec![6]);
    }
    let adapted = adapt_snapshot(
        FrameWork {
            snapshot: &snapshot,
            ui: Some(&frame),
            batch: crate::offscreen::UiBatch::Whole,
        },
        &available,
        &Settings::default(),
        false,
        None,
    );
    assert!(adapted.ui_error.is_none(), "{:?}", adapted.ui_error);
    let scratch_target = ids::render_texture(scratch_id());
    let records: Vec<_> = adapted
        .frame
        .records
        .iter()
        .filter(|record| {
            matches!(record, Record::Draws(_) | Record::CopyTextureRegion { .. })
                || matches!(record, Record::Clear { .. }) && record.target() == Some(scratch_target)
        })
        .collect();
    let [
        Record::Draws(before),
        Record::Clear {
            target: cleared,
            clear,
        },
        Record::Draws(scratch),
        Record::CopyTextureRegion {
            source,
            target,
            source_origin,
            target_origin,
            extent,
            ..
        },
        Record::Draws(after),
    ] = records.as_slice()
    else {
        panic!(
            "expected one scratch clear, draw and outbound copy between the host draws; skips: {:?}",
            adapted.report.skipped
        );
    };
    assert_eq!(before.target.colors[0].texture, ids::render_texture(output));
    assert_eq!(after.target, before.target);
    assert_eq!(before.raster.viewport, Some(VIEWPORT));
    assert_eq!(before.raster.scissor, Some(SCISSOR));
    assert_eq!(after.raster, before.raster);
    for name in ["unity_MatrixV", "unity_MatrixVP"] {
        let expected = before.values.values.get(name).expect("host camera matrix");
        assert_ne!(scratch.values.values.get(name), Some(expected));
        assert_eq!(after.values.values.get(name), Some(expected));
    }
    assert_eq!(cleared, &scratch.target);
    assert_eq!(clear.color, Some([0.; 4]));
    assert_eq!((clear.depth, clear.stencil), (None, None));
    assert_eq!(scratch.raster.scissor, Some([3., 2., 2., 2.]));
    assert_eq!(scratch.raster.depth_bias.map(f32::to_bits), [0; 2]);
    assert_eq!(*source, scratch.target.colors[0].texture);
    assert_eq!(*target, ids::render_texture(atlas_id()));
    assert_eq!(
        (*source_origin, *target_origin, *extent),
        ([3, 2], [0, 0], [2, 2])
    );
}
