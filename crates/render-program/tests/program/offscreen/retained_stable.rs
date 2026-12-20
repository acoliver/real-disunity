//! A list whose stamp matches replays its constants whatever the lists before it did to the
//! constants plan. A list planned again with fewer constants leaves the lists after it where
//! they were, and one planned again with more moves them once, after which they replay.

use std::sync::Arc;

use worldrunner_render_program::unity::offscreen::ReplayMetrics;

use super::{
    BuildMetrics, ListDraw, MaterialId, OffscreenFrame, Record, Rig, VIEW_TINT, alpha, cleared,
    image, item, layer, lists_frame, noop, records, uploads,
};

/// The frame's records with `count` draws in the first list, each with a place of its own so that
/// each packs constants of its own.
fn first_list_of(frame: &OffscreenFrame, count: u16) -> Vec<Record> {
    let mut records = records(frame, 15.0, VIEW_TINT);
    let Record::Draws(first) = &records[1] else {
        unreachable!("the second record is the first list");
    };
    let mut crowd = (**first).clone();
    crowd.draws = (0..count)
        .map(|at| ListDraw {
            per_draw: layer(&[("_Place", [0.25, 1.0, f32::from(at) * 0.01, 0.0])]).into(),
            ..item(1, alpha())
        })
        .collect();
    records[1] = Record::Draws(Arc::new(crowd));
    records
}

/// The lists one build replayed and planned, and what refused the lists whose stamps matched.
fn counted(rig: &mut Rig, frame: &OffscreenFrame) -> (u64, u64, ReplayMetrics) {
    let before = rig.runtime.stats();
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    drop(operations);
    let after = rig.runtime.stats();
    (
        after.lists_replayed - before.lists_replayed,
        after.lists_built - before.lists_built,
        metrics.replay.get(),
    )
}

fn total(uploads: &[Vec<u8>]) -> usize {
    uploads.iter().map(Vec::len).sum()
}

/// Warms a rig with the first list at `warm` draws and builds the frame with it at `now` draws.
fn shrunk(warm: u16, now: u16) -> (Rig, OffscreenFrame, (u64, u64, ReplayMetrics)) {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    frame.records = first_list_of(&frame, warm);
    let cold = counted(&mut rig, &frame);
    assert_eq!((cold.0, cold.1), (0, 3), "{cold:?}");
    frame.records = first_list_of(&frame, now);
    let counts = counted(&mut rig, &frame);
    (rig, frame, counts)
}

#[test]
fn lists_after_a_list_planned_again_with_fewer_constants_replay() {
    let (_, _, (replayed, built, metrics)) = shrunk(4, 2);
    assert_eq!((replayed, built), (2, 1), "{metrics:?}");
    assert_eq!(metrics.effects_constants, 0, "{metrics:?}");
    assert_eq!(metrics.effects, 0, "{metrics:?}");
}

#[test]
fn lists_after_a_list_planned_again_with_one_block_fewer_replay() {
    let (_, _, (replayed, built, metrics)) = shrunk(3, 2);
    assert_eq!((replayed, built), (2, 1), "{metrics:?}");
    assert_eq!(metrics.effects_constants, 0, "{metrics:?}");
}

#[test]
fn the_build_after_a_shrunk_one_replays_every_list_and_holds_no_more_constants() {
    let (mut rig, frame, _) = shrunk(4, 2);
    let (replayed, built, metrics) = counted(&mut rig, &frame);
    assert_eq!((replayed, built), (3, 0), "{metrics:?}");
    assert_eq!(metrics.effects_constants, 0, "{metrics:?}");
    let mut wide = noop();
    let mut first = lists_frame(&mut wide);
    first.records = first_list_of(&first, 4);
    assert!(total(&uploads(&mut rig, &frame)) <= total(&uploads(&mut wide, &first)));
}

#[test]
fn lists_after_a_list_planned_again_with_more_constants_move_once_and_then_replay() {
    let (mut rig, mut frame, _) = shrunk(2, 2);
    frame.records = first_list_of(&frame, 4);
    let (replayed, built, metrics) = counted(&mut rig, &frame);
    assert_eq!((replayed, built), (0, 3), "{metrics:?}");
    assert_eq!(metrics.effects_constants, 2, "{metrics:?}");
    let (replayed, built, metrics) = counted(&mut rig, &frame);
    assert_eq!((replayed, built), (3, 0), "{metrics:?}");
}

#[test]
fn a_first_list_that_alternates_in_size_never_grows_the_constants() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    frame.records = first_list_of(&frame, 4);
    let widest = total(&uploads(&mut rig, &frame));
    for cycle in 0..6 {
        frame.records = first_list_of(&frame, 2);
        let (replayed, built, metrics) = counted(&mut rig, &frame);
        assert_eq!((replayed, built), (2, 1), "cycle {cycle}: {metrics:?}");
        assert!(total(&uploads(&mut rig, &frame)) <= widest, "cycle {cycle}");
        frame.records = first_list_of(&frame, 4);
        let (replayed, built, metrics) = counted(&mut rig, &frame);
        assert_eq!(replayed + built, 3, "cycle {cycle}: {metrics:?}");
        assert!(total(&uploads(&mut rig, &frame)) <= widest, "cycle {cycle}");
    }
}

#[test]
fn a_list_that_shared_a_slice_of_a_list_planned_again_draws_what_a_cold_build_draws() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    // Materials 1 and 3 pack equal bytes, so the third list takes the slice the first placed.
    let tint = frame.materials[&MaterialId(1)].properties.values.clone();
    frame
        .materials
        .get_mut(&MaterialId(3))
        .unwrap()
        .properties
        .values = tint;
    for (warm, now) in [(2, 4), (4, 2), (2, 1), (1, 3)] {
        frame.records = cleared(first_list_of(&frame, warm));
        image(&mut rig, &frame);
        frame.records = cleared(first_list_of(&frame, now));
        let drawn = image(&mut rig, &frame);
        assert!(drawn[0].iter().any(|byte| *byte != 0), "something is drawn");
        let mut cold = Rig::new();
        let mut fresh = lists_frame(&mut cold);
        fresh.materials = frame.materials.clone();
        fresh.records = frame.records.clone();
        assert_eq!(drawn, image(&mut cold, &fresh), "{warm} then {now} draws");
    }
}

#[test]
fn lists_replayed_after_a_shrunk_list_draw_what_a_cold_build_draws() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(first_list_of(&frame, 4));
    image(&mut rig, &frame);
    frame.records = cleared(first_list_of(&frame, 2));
    let before = rig.runtime.stats();
    let drawn = image(&mut rig, &frame);
    let after = rig.runtime.stats();
    assert_eq!(
        (
            after.lists_replayed - before.lists_replayed,
            after.lists_built - before.lists_built
        ),
        (2, 1)
    );
    assert!(drawn[0].iter().any(|byte| *byte != 0), "something is drawn");
    let mut cold = Rig::new();
    lists_frame(&mut cold);
    assert_eq!(drawn, image(&mut cold, &frame));
}
