//! A batch can span several draws, but its list still occupies one record slot.

use std::sync::Arc;

use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::OffscreenError;
use worldrunner_render_program::unity::offscreen::frame::{
    DotsBatch, Instances, OffscreenFrame, Record,
};

use super::super::super::dots_instances::{dots_frame, dots_item, dots_shader, instance_data};
use super::{Measured, Rig, measured, noop};

fn batches(rig: &mut Rig) -> OffscreenFrame {
    let data = instance_data(rig, &[0, 1, 2, 3], 4, 0);
    let first = dots_item(&data, vec![0, 1, 2]);
    let mut frame = dots_frame(rig, dots_shader(2, true), 4, vec![first]);
    let Record::Draws(list) = &frame.records[1] else {
        unreachable!()
    };
    let mut second = (**list).clone();
    second.draws = vec![dots_item(&data, vec![3, 2])];
    frame.records.push(Record::Draws(Arc::new(second)));
    frame
}

fn last(frame: &mut OffscreenFrame) -> &mut DotsBatch {
    let Record::Draws(list) = &mut frame.records[2] else {
        unreachable!()
    };
    let Instances::Dots(batch) = &mut Arc::make_mut(list).draws[0].instances else {
        unreachable!()
    };
    batch
}

fn check(rig: &mut Rig, frame: &OffscreenFrame, expected: (u64, u64, u64)) -> Measured {
    let result = measured(rig, frame);
    let counts = &result.outcome;
    assert_eq!(
        (counts.built, counts.replayed, counts.draws),
        expected,
        "{counts:?}"
    );
    result
}

fn set_unread_global(frame: &mut OffscreenFrame) {
    Arc::make_mut(&mut frame.globals)
        .values
        .values
        .set("_Unread", PropertyValue::Float(2.0));
}

#[test]
fn an_unread_frame_global_keeps_complete_dots_lists_replayable() {
    let mut rig = noop();
    let mut frame = batches(&mut rig);
    let cold = check(&mut rig, &frame, (2, 0, 0));
    assert_eq!((cold.lists[0].drawn, cold.lists[1].drawn), (2, 1));

    set_unread_global(&mut frame);
    let replay = check(&mut rig, &frame, (0, 2, 3));
    assert_eq!(replay.outcome.planned_draws, 0);
    assert_eq!(replay.lists, cold.lists);

    let mut fresh = noop();
    let mut changed = batches(&mut fresh);
    set_unread_global(&mut changed);
    assert_eq!(replay.uploads, measured(&mut fresh, &changed).uploads);
}

#[test]
fn a_dots_visibility_edit_rebuilds_its_list_with_an_unread_frame_global_change() {
    let mut rig = noop();
    let mut frame = batches(&mut rig);
    let cold = check(&mut rig, &frame, (2, 0, 0));

    set_unread_global(&mut frame);
    last(&mut frame).visible.reverse();
    let edited = check(&mut rig, &frame, (1, 1, 2));
    assert_eq!(edited.outcome.planned_draws, 1);
    assert_ne!(edited.uploads, cold.uploads);

    let mut fresh = noop();
    let mut changed = batches(&mut fresh);
    set_unread_global(&mut changed);
    last(&mut changed).visible.reverse();
    let fresh = measured(&mut fresh, &changed);
    assert_eq!(edited.uploads, fresh.uploads);
    assert_eq!(edited.lists, fresh.lists);
}

#[test]
fn a_chunked_dots_list_with_a_silent_skip_requires_equal_globals() {
    let mut rig = noop();
    let mut frame = batches(&mut rig);
    let Record::Draws(list) = &mut frame.records[1] else {
        unreachable!()
    };
    let draws = &mut Arc::make_mut(list).draws;
    let mut skipped = draws[0].clone();
    skipped.instances = Instances::Count(0);
    draws.push(skipped);
    assert_eq!(draws.len(), 2);

    let cold = check(&mut rig, &frame, (2, 0, 0));
    assert_eq!((cold.lists[0].drawn, cold.lists[0].left_out()), (2, 0));
    assert_eq!(check(&mut rig, &frame, (0, 2, 3)).lists, cold.lists);

    set_unread_global(&mut frame);
    let rebuilt = check(&mut rig, &frame, (1, 1, 1));
    assert_eq!(rebuilt.outcome.planned_draws, 2);
    assert_eq!(rebuilt.lists, cold.lists);
    assert_eq!(rebuilt.uploads, cold.uploads);
}

#[test]
fn a_visibility_edit_rebuilds_only_its_list_beside_a_chunked_batch() {
    let mut rig = noop();
    let mut frame = batches(&mut rig);
    let cold = check(&mut rig, &frame, (2, 0, 0));
    assert_eq!(cold.outcome.planned_draws, 3);
    let warm = check(&mut rig, &frame, (0, 2, 3));
    assert_eq!(warm.outcome.planned_draws, 0);
    assert_eq!(warm.uploads, cold.uploads);
    last(&mut frame).visible.reverse();
    let edited = check(&mut rig, &frame, (1, 1, 2));
    assert_eq!(edited.outcome.planned_draws, 1);
    assert_ne!(edited.uploads, cold.uploads);
    let mut fresh = noop();
    let mut changed = batches(&mut fresh);
    last(&mut changed).visible.reverse();
    assert_eq!(edited.uploads, measured(&mut fresh, &changed).uploads);
    assert_eq!(check(&mut rig, &frame, (0, 2, 3)).uploads, edited.uploads);
}

#[test]
fn a_clipped_batch_keeps_its_slot_until_the_scissor_changes() {
    let mut rig = noop();
    let mut frame = batches(&mut rig);
    let Record::Draws(list) = &mut frame.records[2] else {
        unreachable!()
    };
    Arc::make_mut(list).raster.scissor = Some([16.0, 0.0, 1.0, 1.0]);
    let cold = check(&mut rig, &frame, (2, 0, 0));
    assert_eq!(cold.lists[1].drawn, 0);
    assert_eq!(check(&mut rig, &frame, (0, 2, 2)).lists, cold.lists);
    let Record::Draws(list) = &mut frame.records[2] else {
        unreachable!()
    };
    Arc::make_mut(list).raster.scissor = None;
    assert_eq!(check(&mut rig, &frame, (1, 1, 2)).lists[1].drawn, 1);
}

#[test]
fn a_changed_buffer_metadata_or_exact_window_prevents_batch_replay() {
    let mut rig = noop();
    let mut frame = batches(&mut rig);
    check(&mut rig, &frame, (2, 0, 0));
    check(&mut rig, &frame, (0, 2, 3));
    // Keep the replacement allocation large enough for both windows.
    last(&mut frame).buffer = rig
        .runtime
        .create_buffer("replacement", &[0; 1024])
        .unwrap();
    let replaced = check(&mut rig, &frame, (1, 1, 2));
    let mut metadata = last(&mut frame).metadata.to_vec();
    metadata[0].1 += 4;
    last(&mut frame).metadata = metadata.into();
    let changed = check(&mut rig, &frame, (1, 1, 2));
    assert_ne!(changed.uploads, replaced.uploads);
    let size = last(&mut frame).window.end;
    let alignment = u64::from(rig.gpu.device.limits().min_storage_buffer_offset_alignment);
    last(&mut frame).window = alignment..alignment + size;
    check(&mut rig, &frame, (1, 1, 2));
    check(&mut rig, &frame, (0, 2, 3));
    last(&mut frame).window = 4..4 + size;
    let error = rig.build(&frame).err().expect("misaligned window");
    assert!(
        matches!(
            &error,
            OffscreenError::UnsupportedBuffer { name, why, .. }
                if name == "unity_DOTSInstanceData" && why.contains("multiples of")
        ),
        "{error}"
    );
}

#[test]
fn replay_reimports_the_instance_buffer_even_when_the_batch_is_unchanged() {
    let mut rig = noop();
    let mut frame = batches(&mut rig);
    let buffer = rig.runtime.create_buffer("last batch", &[0; 1024]).unwrap();
    last(&mut frame).buffer = buffer;
    check(&mut rig, &frame, (2, 0, 0));
    check(&mut rig, &frame, (0, 2, 3));
    assert!(rig.runtime.release_buffer(buffer).unwrap());
    let Err(refusal) = rig.state.build(&mut rig.runtime, &rig.arena, &frame) else {
        panic!("released buffer replayed");
    };
    assert_eq!(refusal.record, Some(2));
    assert!(matches!(
        refusal.error,
        OffscreenError::Program(ProgramError::UnknownHandle { kind: "buffer" })
    ));
}
