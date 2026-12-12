//! A repeated build replays the retained recipe of each unchanged record, camera pass and draw
//! instead of planning it again, and plans again only what a changed input reaches.

use worldrunner_render_program::ids::MaterialId;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::BuildMetrics;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;

use super::super::rig::Rig;
use super::{
    change_one_float, cold_uploads, noop, put_albedo, set_color_mask, two_passes, uploads,
    with_state_read,
};

/// Planning work of one build: records, camera passes and draws planned from their inputs.
#[derive(Debug, PartialEq, Eq)]
struct Rebuilt {
    records: usize,
    passes: usize,
    draws: usize,
}

fn rebuilt(rig: &mut Rig, frame: &OffscreenFrame) -> Rebuilt {
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    assert_eq!(operations.planned_draws(), 2);
    Rebuilt {
        records: metrics.records_rebuilt.get(),
        passes: metrics.camera_passes_rebuilt.get(),
        draws: metrics.draws_rebuilt.get(),
    }
}

/// Builds `frame` cold on this rig and returns its planning work, after checking that the
/// cold build plans every record, pass and draw so later expectations have a known baseline.
fn warmed(rig: &mut Rig, frame: &OffscreenFrame) {
    let cold = rebuilt(rig, frame);
    assert_eq!(
        cold,
        Rebuilt {
            records: frame.records.len(),
            passes: 2,
            draws: 2,
        }
    );
}

#[test]
fn an_unchanged_second_build_plans_no_record_pass_or_draw() {
    let mut rig = noop();
    let frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    let warm = rebuilt(&mut rig, &frame);
    assert_eq!(
        warm,
        Rebuilt {
            records: 0,
            passes: 0,
            draws: 0,
        }
    );
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_changed_material_value_plans_only_the_pass_and_draw_that_read_it() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    change_one_float(&mut frame);
    let warm = rebuilt(&mut rig, &frame);
    assert_eq!(
        warm,
        Rebuilt {
            records: 1,
            passes: 1,
            draws: 1,
        }
    );
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_replaced_texture_generation_plans_only_its_reader() {
    let mut rig = noop();
    let frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    put_albedo(&mut rig, 64);
    let warm = rebuilt(&mut rig, &frame);
    assert_eq!(
        warm,
        Rebuilt {
            records: 1,
            passes: 1,
            draws: 1,
        }
    );
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 64));
}

#[test]
fn a_resized_target_plans_only_the_record_that_writes_it() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    frame.render_textures[0].size = [12, 8];
    let warm = rebuilt(&mut rig, &frame);
    assert_eq!(
        warm,
        Rebuilt {
            records: 1,
            passes: 1,
            draws: 1,
        }
    );
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_moved_renderer_plans_only_its_own_draw() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    let moved = frame
        .renderers
        .values_mut()
        .find(|renderer| renderer.materials.first() == Some(&MaterialId(1)))
        .unwrap();
    moved
        .per_draw
        .values
        .set("_Place", PropertyValue::Vector([0.25, 1.0, 0.0, 0.0]));
    let warm = rebuilt(&mut rig, &frame);
    assert_eq!(
        warm,
        Rebuilt {
            records: 1,
            passes: 1,
            draws: 1,
        }
    );
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_ticking_global_clock_does_not_plan_any_record_again() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    std::sync::Arc::make_mut(&mut frame.globals)
        .values
        .values
        .set("_Time", PropertyValue::Vector([2.0; 4]));
    let warm = rebuilt(&mut rig, &frame);
    assert_eq!(
        warm,
        Rebuilt {
            records: 0,
            passes: 0,
            draws: 0,
        }
    );
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
}

#[test]
fn a_changed_global_render_state_value_plans_every_record_and_matches_a_cold_build() {
    let mut rig = noop();
    let mut frame = with_state_read(&mut rig);
    warmed(&mut rig, &frame);
    set_color_mask(&mut frame, 0.0);
    let warm = rebuilt(&mut rig, &frame);
    assert_eq!(
        warm,
        Rebuilt {
            records: 2,
            passes: 2,
            draws: 2,
        }
    );
    let mut cold = noop();
    with_state_read(&mut cold);
    assert_eq!(uploads(&mut rig, &frame), uploads(&mut cold, &frame));
}

#[test]
fn a_build_that_probes_the_target_plans_every_record_and_keeps_nothing_to_replay() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    warmed(&mut rig, &frame);
    frame.probe.targets.insert(super::TARGET);
    let probed = rebuilt(&mut rig, &frame);
    assert_eq!(probed.records, 1);
    assert_eq!(probed.draws, 1);
    frame.probe.targets.clear();
    let after = rebuilt(&mut rig, &frame);
    assert_eq!(after.records, 1);
}

#[test]
fn the_runtime_counts_the_recipes_replayed_and_rebuilt_of_each_build_it_uses() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    let counted = |rig: &mut Rig, frame: &OffscreenFrame| {
        let before = rig.runtime.stats();
        rebuilt(rig, frame);
        let after = rig.runtime.stats();
        (
            after.recipes_replayed - before.recipes_replayed,
            after.recipes_rebuilt - before.recipes_rebuilt,
            after.camera_passes_rebuilt - before.camera_passes_rebuilt,
        )
    };
    let records = u64::try_from(frame.records.len()).unwrap();
    assert_eq!(counted(&mut rig, &frame), (0, records, 2), "cold build");
    assert_eq!(
        counted(&mut rig, &frame),
        (records, 0, 0),
        "unchanged build"
    );
    change_one_float(&mut frame);
    assert_eq!(
        counted(&mut rig, &frame),
        (records - 1, 1, 1),
        "one changed material"
    );
}
