//! A camera canvas draws its pixel-mapped vertices through the shader inputs its canvas camera
//! would give: the shader reads the pixels per world unit of the projection and the world scale
//! of the object, and the game's mesh data was built from the canvas root's world scale of one
//! plane unit per pixel (`CanvasCamera::world_per_pixel`).
use super::*;

fn screen() -> f32 {
    f32::from(u16::try_from(SIDE).unwrap())
}

fn camera_object(world: &mut World) -> ComponentHandle {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap()
}

fn owned_quad(
    world: &World,
    owner: Option<CanvasCamera>,
    material_id: MaterialId,
    rect: [f32; 4],
) -> UiDraw {
    let mut draw = quad(Some(material(world, material_id)), None, rect);
    draw.canvas_camera = owner;
    draw
}

/// The scratch-target draws of `draws` placed at one renderer-list draw of `camera`, in order.
fn scratch_draws(world: &mut World, draws: Vec<UiDraw>) -> Vec<(Mat4, [f32; 16], [f32; 16])> {
    let (plan, layers) = plan(draws);
    let (frame, snapshot, _) = frame_snapshot(world, &plan, &layers);
    let mut available = available(&snapshot, 1, &[]);
    for mesh in frame.meshes() {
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
    let scratch = ids::render_texture(scratch_id());
    let matrix = |value: Option<&PropertyValue>, name: &str| match value {
        Some(PropertyValue::Matrix(value)) => *value,
        other => panic!("{name} is not a matrix: {other:?}"),
    };
    adapted
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Draws(list) if list.target.colors[0].texture == scratch => Some(list),
            _ => None,
        })
        .map(|list| {
            let renderer = &adapted.frame.renderers[&list.draws[0].renderer];
            let to_world = matrix(renderer.per_draw.values.get("unity_ObjectToWorld"), "world");
            let projection = matrix(list.values.values.get("glstate_matrix_projection"), "P");
            let view_projection = matrix(list.values.values.get("unity_MatrixVP"), "VP");
            (
                Mat4::from_cols_array(&to_world),
                projection,
                view_projection,
            )
        })
        .collect()
}

/// The pixels the shader's projection gives one world unit along x and y.
fn pixels_per_world_unit(projection: &[f32; 16]) -> [f32; 2] {
    [
        projection[0].abs() * screen() * 0.5,
        projection[5].abs() * screen() * 0.5,
    ]
}

/// Where the vertex at pixel `(x, y)` lands in clip space from the object matrix and VP matrix.
fn clip_of(to_world: Mat4, view_projection: &[f32; 16], pixel: [f32; 2]) -> [f32; 2] {
    let clip = Mat4::from_cols_array(view_projection)
        * to_world
        * glam::Vec4::new(pixel[0], pixel[1], 0., 1.);
    [clip.x / clip.w, clip.y / clip.w]
}

fn camera_world() -> (World, MaterialId, ComponentHandle) {
    let mut world = world();
    let camera = camera_object(&mut world);
    let red = flat(&mut world, [1., 0., 0., 1.]);
    set_ui_queue(&mut world, red);
    draw_camera_list(&mut world, camera);
    (world, red, camera)
}

#[test]
fn a_camera_canvas_run_gets_its_cameras_pixels_per_world_unit_and_the_planes_world_scale() {
    let (mut world, red, camera) = camera_world();
    let unit = 0.05;
    let owner = CanvasCamera {
        camera,
        layer: 0,
        world_per_pixel: unit,
    };
    let draw = owned_quad(&world, Some(owner), red, [2., 3., 3., 3.]);
    let drawn = scratch_draws(&mut world, vec![draw]);
    let [(to_world, projection, view_projection)] = drawn.as_slice() else {
        panic!("one camera run is drawn, got {}", drawn.len());
    };
    let [x, y] = pixels_per_world_unit(projection);
    assert!(
        (x - 1. / unit).abs() < 1e-2 && (y - 1. / unit).abs() < 1e-2,
        "{x} {y}"
    );
    assert_eq!(to_world.x_axis.x.to_bits(), unit.to_bits());
    assert_eq!(to_world.y_axis.y.to_bits(), unit.to_bits());
    // The vertices keep landing on the same pixels.
    let [cx, cy] = clip_of(*to_world, view_projection, [2., 3.]);
    assert!((cx - (2. * 2. / screen() - 1.)).abs() < 1e-4, "{cx}");
    assert!((cy.abs() - (1. - 2. * 3. / screen())).abs() < 1e-4, "{cy}");
}

#[test]
fn a_camera_canvas_projection_has_the_same_y_sign_as_its_view_projection() {
    let (mut world, red, camera) = camera_world();
    let owner = CanvasCamera {
        camera,
        layer: 0,
        world_per_pixel: 0.05,
    };
    let draw = owned_quad(&world, Some(owner), red, [2., 3., 3., 3.]);
    let drawn = scratch_draws(&mut world, vec![draw]);
    let [(to_world, projection, view_projection)] = drawn.as_slice() else {
        panic!("one camera run is drawn, got {}", drawn.len());
    };
    let expected = 1. - 2. * 3. / screen();
    let [_, from_view_projection] = clip_of(*to_world, view_projection, [2., 3.]);
    assert!(
        (from_view_projection - expected).abs() < 1e-4,
        "view projection clip y {from_view_projection}, expected {expected}"
    );
    let [_, from_projection] = clip_of(*to_world, projection, [2., 3.]);
    assert!(
        (from_projection - expected).abs() < 1e-4,
        "projection clip y {from_projection}, expected {expected}"
    );
    assert!(projection[5] < 0., "projection y scale {}", projection[5]);
}

#[test]
fn camera_canvas_runs_of_different_scales_in_one_pass_each_keep_their_own_inputs() {
    let (mut world, red, camera) = camera_world();
    let at = |world_per_pixel| {
        Some(CanvasCamera {
            camera,
            layer: 0,
            world_per_pixel,
        })
    };
    let planned = vec![
        owned_quad(&world, at(0.05), red, [0., 0., 3., 3.]),
        owned_quad(&world, at(0.1), red, [4., 4., 3., 3.]),
    ];
    let drawn = scratch_draws(&mut world, planned);
    assert_eq!(drawn.len(), 2);
    for ((to_world, projection, _), unit) in drawn.iter().zip([0.05_f32, 0.1]) {
        let [x, _] = pixels_per_world_unit(projection);
        assert!((x - 1. / unit).abs() < 1e-2, "{x} for {unit}");
        assert_eq!(to_world.x_axis.x.to_bits(), unit.to_bits());
    }
}

#[test]
fn a_unit_scale_camera_canvas_matches_the_screen_pixel_projection() {
    let (mut world, red, camera) = camera_world();
    let owner = CanvasCamera {
        camera,
        layer: 0,
        world_per_pixel: 1.,
    };
    let draw = owned_quad(&world, Some(owner), red, [2., 3., 3., 3.]);
    let drawn = scratch_draws(&mut world, vec![draw]);
    let [(to_world, projection, _)] = drawn.as_slice() else {
        panic!("one camera run is drawn");
    };
    assert_eq!(*to_world, Mat4::IDENTITY);
    assert_eq!(
        pixels_per_world_unit(projection).map(f32::to_bits),
        [1_f32.to_bits(); 2]
    );
}
