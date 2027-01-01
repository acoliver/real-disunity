use super::{
    Measured, OffscreenFrame, Record, Rig, TypedWork, build_inspecting, lists_frame, measured,
    noop, put_albedo, set_separate_mesh_with_new_layout, warmed,
};
use std::sync::Arc;

fn check_positions(rig: &mut Rig, frame: &OffscreenFrame, expected: [u32; 3]) {
    let outcome = build_inspecting(rig, frame, |operations| {
        let mut positions = Vec::new();
        for op in operations.operations() {
            if let TypedWork::Draws { pass, .. } = &op.work {
                assert_eq!(op.id, pass.id);
                positions.push(op.id.occurrence);
            }
        }
        assert_eq!(positions, expected);
    });
    assert_eq!((outcome.replayed, outcome.planned_draws), (3, 0));
}

#[test]
fn repeated_shifts_use_current_operation_and_pass_indices() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    frame.records.insert(0, frame.records[0].clone());
    check_positions(&mut rig, &frame, [2, 4, 5]);
    check_positions(&mut rig, &frame, [2, 4, 5]);
    frame.records.remove(0);
    check_positions(&mut rig, &frame, [1, 3, 4]);
}

fn duplicate_second_list(frame: &mut OffscreenFrame) {
    let Record::Draws(list) = &mut frame.records[3] else {
        unreachable!()
    };
    let list = Arc::make_mut(list);
    list.draws.push(list.draws[0].clone());
}

fn shifted_change(edit: impl Fn(&mut Rig, &mut OffscreenFrame)) {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    duplicate_second_list(&mut frame);
    let initial = measured(&mut rig, &frame);
    assert_eq!((initial.outcome.built, initial.outcome.replayed), (3, 0));
    assert_eq!(initial.outcome.planned_draws, 4);
    assert_eq!(initial.lists.len(), 3);
    frame.records.insert(0, frame.records[0].clone());
    edit(&mut rig, &mut frame);
    let Measured {
        outcome,
        uploads,
        lists,
        ..
    } = measured(&mut rig, &frame);
    assert_eq!(
        (outcome.built, outcome.replayed, outcome.planned_draws),
        (1, 2, 2)
    );
    assert_eq!(outcome.draws, 2);
    assert_eq!(
        lists.iter().map(|list| list.drawn).collect::<Vec<_>>(),
        [1, 2, 1]
    );
    let mut cold = noop();
    let mut fresh = lists_frame(&mut cold);
    duplicate_second_list(&mut fresh);
    fresh.records.insert(0, fresh.records[0].clone());
    edit(&mut cold, &mut fresh);
    let expected = measured(&mut cold, &fresh);
    assert_eq!(uploads, expected.uploads);
    assert_eq!(lists, expected.lists);
    check_positions(&mut rig, &frame, [2, 4, 5]);
}

#[test]
fn shifted_list_with_changed_front_face_rebuilds_alone() {
    shifted_change(|_, frame| {
        let Record::Draws(list) = &mut frame.records[4] else {
            unreachable!()
        };
        Arc::make_mut(list).front_face = wgpu::FrontFace::Ccw;
    });
}

#[test]
fn changing_mesh_layout_under_the_same_id_invalidates_a_shifted_list() {
    shifted_change(|rig, _| set_separate_mesh_with_new_layout(rig, 0.25));
}

#[test]
fn replacing_pixels_under_the_same_id_invalidates_a_shifted_list() {
    shifted_change(|rig, _| put_albedo(rig, 64));
}
