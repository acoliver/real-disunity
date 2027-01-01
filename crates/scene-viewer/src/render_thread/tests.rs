use super::{Queued, RenderThread};
use crate::ViewerError;
use crate::cpu_profile::CpuProfile;
use std::cell::RefCell;
use std::rc::Rc;
use worldrunner_render_post::contracts::{
    EncodeStats, encode_stats::seed as seed_encode_stats, take_encode_stats,
};

/// State that is not `Send`, built on the thread.
struct Local(Rc<u64>);

fn counting() -> RenderThread<u64, u64> {
    RenderThread::spawn(
        || Ok(Local(Rc::new(100))),
        |state: &mut Local, packet: u64| *state.0 + packet,
    )
    .unwrap()
}

#[test]
fn state_is_built_on_the_thread_and_frames_come_back_in_order() {
    let mut thread = counting();
    for packet in 0..3 {
        while matches!(thread.send(packet).unwrap(), Queued::Full(_)) {
            thread.drain().unwrap();
        }
    }
    thread.drain().unwrap();
    assert_eq!(thread.results().unwrap(), vec![100, 101, 102]);
    thread.shutdown().unwrap();
}

#[test]
fn a_build_error_is_returned_from_spawn() {
    let result = RenderThread::<u64, u64>::spawn(
        || Err::<Local, _>(ViewerError::Driver("no device".into())),
        |_: &mut Local, packet| packet,
    );
    assert!(matches!(result, Err(ViewerError::Driver(message)) if message == "no device"));
}

#[test]
fn a_panic_surfaces_on_the_next_call() {
    let mut thread = RenderThread::<u64, u64>::spawn(
        || Ok(()),
        |(): &mut (), packet| {
            assert!(packet != 1, "boom");
            packet
        },
    )
    .unwrap();
    let _ = thread.send(1).unwrap();
    let error = loop {
        match thread.results() {
            Err(error) => break error,
            Ok(_) => std::thread::yield_now(),
        }
    };
    assert!(matches!(error, ViewerError::Driver(message) if message.contains("render thread")));
}

/// Checks that `rows` holds the counters of `thread`, where only these two counts are not zero.
fn assert_draw_counters(
    rows: &[(String, Option<String>)],
    thread: &str,
    fresh_checked: usize,
    packet_reused: usize,
) {
    let expected = format!(
        "operations_validated=0 operations_reused=0 draws_validated=0 \
         draws_fresh_checked={fresh_checked} draws_packet_reused={packet_reused} draws_recorded=0 \
         bundles_built=0 bundles_executed=0 passes_begun=0 \
         passes_joinable=0 passes_split_by_work=0 \
         draw_ops_fresh=0 draw_ops_unremembered=0 draw_ops_changed=0 \
         encode_inputs_ns=0 encode_admit_ns=0 encode_prepare_ns=0 encode_record_ns=0 \
         encode_finish_ns=0 encode_pass_begin_ns=0 encode_pass_draws_ns=0 encode_pass_end_ns=0"
    );
    assert!(
        rows.iter()
            .any(|(_, detail)| detail.as_deref() == Some(expected.as_str())),
        "{thread} thread row missing: {rows:?}"
    );
}

#[test]
fn render_thread_encode_counters_reach_the_update_and_are_taken_once() {
    let lines = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&lines);
    let profile = CpuProfile::begin_updates(move |update| {
        sink.borrow_mut().push(
            update
                .rows
                .iter()
                .filter(|row| row.stage == "encode_counters")
                .map(|row| (row.stage.to_string(), row.detail.clone()))
                .collect::<Vec<_>>(),
        );
    })
    .unwrap();
    CpuProfile::start_updates();
    let _ = take_encode_stats();

    let mut thread = RenderThread::spawn(
        || Ok(()),
        |(): &mut (), packet: u64| {
            // Stand in for the frame's admission and encoding on the render thread: seed the
            // thread-local counts, then report them before the frame's spans leave.
            seed_encode_stats(EncodeStats {
                draws_fresh_checked: usize::try_from(packet).unwrap(),
                draws_packet_reused: usize::try_from(packet).unwrap() * 10,
                ..EncodeStats::default()
            });
            CpuProfile::encode_counters();
            packet
        },
    )
    .unwrap();

    CpuProfile::start_update(1);
    seed_encode_stats(EncodeStats {
        draws_fresh_checked: 41,
        draws_packet_reused: 42,
        ..EncodeStats::default()
    });
    thread.send(3).unwrap();
    thread.drain().unwrap();
    CpuProfile::encode_counters();
    assert_eq!(thread.results().unwrap(), vec![3]);
    CpuProfile::complete_update();

    CpuProfile::start_update(2);
    thread.drain().unwrap();
    assert!(thread.results().unwrap().is_empty());
    CpuProfile::complete_update();
    drop(thread);
    drop(profile);

    let lines = lines.borrow();
    assert_eq!(lines.len(), 2);
    let first = &lines[0];
    assert_eq!(first.len(), 2, "one row per thread: {first:?}");
    assert_draw_counters(first, "main", 41, 42);
    assert_draw_counters(first, "render", 3, 30);
    assert!(
        lines[1].is_empty(),
        "a following update with no new work must not repeat the rows: {:?}",
        lines[1]
    );
}
