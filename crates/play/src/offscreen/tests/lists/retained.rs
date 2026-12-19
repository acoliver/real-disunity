//! Renderers that a script's drawing lists map are reused from one update to the next like the
//! ones the cameras map.

use glam::{Mat4, Vec3};
use worldrunner_world_simulation::graphics::GraphicsSnapshot;

use super::super::super::frame::{Adapted, FrameStorage, Report, Settings, adapt_retained};
use super::{FORWARD, draw, drawing, placed, scene, shaders, snapshot, with_modes, world};

const RENDERERS: u8 = 6;

/// Renderers on layers 0 and 1 drawn by a forward list under a cull that keeps every layer.
fn listed() -> GraphicsSnapshot {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for number in 0..RENDERERS {
        let at = Vec3::new(f32::from(number), 0.0, 0.0);
        placed(
            &mut world,
            (u64::from(number), number % 2, at),
            &[lit],
            None,
        );
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    snapshot(&mut world)
}

fn adapt_with(current: &GraphicsSnapshot, storage: &mut FrameStorage) -> Adapted {
    adapt_retained(
        current.into(),
        (&with_modes(current)).into(),
        &Settings::default(),
        (false, None),
        storage,
        None,
    )
}

/// Adapts `current` through `storage`, checks the frame against an adapt that keeps nothing from
/// an earlier update, and recycles the frame like the adapter does. Returns the report.
fn step(storage: &mut FrameStorage, current: &GraphicsSnapshot) -> Report {
    let fresh = adapt_with(current, &mut FrameStorage::uncached());
    let retained = adapt_with(current, storage);
    assert_eq!(retained.frame, fresh.frame);
    assert_eq!(retained.report.lists.drawn, fresh.report.lists.drawn);
    assert_eq!(retained.frame.renderers.len(), usize::from(RENDERERS));
    storage.recycle(retained.frame, retained.placements);
    retained.report
}

#[test]
fn listed_renderers_are_mapped_from_scratch_once_and_reused_after() {
    let current = listed();
    let mut storage = FrameStorage::default();
    let first = step(&mut storage, &current);
    assert_eq!(first.renderer_remaps, usize::from(RENDERERS));
    let second = step(&mut storage, &current);
    assert_eq!(second.renderer_remaps, 0);
    assert_eq!(second.per_draw_builds, 0);
}

#[test]
fn a_moved_listed_renderer_is_not_mapped_from_scratch() {
    let current = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut moved = current.clone();
    moved.renderers.make_mut()[3].local_to_world[13] = 5.0;
    let after = step(&mut storage, &moved);
    assert_eq!(after.renderer_remaps, 0);
    assert_eq!(after.per_draw_builds, 1);
}

#[test]
fn a_listed_renderer_that_changes_is_mapped_again_alone() {
    let current = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    changed.renderers.make_mut()[2].render_queue = Some(2100);
    let after = step(&mut storage, &changed);
    assert_eq!(after.renderer_remaps, 1);
}
