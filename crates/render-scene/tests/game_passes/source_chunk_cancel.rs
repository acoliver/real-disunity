//! A recorded segment may still be cancelled before submission.
use super::fixture::Rig;
use super::source_chunk_draws::{CCW, ChunkSelection, ENTRY, Step, rig_for_steps};
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};
use worldrunner_render_scene::compositor::RecordedPass;
use worldrunner_render_scene::test_support::SceneTestSession;
use worldrunner_render_scene::wgpu;

const FULL: Step = Step {
    blue: false,
    chunks: ChunkSelection::Full,
    wrong_import: false,
    front_face: CCW,
};

#[test]
fn cancelling_a_recorded_subset_preserves_the_submitted_chunks() {
    let change = Step {
        chunks: ChunkSelection::One,
        ..FULL
    };
    let (total, prepared) = cancel_then_submit(change);
    assert_eq!(prepared, [total, 0, 0, 0, total - 1]);
}

#[test]
fn cancelling_a_recorded_empty_list_preserves_the_submitted_chunks() {
    let change = Step {
        chunks: ChunkSelection::Empty,
        ..FULL
    };
    let (total, prepared) = cancel_then_submit(change);
    assert_eq!(prepared, [total, 0, 0, 0, total]);
}

#[test]
fn cancelling_a_recorded_front_face_change_preserves_the_submitted_raster_state() {
    let change = Step {
        front_face: wgpu::FrontFace::Cw,
        ..FULL
    };
    let (total, prepared) = cancel_then_submit(change);
    assert_eq!(prepared, [total, total, 0, total, total]);
}

fn cancel_then_submit(change: Step) -> (u64, Vec<u64>) {
    let _session = SceneTestSession::acquire();
    let (mut rig, calls) = rig_for_steps(vec![FULL, change, FULL, change, FULL]);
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
    assert_outcomes(&observed.transactions);
    let total = observed.lent[0];
    assert!(total >= 2, "the fixture must lend multiple chunks");
    assert_eq!(observed.lent, [total; 5]);
    let kept = match change.chunks {
        ChunkSelection::Full => total,
        ChunkSelection::One => 1,
        ChunkSelection::Empty => 0,
    };
    let expected = [total, kept, total, kept, total].map(|draws| {
        vec![RecordedPass {
            entry: ENTRY,
            draws,
        }]
    });
    assert_eq!(
        observed.recorded, expected,
        "an empty pass still records its entry"
    );
    let prepared = observed.counts.iter().map(|pair| pair.0).collect();
    (total as u64, prepared)
}

fn assert_outcomes(transactions: &[Publications]) {
    use TransactionStatus::{Cancelled, Submitted};
    let outcomes: Vec<_> = transactions.iter().map(Publications::status).collect();
    assert_eq!(
        outcomes,
        [Submitted, Cancelled, Submitted, Submitted, Submitted]
    );
    for (index, current) in transactions.iter().enumerate() {
        assert!(
            !transactions[..index]
                .iter()
                .any(|prior| prior.same_transaction(current)),
            "frame {index} reused an earlier transaction"
        );
    }
}
