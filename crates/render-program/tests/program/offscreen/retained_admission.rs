//! A draw list replayed unchanged is admitted again against the registry of the frame that runs
//! it. Its operation-local checks hold again when nothing they read has changed, so a steady
//! frame must not validate it in full.

use worldrunner_render_post::contracts::encode_stats::{self, EncodeStats};
use worldrunner_render_post::contracts::{TypedOperation, TypedWork};
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;

use super::{Rig, lists_frame, noop};

/// Builds `frame` and admits it as one frame of the rig, returning what admission did and the
/// operations it admitted.
fn admit_frame(rig: &mut Rig, frame: &OffscreenFrame) -> (EncodeStats, Vec<TypedOperation>) {
    let operations = rig.build(frame).unwrap();
    let authored = operations.operations().to_vec();
    let authority = rig.gpu.authority.clone();
    let encoder = authority.begin(&rig.gpu.device).unwrap();
    encode_stats::take();
    let admitted = operations.into_pending().admit(&encoder).unwrap();
    let stats = encode_stats::take();
    admitted
        .prepare_authored(encoder)
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    (stats, authored)
}

fn draws(operations: &[TypedOperation]) -> Vec<&TypedOperation> {
    operations
        .iter()
        .filter(|op| matches!(op.work, TypedWork::Draws { .. }))
        .collect()
}

/// The first line at which the pretty debug forms of the same operation in two frames differ.
fn first_difference(a: &TypedOperation, b: &TypedOperation) -> Option<String> {
    let (a, b) = (format!("{a:#?}"), format!("{b:#?}"));
    a.lines()
        .zip(b.lines())
        .find(|(a, b)| a != b)
        .map(|(a, b)| format!("{} => {}", a.trim(), b.trim()))
}

#[test]
fn replayed_lists_of_steady_frames_hit_the_admit_memo() {
    let mut rig = noop();
    let frame = lists_frame(&mut rig);

    // A recording is remembered on its second admission and used from its third.
    let mut frames = Vec::new();
    for _ in 0..5 {
        frames.push(admit_frame(&mut rig, &frame));
    }
    let lists = draws(&frames[4].1).len();
    assert_eq!(lists, 3, "the frame has three draw lists");

    for (index, (stats, operations)) in frames.iter().enumerate() {
        let previous = index.checked_sub(1).map(|i| &frames[i].1);
        let differing: Vec<_> = previous
            .map(|previous| {
                draws(operations)
                    .into_iter()
                    .zip(draws(previous))
                    .filter_map(|(now, before)| first_difference(before, now))
                    .collect()
            })
            .unwrap_or_default();
        eprintln!("frame {index}: {stats:?}\n  first differing field per list: {differing:?}");
    }

    // The one operation still validated is the constants upload, which is not a draw list.
    let steady = frames[4].0;
    assert_eq!(
        (steady.operations_reused, steady.draws_validated),
        (lists, 0),
        "{steady:?}"
    );
}

#[test]
fn replayed_lists_beside_a_moving_renderer_hit_the_admit_memo() {
    use worldrunner_render_program::ids::RendererId;
    use worldrunner_render_program::properties::PropertyValue;
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    let mut frames = Vec::new();
    for step in 0..6_u8 {
        let x = 0.25 + 0.125 * f32::from(step);
        frame
            .renderers
            .get_mut(&RendererId(3))
            .unwrap()
            .per_draw
            .values
            .set("_Place", PropertyValue::Vector([x, 1.0, 0.0, 0.0]));
        frame.records = super::records(&frame, 15.0, super::VIEW_TINT);
        frames.push(admit_frame(&mut rig, &frame));
    }
    for (index, (stats, operations)) in frames.iter().enumerate() {
        let previous = index.checked_sub(1).map(|i| &frames[i].1);
        let differing: Vec<_> = previous
            .map(|previous| {
                draws(operations)
                    .into_iter()
                    .zip(draws(previous))
                    .map(|(now, before)| first_difference(before, now))
                    .collect()
            })
            .unwrap_or_default();
        eprintln!(
            "moving frame {index}: {stats:?}\n  first differing field per list: {differing:?}"
        );
    }
    // A renderer's per-draw value travels in the constants upload, so the draw lists stay the
    // same and all three are reused while the upload alone is validated and carries the move.
    let others = |operations: &[TypedOperation]| {
        operations
            .iter()
            .filter(|op| !matches!(op.work, TypedWork::Draws { .. }))
            .map(|op| format!("{op:#?}"))
            .collect::<Vec<_>>()
    };
    assert_ne!(others(&frames[4].1), others(&frames[5].1));
    let steady = frames[5].0;
    assert_eq!(
        (steady.operations_reused, steady.operations_validated),
        (3, 1),
        "{steady:?}"
    );
}
