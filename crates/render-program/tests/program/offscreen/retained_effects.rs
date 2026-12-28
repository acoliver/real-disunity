//! A list whose stamp matches can still be refused when its effects on the build cannot be applied
//! again. The build counts each such refusal under the check that failed, so that a measurement of
//! a game shows which input moved.

use std::sync::Arc;

use worldrunner_render_post::contracts::{AllocationKey, BufferUseKind, TypedWork};
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;
use worldrunner_render_program::unity::offscreen::{
    BuildMetrics, ConstantsUse, OffscreenOperations, ReplayMetrics,
};

use super::super::cold_equivalence_cases::{Operation, signature_of};
use super::{
    OTHER, PassSelector, PropertyLayer, Record, Rig, TARGET, VIEW_TINT, alpha, build_inspecting,
    cleared, item, list, lists_frame, noop, records, uploads, warmed, whole,
};

fn replay_of(rig: &mut Rig, frame: &OffscreenFrame) -> ReplayMetrics {
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    drop(operations);
    metrics.replay.get()
}

#[test]
fn lists_after_a_list_planned_again_with_more_constants_are_refused_by_the_constants_plan() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    let mut changed = records(&frame, 15.0, VIEW_TINT);
    let Record::Draws(first) = &changed[1] else {
        unreachable!("the second record is the first list");
    };
    let mut grown = (**first).clone();
    grown.draws.push(item(3, alpha()));
    changed[1] = Record::Draws(Arc::new(grown));
    frame.records = changed;
    let counts = replay_of(&mut rig, &frame);
    assert_eq!(
        counts,
        ReplayMetrics {
            eligible: 3,
            stamp_list: 1,
            stamp_list_shape: 1,
            effects: 2,
            effects_constants: 2,
            global_diffs: 1,
            ..ReplayMetrics::default()
        }
    );
}

#[test]
fn lists_after_a_build_that_failed_find_other_allocations_and_are_refused_by_their_imports() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    // A build that fails before it finishes takes the allocation identities of the build before
    // and hands none on, so the next build imports the same textures under new identities.
    let mut broken = frame.clone();
    broken.records = records(&frame, 15.0, VIEW_TINT);
    broken.records.push(Record::GenerateMips {
        texture: TextureId(999),
    });
    let metrics = BuildMetrics::default();
    let refused = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, &broken, Some(&metrics));
    assert!(refused.is_err());
    drop(refused);
    frame.records = records(&frame, 15.0, VIEW_TINT);
    let counts = replay_of(&mut rig, &frame);
    assert_eq!(
        counts,
        ReplayMetrics {
            eligible: 3,
            effects: 3,
            effects_imports: 3,
            global_diffs: 2,
            ..ReplayMetrics::default()
        }
    );
}

#[test]
fn lists_after_a_list_that_wrote_another_target_are_refused_by_the_tracker() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    let mut changed = records(&frame, 15.0, VIEW_TINT);
    let Record::Draws(first) = &changed[1] else {
        unreachable!("the second record is the first list");
    };
    // The first list wrote TARGET before the last list did, and the second list wrote OTHER first.
    // Written to OTHER, the first list leaves the last list a TARGET not yet written and the second
    // list an OTHER already written, neither of which they found when they were planned.
    let mut moved = (**first).clone();
    moved.target = whole(OTHER);
    changed[1] = Record::Draws(Arc::new(moved));
    frame.records = changed;
    let counts = replay_of(&mut rig, &frame);
    assert_eq!(
        counts,
        ReplayMetrics {
            eligible: 3,
            stamp_list: 1,
            stamp_list_shape: 1,
            effects: 2,
            effects_tracker: 2,
            global_diffs: 1,
            ..ReplayMetrics::default()
        }
    );
    let mut cold = noop();
    lists_frame(&mut cold);
    assert_eq!(uploads(&mut rig, &frame), uploads(&mut cold, &frame));
}

/// What one build planned, replayed or not.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    operations: Vec<Operation>,
    constants: ConstantsUse,
    draws: usize,
    texture_lookups: Vec<String>,
}

/// The vertex buffers each draw pass reads. An authored clear is a pass without draws, so it is left out.
fn vertex_buffers(operations: &OffscreenOperations) -> Vec<Vec<AllocationKey>> {
    operations
        .operations()
        .iter()
        .filter(|operation| matches!(&operation.work, TypedWork::Draws { draws, .. } if !draws.is_empty()))
        .map(|operation| {
            operation
                .buffers
                .iter()
                .filter(|usage| usage.kind == BufferUseKind::Vertex)
                .map(|usage| usage.view.allocation())
                .collect()
        })
        .collect()
}

/// A rig whose targets an earlier build cleared, and a frame of two lists that draw renderer 2
/// alike, so that the second list reads the constants and the vertex buffer of the first.
fn alike() -> (Rig, OffscreenFrame) {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(Vec::new());
    rig.build(&frame).unwrap();
    let view = Arc::new(PropertyLayer::default());
    let draw = |target| list(target, &view, vec![item(2, PassSelector::Index(1))]);
    frame.records = cleared(vec![draw(TARGET), draw(OTHER)]);
    (rig, frame)
}

/// Builds the frame, which must plan and replay these numbers of lists.
fn plan(rig: &mut Rig, frame: &OffscreenFrame, lists: (u64, u64)) -> Plan {
    let mut seen = None;
    let outcome = build_inspecting(rig, frame, |operations| {
        let vertices = vertex_buffers(operations);
        assert_eq!(vertices.len(), 2);
        assert!(vertices[0].iter().any(|key| vertices[1].contains(key)));
        seen = Some(Plan {
            operations: signature_of(operations),
            constants: operations.constants_use(),
            draws: operations.planned_draws(),
            texture_lookups: operations.looked_up_textures().iter().cloned().collect(),
        });
    });
    assert_eq!((outcome.built, outcome.replayed), lists, "{outcome:?}");
    seen.unwrap()
}

#[test]
fn replayed_list_effects_match_cold_operations_and_reported_counts() {
    let (mut rig, frame) = alike();
    plan(&mut rig, &frame, (2, 0));
    let replayed = plan(&mut rig, &frame, (0, 2));
    let (mut cold, cold_frame) = alike();
    assert_eq!(replayed, plan(&mut cold, &cold_frame, (2, 0)));
    assert!(replayed.constants.shared > 0, "{:?}", replayed.constants);
    assert!(!replayed.texture_lookups.is_empty());
    assert_eq!(replayed.draws, 2);
}
