//! Camera render records keep no retained layer of their own. Every build walks the frame's
//! renderers, plans each draw from its inputs and packs its constants, and a repeated build reuses
//! each selection by comparing its reads. A whole draw list replays only when its record is a
//! list, which the list-reuse tests cover; a camera record outside every list plans normally.

use worldrunner_render_program::ids::MaterialId;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::BuildMetrics;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;

use super::super::rig::Rig;
use super::{
    change_one_float, cold_uploads, noop, put_albedo, set_color_mask, two_passes, uploads,
    with_state_read,
};

/// What one build planned or reused, from the runtime's selection counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Work {
    planned: u64,
    reused: u64,
}

/// Builds `frame` and counts what it planned or reused. Every build visits every camera draw and
/// every record, because nothing of a camera record is replayed.
fn work(rig: &mut Rig, frame: &OffscreenFrame) -> Work {
    let before = rig.runtime.stats();
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    assert_eq!(operations.planned_draws(), 2);
    assert_eq!(
        metrics.draws_planned.get(),
        2,
        "every camera draw is planned"
    );
    assert_eq!(metrics.records_planned.get(), frame.records.len());
    assert_eq!(metrics.records_reused.get(), 0);
    drop(operations);
    let after = rig.runtime.stats();
    Work {
        planned: after.plans_selected - before.plans_selected,
        reused: after.plans_reused - before.plans_reused,
    }
}

/// Both draws of both camera records are selected anew, as a cold build selects them.
fn all_planned(work: Work) {
    assert_eq!(
        work,
        Work {
            planned: 2,
            reused: 0
        }
    );
}

/// One of the two draws is selected anew and the other's selection is reused.
fn one_replanned(work: Work) {
    assert_eq!(
        work,
        Work {
            planned: 1,
            reused: 1
        }
    );
}

/// Nothing is selected anew; each draw's selection is reused without selecting again.
fn all_reused(work: Work) {
    assert_eq!(
        work,
        Work {
            planned: 0,
            reused: 2
        }
    );
}

/// Builds `frame` cold on this rig, after checking a cold build plans both draws.
fn warmed(rig: &mut Rig, frame: &OffscreenFrame) {
    all_planned(work(rig, frame));
}

#[test]
fn an_unchanged_second_build_selects_each_camera_draw_without_selecting_again() {
    let mut rig = noop();
    let frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    all_reused(work(&mut rig, &frame));
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_changed_material_value_repacks_its_block_and_selects_no_camera_draw_again() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    change_one_float(&mut frame);
    all_reused(work(&mut rig, &frame));
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_replaced_texture_generation_selects_only_its_camera_reader() {
    let mut rig = noop();
    let frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    put_albedo(&mut rig, 64);
    one_replanned(work(&mut rig, &frame));
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 64));
}

#[test]
fn a_resized_target_selects_every_camera_draw_of_that_record_anew() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    frame.render_textures[0].size = [12, 8];
    // The resized record's draw reads the target's size, so its selection reselects while the
    // other record's draw, which does not read it, is reused.
    one_replanned(work(&mut rig, &frame));
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_moved_renderer_selects_no_camera_draw_again_and_packs_its_place() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    let moved = frame
        .renderers
        .values_mut()
        .find(|renderer| renderer.materials.first() == Some(&MaterialId(1)))
        .unwrap();
    std::sync::Arc::make_mut(&mut moved.per_draw)
        .values
        .set("_Place", PropertyValue::Vector([0.25, 1.0, 0.0, 0.0]));
    all_reused(work(&mut rig, &frame));
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_ticking_global_clock_selects_no_camera_draw_again() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    std::sync::Arc::make_mut(&mut frame.globals)
        .values
        .values
        .set("_Time", PropertyValue::Vector([2.0; 4]));
    all_reused(work(&mut rig, &frame));
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_changed_global_render_state_value_selects_only_the_camera_draw_that_reads_it() {
    let mut rig = noop();
    let mut frame = with_state_read(&mut rig);
    warmed(&mut rig, &frame);
    set_color_mask(&mut frame, 0.0);
    one_replanned(work(&mut rig, &frame));
    let mut cold = noop();
    with_state_read(&mut cold);
    assert_eq!(uploads(&mut rig, &frame), uploads(&mut cold, &frame));
}

#[test]
fn a_probed_camera_builds_what_a_cold_build_builds_and_a_later_build_is_unaffected() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    frame.probe.targets.insert(super::TARGET);
    all_reused(work(&mut rig, &frame));
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
    frame.probe.targets.clear();
    all_reused(work(&mut rig, &frame));
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}
