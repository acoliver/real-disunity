//! Renderers that a script's drawing lists map are reused from one update to the next like the
//! ones the cameras map.

use glam::{Mat4, Vec3};
use worldrunner_world_simulation::graphics::GraphicsSnapshot;

use super::super::super::frame::{Adapted, FrameStorage, Report, Settings, adapt_retained};
use super::{FORWARD, draw, drawing, placed, scene, shaders, snapshot, with_modes, world};

const RENDERERS: u8 = 6;

fn bump_renderer_revision(snapshot: &mut GraphicsSnapshot, index: usize) {
    let revisions = snapshot.renderer_revisions.make_mut();
    revisions[index] = revisions[index].saturating_add(1);
    let content_revisions = snapshot.renderer_content_revisions.make_mut();
    content_revisions[index] = content_revisions[index].saturating_add(1);
}

/// Renderers on layers 0 and 1 drawn by a forward list under a cull that keeps every layer.
fn listed() -> GraphicsSnapshot {
    listed_of(RENDERERS)
}

/// The same scene with only the first `count` renderers.
fn listed_of(count: u8) -> GraphicsSnapshot {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for number in 0..count {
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
    step_of(storage, current, usize::from(RENDERERS))
}

/// [`step`] for a scene that draws `renderers` renderers.
fn step_of(storage: &mut FrameStorage, current: &GraphicsSnapshot, renderers: usize) -> Report {
    let fresh = adapt_with(current, &mut FrameStorage::uncached());
    let retained = adapt_with(current, storage);
    assert_eq!(
        crate::offscreen::frame::canonical(&retained.frame),
        crate::offscreen::frame::canonical(&fresh.frame)
    );
    assert_eq!(retained.report.lists.drawn, fresh.report.lists.drawn);
    assert_eq!(retained.frame.renderers.len(), renderers);
    storage.recycle(retained.frame, retained.placements);
    let report = retained.report;
    let by_reason = report.remap_new
        + report.remap_view
        + report.remap_mesh
        + report.remap_slots
        + report.remap_readings;
    assert_eq!(by_reason, report.renderer_remaps, "remaps split by reason");
    assert_eq!(report.renderers_reused + report.renderer_remaps, renderers);
    report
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
    moved.renderer_revisions.make_mut()[3] += 1;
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
    bump_renderer_revision(&mut changed, 2);
    let after = step(&mut storage, &changed);
    assert_eq!(after.renderer_remaps, 1);
}

#[test]
fn an_unchanged_scene_reuses_every_renderer_and_keeps_the_cache() {
    let current = listed();
    let mut storage = FrameStorage::default();
    let first = step(&mut storage, &current);
    assert_eq!(first.renderers_reused, 0);
    assert_eq!(first.remap_new, usize::from(RENDERERS));
    assert_eq!(
        first.renderer_cache_dropped, 0,
        "nothing was cached to drop"
    );
    assert_eq!(
        (first.renderer_cache_prev, first.renderer_cache_now),
        (0, usize::from(RENDERERS))
    );
    let second = step(&mut storage, &current);
    assert_eq!(second.renderers_reused, usize::from(RENDERERS));
    assert_eq!(second.renderer_remaps, 0);
    assert_eq!(second.renderer_cache_dropped, 0);
    assert_eq!(
        (second.renderer_cache_prev, second.renderer_cache_now),
        (usize::from(RENDERERS), usize::from(RENDERERS))
    );
}

#[test]
fn removing_a_renderer_drops_the_cache_and_reports_both_counts() {
    let mut storage = FrameStorage::default();
    step(&mut storage, &listed());
    let after = step_of(
        &mut storage,
        &listed_of(RENDERERS - 1),
        usize::from(RENDERERS - 1),
    );
    assert_eq!(after.renderer_cache_dropped, 1);
    assert_eq!(after.renderer_cache_prev, usize::from(RENDERERS));
    assert_eq!(after.renderer_cache_now, usize::from(RENDERERS - 1));
    assert_eq!(after.renderers_reused, 0);
    assert_eq!(after.remap_new, usize::from(RENDERERS - 1));
}

#[test]
fn a_changed_view_is_reported_as_the_reason_for_its_remap() {
    let current = listed();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    changed.renderers.make_mut()[2].render_queue = Some(2100);
    bump_renderer_revision(&mut changed, 2);
    let after = step(&mut storage, &changed);
    assert_eq!(after.remap_view, 1);
    assert_eq!(after.renderer_remaps, 1);
    assert_eq!(after.renderers_reused, usize::from(RENDERERS) - 1);
    assert_eq!(after.renderer_cache_dropped, 0);
}
