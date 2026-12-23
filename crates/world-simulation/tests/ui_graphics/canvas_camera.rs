use super::*;
use worldrunner_world_simulation::ui::UiLayoutRules;

#[test]
fn camera_canvas_live_size_tracks_camera_while_explicit_size_stays_fixed() {
    let (mut world, _, camera) = camera_canvas_fixture(true);
    let live_canvas = sized_camera_canvas(&mut world, camera, 0.);
    let explicit_canvas = sized_camera_canvas(&mut world, camera, 5.);
    let pixel = 1. / UVec2::from(VIEWPORT).as_vec2().y;
    let initial = world
        .ui_layout(UVec2::from(VIEWPORT), &UiLayoutRules::default())
        .unwrap();
    let live_scale = initial
        .rect(live_canvas)
        .unwrap()
        .canvas_camera
        .unwrap()
        .world_per_pixel;
    let explicit_scale = initial
        .rect(explicit_canvas)
        .unwrap()
        .canvas_camera
        .unwrap()
        .world_per_pixel;
    assert!((live_scale - 10. * pixel).abs() < 1e-6);
    assert!((explicit_scale - 10. * pixel).abs() < 1e-6);

    world
        .set_component(
            camera,
            ComponentDesc::Camera(Camera {
                half_height: 8.,
                ..Camera::default()
            }),
        )
        .unwrap();
    let updated = world
        .ui_layout(UVec2::from(VIEWPORT), &UiLayoutRules::default())
        .unwrap();
    let live_scale = updated
        .rect(live_canvas)
        .unwrap()
        .canvas_camera
        .unwrap()
        .world_per_pixel;
    let explicit_scale = updated
        .rect(explicit_canvas)
        .unwrap()
        .canvas_camera
        .unwrap()
        .world_per_pixel;
    assert!((live_scale - 16. * pixel).abs() < 1e-6);
    assert!((explicit_scale - 10. * pixel).abs() < 1e-6);
}

#[test]
fn hidden_camera_canvas_with_invalid_pose_does_not_refuse_when_disabled() {
    check_hidden_camera_with_invalid_pose(false, true);
}

#[test]
fn hidden_camera_canvas_with_invalid_pose_does_not_refuse_when_inactive() {
    check_hidden_camera_with_invalid_pose(true, false);
}

fn check_hidden_camera_with_invalid_pose(enabled: bool, active: bool) {
    use worldrunner_world_simulation::LocalTransform;

    let (mut world, camera_object, camera) = camera_canvas_fixture(enabled);
    camera_canvas_with_graphic(&mut world, camera);
    world.set_active(camera_object, active).unwrap();
    world
        .set_local_transform(
            camera_object,
            LocalTransform {
                scale: glam::Vec3::new(2., 1., 1.),
                ..LocalTransform::default()
            },
        )
        .unwrap();

    assert!(camera_canvas_graphics(&world).is_empty());
}

#[test]
fn disabled_canvas_camera_draws_nothing() {
    let (mut world, camera_object, camera) = camera_canvas_fixture(false);
    let canvas = camera_canvas_with_graphic(&mut world, camera);

    assert!(camera_canvas_graphics(&world).is_empty());
    assert!(world.active_in_hierarchy(camera_object).unwrap());
    assert!(
        world
            .ui_layout(glam::UVec2::from(VIEWPORT), &UiLayoutRules::default())
            .unwrap()
            .rect(canvas)
            .is_none()
    );
}

#[test]
fn canvas_camera_on_inactive_game_object_draws_nothing() {
    let (mut world, camera_object, camera) = camera_canvas_fixture(true);
    camera_canvas_with_graphic(&mut world, camera);
    world.set_active(camera_object, false).unwrap();

    assert!(camera_canvas_graphics(&world).is_empty());
}

#[test]
fn canvas_camera_under_inactive_ancestor_draws_nothing() {
    let (mut world, camera_object, camera) = camera_canvas_fixture(true);
    camera_canvas_with_graphic(&mut world, camera);
    let ancestor = world.create_object(ObjectDesc::default()).unwrap();
    world
        .set_parent(camera_object, Some(ancestor), ParentSpace::KeepLocal)
        .unwrap();
    world.set_active(ancestor, false).unwrap();

    assert!(camera_canvas_graphics(&world).is_empty());
}

#[test]
fn canvas_on_inactive_game_object_draws_nothing() {
    let (mut world, _, camera) = camera_canvas_fixture(true);
    let canvas = camera_canvas_with_graphic(&mut world, camera);
    world.set_active(canvas, false).unwrap();

    assert!(camera_canvas_graphics(&world).is_empty());
}

#[test]
fn canvas_under_inactive_ancestor_draws_nothing() {
    let (mut world, _, camera) = camera_canvas_fixture(true);
    let canvas = camera_canvas_with_graphic(&mut world, camera);
    let ancestor = world.create_object(ObjectDesc::default()).unwrap();
    world
        .set_parent(canvas, Some(ancestor), ParentSpace::KeepLocal)
        .unwrap();
    world.set_active(ancestor, false).unwrap();

    assert!(camera_canvas_graphics(&world).is_empty());
}

fn camera_canvas_graphics(world: &World) -> Vec<worldrunner_world_simulation::ui::UiGraphic> {
    let layout = world
        .ui_layout(glam::UVec2::from(VIEWPORT), &UiLayoutRules::default())
        .unwrap();
    worldrunner_world_simulation::ui::extract_graphics(world, &layout).unwrap()
}

fn camera_canvas_with_graphic(
    world: &mut World,
    camera: worldrunner_world_simulation::ComponentHandle,
) -> ObjectHandle {
    sized_camera_canvas(world, camera, 3.)
}

fn sized_camera_canvas(
    world: &mut World,
    camera: worldrunner_world_simulation::ComponentHandle,
    orthographic_size: f32,
) -> ObjectHandle {
    let canvas = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            canvas,
            ComponentDesc::RectTransform(RectTransform::default()),
        )
        .unwrap();
    world
        .add_component(
            canvas,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceCamera {
                    camera,
                    orthographic_size,
                    plane_distance: 10.,
                },
                ..Canvas::default()
            }),
        )
        .unwrap();
    let graphic = element(world, canvas);
    draw(world, graphic, renderer(unit_quad()));
    canvas
}

fn camera_canvas_fixture(
    enabled: bool,
) -> (
    World,
    ObjectHandle,
    worldrunner_world_simulation::ComponentHandle,
) {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let camera_object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(
            camera_object,
            ComponentDesc::Camera(Camera {
                enabled,
                ..Camera::default()
            }),
        )
        .unwrap();
    (world, camera_object, camera)
}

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
        Some(CanvasCamera {
            camera,
            layer: 17,
            world_per_pixel: 2. * 3. / 600.,
        }),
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

#[test]
fn retired_canvas_camera_is_omitted_without_hiding_its_live_sibling() {
    use worldrunner_world_simulation::TimeSpan;

    let (mut world, camera_object, selected) = camera_canvas_fixture(true);
    let sibling = world
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let selected_canvas = camera_canvas_with_graphic(&mut world, selected);
    let sibling_canvas = camera_canvas_with_graphic(&mut world, sibling);

    world.destroy_component(selected).unwrap();
    let pending = world
        .ui_layout(glam::UVec2::from(VIEWPORT), &UiLayoutRules::default())
        .unwrap();
    assert!(pending.rect(selected_canvas).is_none());
    assert!(pending.rect(sibling_canvas).is_some());
    world.advance(TimeSpan::ZERO).unwrap();

    let layout = world
        .ui_layout(glam::UVec2::from(VIEWPORT), &UiLayoutRules::default())
        .unwrap();
    assert!(layout.rect(selected_canvas).is_none());
    assert!(layout.rect(sibling_canvas).is_some());
    let graphics = worldrunner_world_simulation::ui::extract_graphics(&world, &layout).unwrap();
    assert_eq!(graphics.len(), 1);
    assert_eq!(graphics[0].canvas, sibling_canvas);
}

#[test]
fn removed_camera_canvas_can_be_replaced_with_a_live_sibling_camera() {
    let (mut world, camera_object, selected) = camera_canvas_fixture(true);
    let sibling = world
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let canvas = camera_canvas_with_graphic(&mut world, selected);
    let canvas_component = world
        .published_components()
        .find(|c| c.object == canvas && matches!(c.desc, ComponentDesc::Canvas(_)))
        .unwrap()
        .handle;
    let sibling_canvas = camera_canvas_with_graphic(&mut world, sibling);

    world.remove_component(selected).unwrap();
    assert_eq!(camera_canvas_graphics(&world).len(), 1);

    let replacement = Canvas {
        mode: CanvasMode::ScreenSpaceCamera {
            camera: sibling,
            orthographic_size: 3.,
            plane_distance: 10.,
        },
        ..Canvas::default()
    };
    world
        .set_component(canvas_component, ComponentDesc::Canvas(replacement))
        .unwrap();

    let layout = world
        .ui_layout(glam::UVec2::from(VIEWPORT), &UiLayoutRules::default())
        .unwrap();
    assert!(layout.rect(canvas).is_some());
    assert!(layout.rect(sibling_canvas).is_some());
    assert_eq!(
        worldrunner_world_simulation::ui::extract_graphics(&world, &layout)
            .unwrap()
            .len(),
        2
    );
}
