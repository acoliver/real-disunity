//! Text on a canvas a UI camera renders keeps its world points in the UI plan, and the
//! presentation draws it on the screen where that camera puts it: the same place as text on an
//! overlay canvas that fills the screen the same way.
#![cfg(feature = "ui")]
mod ui_font;

use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::presentation::extraction::{
    SpriteQuad, append_ui_from, extract_world,
};
use worldrunner_world_simulation::ui::contribution::extract_ui;
use worldrunner_world_simulation::ui::{
    Canvas, CanvasMode, FontBook, RectTransform, TextRun, UiLimits,
};
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, ObjectDesc, ObjectHandle, World, WorldSettings,
};

const VIEWPORT: [u32; 2] = [800, 600];

/// The UI plan's overlay flag for the text, and the glyph quads the presentation draws, for one
/// canvas in `mode` presented by a camera that also renders a camera canvas.
fn drawn(mode: impl FnOnce(ComponentHandle) -> CanvasMode) -> (bool, Vec<SpriteQuad>) {
    let (world, fonts, _) = text_world(mode, Camera::default());
    let ui = extract_ui(&world, &fonts, VIEWPORT).unwrap();
    assert_eq!(ui.texts.len(), 1);
    let overlay = ui.texts[0].overlay;
    let mut plan = extract_world(&world, VIEWPORT).unwrap();
    append_ui_from(&mut plan, &ui, 1).unwrap();
    (overlay, plan.quads)
}

fn text_world(
    mode: impl FnOnce(ComponentHandle) -> CanvasMode,
    camera_settings: Camera,
) -> (World, FontBook, ObjectHandle) {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let font = fonts.register(ui_font::font()).unwrap();
    let camera = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(camera, ComponentDesc::Camera(camera_settings))
        .unwrap();
    let canvas = world.create_object(ObjectDesc::default()).unwrap();
    for desc in [
        ComponentDesc::RectTransform(RectTransform::default()),
        ComponentDesc::Canvas(Canvas {
            mode: mode(camera),
            ..Default::default()
        }),
        ComponentDesc::Text(TextRun {
            text: "AB".into(),
            ..TextRun::new(font)
        }),
    ] {
        world.add_component(canvas, desc).unwrap();
    }
    (world, fonts, canvas)
}

fn camera_canvas(camera: ComponentHandle) -> CanvasMode {
    CanvasMode::ScreenSpaceCamera {
        camera,
        orthographic_size: 3.,
        plane_distance: 10.,
    }
}

#[test]
fn disabled_canvas_camera_hides_text_without_refusing_extraction() {
    let (world, fonts, canvas) = text_world(
        camera_canvas,
        Camera {
            enabled: false,
            ..Camera::default()
        },
    );
    let ui =
        extract_ui(&world, &fonts, VIEWPORT).expect("hidden canvas must not refuse extraction");
    assert!(ui.layout.rect(canvas).is_none());
    assert!(ui.texts.is_empty());
    assert!(ui.graphics.is_empty());
    assert!(world.ui_extent(VIEWPORT.into(), canvas).unwrap().is_some());
}

#[test]
fn enabled_camera_on_another_display_keeps_canvas_text_at_world_points() {
    let (world, fonts, _) = text_world(
        camera_canvas,
        Camera {
            target_display: 1,
            ..Camera::default()
        },
    );
    let ui = extract_ui(&world, &fonts, VIEWPORT).unwrap();
    assert_eq!(ui.texts.len(), 1);
    assert!(!ui.texts[0].overlay);
    let mut plan = extract_world(&world, VIEWPORT).unwrap();
    assert!(plan.camera.is_none(), "no camera presents the main display");
    append_ui_from(&mut plan, &ui, 1).unwrap();
    assert!(!plan.quads.is_empty());
    assert!(plan.quads.iter().all(|quad| !quad.overlay));
}

#[test]
fn text_on_a_camera_canvas_is_drawn_where_overlay_text_is() {
    let (overlay_flag, overlay) = drawn(|_| CanvasMode::ScreenSpaceOverlay);
    let (camera_flag, camera) = drawn(camera_canvas);
    assert!(overlay_flag, "overlay text is in pixels in the UI plan");
    assert!(
        !camera_flag,
        "camera canvas text keeps its world points in the UI plan"
    );
    assert_eq!(camera.len(), overlay.len());
    assert!(!camera.is_empty());
    for (drawn, expected) in camera.iter().zip(&overlay) {
        assert!(drawn.overlay);
        for (a, e) in drawn.corners.iter().zip(expected.corners) {
            let close = a.iter().zip(e).all(|(a, e)| (a - e).abs() < 1e-3);
            assert!(close, "{a:?} against {e:?}");
        }
    }
}
