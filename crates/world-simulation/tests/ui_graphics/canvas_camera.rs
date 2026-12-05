use super::*;

#[test]
fn camera_canvas_draws_name_the_only_camera_and_overlay_draws_do_not() {
    assert_presented_camera(false);
}

#[test]
fn camera_canvas_draws_name_the_second_camera_on_the_same_object() {
    assert_presented_camera(true);
}

fn assert_presented_camera(two_cameras: bool) {
    use worldrunner_world_simulation::ui::{
        contribution::extract_ui,
        presentation::{CanvasCamera, UiPresentation},
    };

    let (mut world, overlay) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    let camera_object = world.create_object(ObjectDesc::default()).unwrap();
    let first = world
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let camera = if two_cameras {
        world
            .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
            .unwrap()
    } else {
        first
    };
    let root = world
        .create_object(ObjectDesc {
            layer: 17,
            ..ObjectDesc::default()
        })
        .unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceCamera {
                    camera,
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
    assert_eq!(
        draws[0].canvas_camera,
        Some(CanvasCamera { camera, layer: 17 }),
        "nested camera canvas inherits the root layer"
    );
}

#[test]
fn nested_canvas_sorting_inherits_unless_override_is_enabled() {
    use worldrunner_world_simulation::ui::{
        contribution::extract_ui, presentation::UiPresentation,
    };

    let mut world = World::new(WorldSettings::default()).unwrap();
    let root = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                sorting_layer: 4,
                sorting_order: 125,
                ..Canvas::default()
            }),
        )
        .unwrap();
    draw(&mut world, root, renderer(unit_quad()));

    let inherited_canvas = element(&mut world, root);
    world
        .add_component(
            inherited_canvas,
            ComponentDesc::Canvas(Canvas {
                sorting_layer: 9,
                sorting_order: 0,
                ..Canvas::default()
            }),
        )
        .unwrap();
    let inherited_icon = element(&mut world, inherited_canvas);
    draw(&mut world, inherited_icon, renderer(unit_quad()));

    let overriding_canvas = element(&mut world, root);
    world
        .add_component(
            overriding_canvas,
            ComponentDesc::Canvas(Canvas {
                sorting_layer: 4,
                sorting_order: 0,
                override_sorting: true,
                ..Canvas::default()
            }),
        )
        .unwrap();
    let overriding_icon = element(&mut world, overriding_canvas);
    draw(&mut world, overriding_icon, renderer(unit_quad()));

    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, VIEWPORT).unwrap();
    let draws = UiPresentation::from_plan(&plan).draws;
    assert_eq!(
        draws
            .iter()
            .map(|draw| (draw.sorting_layer, draw.sorting_order))
            .collect::<Vec<_>>(),
        [(4, 0), (4, 125), (4, 125)]
    );
    assert!(
        draws[2].hierarchy_order > draws[1].hierarchy_order,
        "the inherited canvas draws after its parent's background in hierarchy order"
    );
}
