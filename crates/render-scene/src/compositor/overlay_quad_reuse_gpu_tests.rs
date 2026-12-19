//! A new overlay carries over each quad group the previous overlay drew unchanged, and the
//! frame it draws is the same as when every group is packed afresh.
use super::overlay_stream_gpu_tests::Fixture;
use crate::dynamic::count_quad_packs;
use worldrunner_world_simulation::ui::UiRect;

const RED: [f32; 4] = [1., 0., 0., 1.];
const GREEN: [f32; 4] = [0., 1., 0., 1.];
const BLUE: [f32; 4] = [0., 0., 1., 1.];

/// Three solid rectangles of different geometry, so each is its own quad group.
fn rectangles(fixture: &Fixture, middle: UiRect) -> std::sync::Arc<crate::simulation::UiOverlay> {
    fixture.overlay(|list| {
        list.solid_rect(UiRect::new(0., 0., 3., 3.), RED).unwrap();
        list.solid_rect(middle, GREEN).unwrap();
        list.solid_rect(UiRect::new(6., 6., 4., 4.), BLUE).unwrap();
    })
}

const MIDDLE: UiRect = UiRect {
    origin: glam::Vec2::new(3., 3.),
    size: glam::Vec2::new(2., 2.),
};

/// Installs `first`, then `second`; returns the groups packed by the second installation and
/// the pixels it draws.
fn second(
    fixture: &Fixture,
    first: &std::sync::Arc<crate::simulation::UiOverlay>,
    second: &std::sync::Arc<crate::simulation::UiOverlay>,
) -> (usize, Vec<u8>) {
    let mut scene = fixture.scene(None);
    fixture.install(&mut scene, first).unwrap();
    let packs = count_quad_packs(|| fixture.install(&mut scene, second).unwrap());
    (packs, fixture.pixels(&scene))
}

#[test]
fn an_unchanged_overlay_packs_no_group_and_draws_the_same_pixels() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    let mut scene = fixture.scene(None);
    fixture
        .install(&mut scene, &rectangles(&fixture, MIDDLE))
        .unwrap();
    let drawn = fixture.pixels(&scene);
    let (packs, again) = second(
        &fixture,
        &rectangles(&fixture, MIDDLE),
        &rectangles(&fixture, MIDDLE),
    );
    assert_eq!(packs, 0);
    assert_eq!(again, drawn);
}

#[test]
fn moving_one_rectangle_packs_only_its_group() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    let moved = UiRect::new(4., 3., 2., 2.);
    let (packs, pixels) = second(
        &fixture,
        &rectangles(&fixture, MIDDLE),
        &rectangles(&fixture, moved),
    );
    assert_eq!(packs, 1);
    let mut fresh = fixture.scene(None);
    fixture
        .install(&mut fresh, &rectangles(&fixture, moved))
        .unwrap();
    assert_eq!(pixels, fixture.pixels(&fresh));
}
