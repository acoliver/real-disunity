use super::*;

fn rejected_camera_placement(create_list: bool) -> String {
    let mut world = world();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let red = flat(&mut world, [1., 0., 0., 1.]);
    let mut draw = quad(Some(material(&world, red)), None, [0., 0., 8., 8.]);
    set_ui_queue(&mut world, red);
    draw.canvas_camera = Some(CanvasCamera {
        camera,
        layer: 0,
        world_per_pixel: 1.,
    });
    if create_list {
        camera_list(&mut world, camera);
    }
    let (plan, layers) = plan(vec![draw]);
    let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let meshes = stored([]);
    let work = crate::offscreen::FrameWork {
        snapshot: &snapshot,
        ui: Some(&frame),
        batch: crate::offscreen::UiBatch::Whole,
    };
    let error = match host.flush_work(work, &frame.assets(&meshes)) {
        Ok(_) => panic!("camera {camera:?} must not draw without a matching renderer list draw"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains(&format!("camera {camera:?}")), "{error}");
    error
}

#[test]
fn camera_spans_without_a_matching_ui_draw_are_refused() {
    for create_list in [false, true] {
        let error = rejected_camera_placement(create_list);
        assert!(error.contains("missing UI placement"), "{error}");
        assert!(error.contains("no matching renderer list draw"), "{error}");
    }
}

fn canvas_with_two_cameras() -> (World, [ComponentHandle; 2], UiPresentation) {
    let mut world = world();
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    let cameras = std::array::from_fn(|_| {
        world
            .add_component(owner, ComponentDesc::Camera(Camera::default()))
            .unwrap()
    });
    let red = flat(&mut world, [1., 0., 0., 1.]);
    set_ui_queue(&mut world, red);
    let root = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    let mode = CanvasMode::ScreenSpaceCamera {
        camera: cameras[1],
        orthographic_size: 4.,
        plane_distance: 10.,
    };
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode,
                ..Canvas::default()
            }),
        )
        .unwrap();
    ui_element(
        &mut world,
        root,
        vec![canvas_renderer(square(4.), Some(red))],
    );
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let extracted = extract_ui(&world, &fonts, [SIDE, SIDE]).unwrap();
    (world, cameras, UiPresentation::from_plan(&extracted))
}

#[test]
fn shared_object_camera_list_draw_from_the_assigned_camera_places_the_canvas() {
    let (mut world, [_, camera], plan) = canvas_with_two_cameras();
    draw_camera_list(&mut world, camera);
    let layers = plan.layers([SIDE, SIDE], LIMIT);
    assert_eq!(layers.runs.len(), 1);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.is(layers.runs[0].atlas, RED),
        "the assigned camera places the canvas"
    );
    assert!(atlas.outcome.report.failures.is_empty());
}

#[test]
fn shared_object_camera_list_draw_from_the_first_camera_leaves_the_canvas_missing() {
    let (mut world, [first, assigned], plan) = canvas_with_two_cameras();
    draw_camera_list(&mut world, first);
    let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &plan.layers([SIDE, SIDE], LIMIT));
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let work = crate::offscreen::FrameWork {
        snapshot: &snapshot,
        ui: Some(&frame),
        batch: crate::offscreen::UiBatch::Whole,
    };
    let error = match host.flush_work(work, &frame.assets(&stored([]))) {
        Ok(_) => panic!("the first camera cannot place the second camera's canvas"),
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains(&format!("missing UI placement for camera {assigned:?}")),
        "{error}"
    );
}
