//! A placed draw list reaches the compositor at the placed pixels. Requires a GPU.
use super::*;
use glam::{UVec2, Vec2};
use worldrunner_world_simulation::ui::*;

fn publish(run: &mut WindowlessRetained<'_>, presentation: &UiPresentation) {
    run.host_mut()
        .apply(RetainedUpdate::Ui(std::sync::Arc::new(
            UiOverlay::from_presentation(
                presentation,
                &BTreeMap::new(),
                &worldrunner_world_simulation::ui::presentation::UiLayers::default(),
            )
            .unwrap(),
        )))
        .unwrap();
}

#[test]
fn placement_translates_and_scales_the_drawn_pixels() {
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let mut l = UiDrawList::new(
        UVec2::splat(64),
        &fonts,
        UiOrder::default(),
        UiDrawLimits::default(),
    )
    .unwrap();
    l.push_placement(UiPlacement::Affine {
        scale: Vec2::splat(2.),
        offset: Vec2::new(4., 4.),
    })
    .unwrap();
    // Top-left rectangle (8, 8, 8, 8) lands at (20, 20, 16, 16).
    l.solid_rect(UiRect::new(8., 8., 8., 8.), [0., 1., 0., 1.])
        .unwrap();
    l.push_placement(UiPlacement::Hidden).unwrap();
    l.solid_rect(UiRect::new(0., 0., 64., 8.), [1., 1., 0., 1.])
        .unwrap();
    l.pop_modifier().unwrap();
    l.pop_modifier().unwrap();
    l.solid_rect(UiRect::new(2., 2., 4., 4.), [1., 0., 0., 1.])
        .unwrap();
    let placed = l.finish().unwrap();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = overlay_host().windowless(&mut driver, None).unwrap();
    let baseline = capture(&mut run, &events).1;
    publish(&mut run, &placed);
    let image = capture(&mut run, &events).1;
    // `pixel` counts rows from the bottom, like the draw corners.
    for (x, y) in [(20, 28), (35, 28), (20, 43), (35, 43), (28, 36)] {
        assert_eq!(pixel(&image, x, y), [0, 255, 0, 255], "inside {x},{y}");
    }
    for (x, y) in [(19, 36), (36, 36), (28, 27), (28, 44), (12, 52), (30, 62)] {
        assert_eq!(
            pixel(&image, x, y),
            pixel(&baseline, x, y),
            "outside {x},{y}"
        );
    }
    assert_eq!(pixel(&image, 3, 60), [255, 0, 0, 255], "unplaced sibling");
    run.shutdown().unwrap();
}
