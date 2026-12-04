use super::*;

#[test]
fn camera_canvas_draws_name_the_camera_and_overlay_draws_do_not() {
    use worldrunner_world_simulation::ui::{
        contribution::extract_ui, presentation::UiPresentation,
    };

    let (mut world, overlay) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    let camera_object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let root = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceCamera {
                    camera: camera_object,
                    orthographic_size: 3.,
                    plane_distance: 10.,
                },
                ..Canvas::default()
            }),
        )
        .unwrap();
    let nested = element(&mut world, root);
    world
        .add_component(
            nested,
            ComponentDesc::Canvas(Canvas {
                override_sorting: true,
                sorting_order: -1,
                ..Canvas::default()
            }),
        )
        .unwrap();
    let child = element(&mut world, nested);
    draw(&mut world, child, renderer(unit_quad()));
    draw(&mut world, overlay, renderer(unit_quad()));

    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, VIEWPORT).unwrap();
    let draws = UiPresentation::from_plan(&plan).draws;
    assert_eq!(draws.len(), 2);
    assert_eq!(draws[1].canvas_camera, None, "overlay canvas");
    assert_eq!(draws[0].canvas_camera, Some(camera), "nested camera canvas");
}
