//! A recorded segment may still be cancelled before submission.
use super::fixture::Rig;
use super::source_chunk_draws::{CCW, ChunkSelection, Step, rig_for_steps};
use worldrunner_render_scene::test_support::SceneTestSession;

#[test]
fn cancelling_a_recorded_subset_preserves_the_submitted_chunks() {
    check_cancelled_selection(ChunkSelection::One, 1);
}

#[test]
fn cancelling_a_recorded_empty_list_preserves_the_submitted_chunks() {
    check_cancelled_selection(ChunkSelection::Empty, 0);
}

fn check_cancelled_selection(chunks: ChunkSelection, kept: u64) {
    let _session = SceneTestSession::acquire();
    let full = Step {
        blue: false,
        chunks: ChunkSelection::Full,
        wrong_import: false,
        front_face: CCW,
    };
    let change = Step { chunks, ..full };
    let (mut rig, calls) = rig_for_steps(vec![full, change, full, change, full]);
    let first = rig.render().expect("submit every chunk");
    let green = Rig::pixel(&first, 32, 24);
    assert!(green[1] > 200, "initial chunk colour: {green:?}");

    rig.render_cancelled()
        .expect("record then cancel the change");
    let recovered = rig.render().expect("draw after cancellation");
    assert_eq!(Rig::pixel(&recovered, 32, 24), green);
    rig.render().expect("submit the identical change");
    let restored = rig.render().expect("draw after submission");
    assert_eq!(Rig::pixel(&restored, 32, 24), green);

    let observed = calls.lock().unwrap();
    let total = observed.lent[0];
    assert!(total >= 2, "the subset must exclude a chunk");
    assert_eq!(observed.lent, [total; 5]);
    let prepared = observed
        .counts
        .iter()
        .map(|pair| pair.0)
        .collect::<Vec<_>>();
    assert_eq!(
        prepared,
        [total as u64, 0, 0, 0, total as u64 - kept],
        "only the submitted change may evict omitted chunks"
    );
}
