use super::stats::ArrivalClass;
use super::workers::{
    SCRATCH_KEEP_CAPACITY, decode_worker, not_mesh, not_script, not_sprite, not_texture,
    shrink_scratch,
};
use super::*;
use crate::player_resources::ObjectKey;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) fn test_decoded(seq: usize, bytes: usize) -> Decoded {
    let key: ObjectKey = (PathBuf::new(), 0);
    Decoded {
        seq,
        result: not_script(&key),
        mesh: Ok(Ok(DecodedMesh {
            plan: crate::player_meshes::PlanMesh {
                name: String::new(),
                vertex_count: 0,
                channels: Vec::new(),
                sub_meshes: Vec::new(),
                index_count: 0,
                index_format: 0,
                bounds: crate::player_meshes::PlanBounds {
                    center: [0.0; 3],
                    extent: [0.0; 3],
                },
                resource: String::new(),
                bind_poses: Vec::new(),
            },
            bytes: vec![0; bytes],
        })),
        texture: not_texture(&key),
        sprite: not_sprite(&key),
    }
}

fn test_script_decoded(seq: usize, string_len: usize) -> Decoded {
    let key: ObjectKey = (PathBuf::new(), 0);
    Decoded {
        seq,
        result: Ok(Ok(OwnedScriptData {
            class: None,
            name: String::new(),
            enabled: true,
            fields: vec![(
                std::sync::Arc::<str>::from("field"),
                worldrunner_unity_serialized::script_data::Value::String("x".repeat(string_len)),
            )],
        })),
        mesh: not_mesh(&key),
        texture: not_texture(&key),
        sprite: not_sprite(&key),
    }
}

#[test]
fn decoded_bytes_charges_mesh_and_script_payloads() {
    assert_eq!(test_decoded(0, 1234).decoded_bytes(), 1234);
    // The script charge includes allocated slots and owned payloads.
    let charged = test_script_decoded(0, 10).decoded_bytes();
    let tuple_size = std::mem::size_of::<(
        std::sync::Arc<str>,
        worldrunner_unity_serialized::script_data::Value<std::sync::Arc<str>>,
    )>() as u64;
    assert!(charged >= 5 + 10 + tuple_size);
    let key: ObjectKey = (PathBuf::new(), 0);
    let errored = Decoded {
        seq: 0,
        result: not_script(&key),
        mesh: not_mesh(&key),
        texture: not_texture(&key),
        sprite: not_sprite(&key),
    };
    assert_eq!(errored.decoded_bytes(), 0);
}

#[test]
fn budget_holds_a_prefetch_past_the_budget() {
    assert!(budget_allows(0, 100, 64));
    assert!(budget_allows(40, 20, 64));
    assert!(!budget_allows(40, 25, 64));
    assert!(!budget_allows(100, 1, 64));
}

#[test]
fn budget_lets_one_item_through_with_nothing_in_flight() {
    assert!(budget_allows(0, 1_000_000, 64));
    assert!(budget_allows(0, u64::MAX, 64));
}

#[test]
fn transient_charge_is_the_serialized_size_except_sprites() {
    assert_eq!(transient_charge(ClassId::MESH, 1_000), 1_000);
    assert_eq!(
        transient_charge(ClassId::TEXTURE_2D_ARRAY, 33_554_704),
        33_554_704
    );
    assert_eq!(transient_charge(ClassId::MONO_BEHAVIOUR, 500), 500);
    // A sprite decode reads only the sprite object and a placement
    // lookup, so it holds no payload transient.
    assert_eq!(transient_charge(ClassId::SPRITE, 1_000), 0);
}

#[test]
fn transient_budget_holds_a_prefetch_past_the_budget() {
    assert!(transient_allows(0, 100, 64));
    assert!(transient_allows(40, 20, 64));
    assert!(!transient_allows(40, 25, 64));
    assert!(!transient_allows(100, 1, 64));
}

#[test]
fn transient_budget_lets_one_item_through_with_nothing_held() {
    assert!(transient_allows(0, 1_000_000, 64));
    assert!(transient_allows(0, u64::MAX, 64));
}

#[test]
fn transient_budget_zero_charge_never_blocks() {
    assert!(transient_allows(u64::MAX, 0, 64));
    assert!(transient_allows(100, 0, 64));
}
#[test]
fn budget_zero_estimate_never_blocks() {
    assert!(budget_allows(u64::MAX, 0, 64));
    assert!(budget_allows(100, 0, 64));
}

#[test]
fn charge_correction_replaces_estimate_with_actual() {
    let mut charge = InFlightCharge {
        estimate: 10,
        decoded: None,
        large_script_charge: None,
    };
    assert_eq!(charge.charged(), 10);
    charge.decoded = Some(70);
    assert_eq!(charge.charged(), 70);
    charge.decoded = Some(0);
    assert_eq!(charge.charged(), 0);
}

#[test]
fn stats_peak_live_by_class_and_in_flight() {
    let mut stats = DecodeStats::default();
    stats.note_arrival(ArrivalClass::Mesh, 100, 3);
    stats.note_arrival(ArrivalClass::Texture2D, 250, 4);
    assert_eq!(stats.peak_live, 350);
    assert_eq!(stats.report_by_class().get("Mesh"), Some(&100));
    assert_eq!(stats.report_by_class().get("Texture2D"), Some(&250));
    assert_eq!(stats.peak_in_flight, 4);
    stats.note_consumed(ArrivalClass::Mesh, 100);
    assert_eq!(stats.live, 250);
    assert_eq!(stats.peak_live, 350);
}

#[test]
fn stats_consumption_releases_live_bytes() {
    let mut stats = DecodeStats::default();
    stats.note_arrival(ArrivalClass::Mesh, 100, 1);
    stats.note_consumed(ArrivalClass::Mesh, 100);
    assert_eq!(stats.live, 0);
    stats.note_arrival(ArrivalClass::Mesh, 40, 1);
    assert_eq!(stats.live, 40);
    assert_eq!(stats.peak_live, 100);
}

/// A zero-estimate decode counts as in flight from submit, before it
/// arrives: the running counter takes +1 at submit whatever the
/// estimate, so the peak in-flight sees it before any arrival.
#[test]
fn zero_estimate_counts_as_in_flight_from_submit() {
    let mut pipe = Pipeline {
        decode_tx: mpsc::sync_channel::<DecodeMsg>(1).0,
        encode_tx: mpsc::sync_channel::<EncodeMsg>(1).0,
        decode_rx: mpsc::channel::<Decoded>().1,
        encode_done: mpsc::channel::<EncodeDone>().1,
        workers: Vec::new(),
        encoders: Vec::new(),
        io: None,
        next_submit: 0,
        prefetched: Vec::new(),
        pending: VecDeque::new(),
        pending_encodes: 0,
        encode_backlog: 0,
        first_encode_error: None,
        in_flight: Vec::new(),
        in_flight_total: 0,
        in_flight_count: 0,
        transient: Vec::new(),
        transient_total: 0,
        large_script_total: 0,
        stats: DecodeStats::default(),
    };
    pipe.submit_in_flight(0, 0, ClassId::MESH, 0);
    assert_eq!(pipe.in_flight_count, 1);
    let mut stats = DecodeStats::default();
    stats.note_arrival(ArrivalClass::Mesh, 0, pipe.in_flight_count);
    assert_eq!(stats.peak_in_flight, 1);
    pipe.release_in_flight(&test_decoded(0, 0));
    assert_eq!(pipe.in_flight_count, 0);
}

/// A scratch buffer that grew past the keep capacity after a large
/// decode releases its surplus, so the worker does not keep a
/// 33.5 MiB free block for the rest of the run. A buffer at or
/// below the cap keeps its capacity.
#[test]
fn scratch_shrinks_past_the_keep_capacity() {
    let mut scratch = vec![0u8; 33_554_704];
    shrink_scratch(&mut scratch);
    assert_eq!(scratch.len(), 0);
    assert!(scratch.capacity() <= SCRATCH_KEEP_CAPACITY);
    let mut small = vec![0u8; 1024];
    shrink_scratch(&mut small);
    assert_eq!(small.len(), 1024);
    assert_eq!(small.capacity(), 1024);
}

/// A submission over the encode backlog budget waits for an encoder
/// completion before handing off: with a 33.5 MiB backlog already
/// counted, `encode_bytes` blocks until a done arrives, then the
/// backlog falls by the released amount and the new payload is
/// counted. Without the wait, the submission would return at once
/// with the backlog still at the old total.
#[test]
fn encode_bytes_waits_when_backlog_is_over_budget() {
    // Capacities roomy enough for shutdown's Done messages (8 decode
    // plus 4 encode), which Drop sends before joining.
    let (encode_tx, _encode_rx) = mpsc::sync_channel::<EncodeMsg>(8);
    let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
    let mut pipe = Pipeline {
        decode_tx: mpsc::sync_channel::<DecodeMsg>(16).0,
        encode_tx,
        decode_rx: mpsc::channel::<Decoded>().1,
        encode_done: done_rx,
        workers: Vec::new(),
        encoders: Vec::new(),
        io: None,
        next_submit: 0,
        prefetched: Vec::new(),
        pending: VecDeque::new(),
        pending_encodes: 1,
        encode_backlog: 33_554_704,
        first_encode_error: None,
        in_flight: Vec::new(),
        in_flight_total: 0,
        in_flight_count: 0,
        transient: Vec::new(),
        transient_total: 0,
        large_script_total: 0,
        stats: DecodeStats::default(),
    };
    let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
    let submit = std::thread::spawn(move || {
        let _ = started_tx.send(());
        pipe.encode_bytes(1, PathBuf::new(), vec![7u8; 16]);
        pipe
    });
    started_rx.recv().expect("submitter started");
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !submit.is_finished(),
        "submission must wait while the backlog is over budget"
    );
    let _ = done_tx.send(EncodeDone {
        seq: 0,
        result: Ok(()),
        bytes: 33_554_704,
    });
    let pipe = submit.join().expect("submitter join");
    assert_eq!(pipe.pending_encodes, 1);
    assert_eq!(pipe.encode_backlog, 16);
    // Release the handed-off job before dropping: Drop drains
    // `pending_encodes` from `encode_done` and would block.
    let _ = done_tx.send(EncodeDone {
        seq: 1,
        result: Ok(()),
        bytes: 16,
    });
    drop(done_tx);
    drop(pipe);
}

/// A handed-off `Bytes` job holds its payload in the encode backlog
/// until the encoder reports it, then the backlog returns to zero:
/// the admitter must not keep a consumed decode's bytes after handing
/// them off, and the completion must release exactly the handed-off
/// amount.
#[test]
fn encode_backlog_releases_on_encoder_completion() {
    let mut pipe = Pipeline {
        decode_tx: mpsc::sync_channel::<DecodeMsg>(1).0,
        encode_tx: mpsc::sync_channel::<EncodeMsg>(1).0,
        decode_rx: mpsc::channel::<Decoded>().1,
        encode_done: mpsc::channel::<EncodeDone>().1,
        workers: Vec::new(),
        encoders: Vec::new(),
        io: None,
        next_submit: 0,
        prefetched: Vec::new(),
        pending: VecDeque::new(),
        pending_encodes: 0,
        encode_backlog: 0,
        first_encode_error: None,
        in_flight: Vec::new(),
        in_flight_total: 0,
        in_flight_count: 0,
        transient: Vec::new(),
        transient_total: 0,
        large_script_total: 0,
        stats: DecodeStats::default(),
    };
    pipe.note_encode(33_554_704);
    assert_eq!(pipe.encode_backlog, 33_554_704);
    pipe.note_encode_done(33_554_704);
    assert_eq!(pipe.encode_backlog, 0);
    // A completion for more than was handed off cannot underflow.
    pipe.note_encode_done(1);
    assert_eq!(pipe.encode_backlog, 0);
}

/// An arrived sprite keeps a non-zero charge until consumed, then
/// the total returns to 0: the live-byte accounting must not treat
/// an arrived sprite as holding nothing.
#[test]
fn arrived_sprite_keeps_a_non_zero_charge_until_consumed() {
    let mut stats = DecodeStats::default();
    let charge = Pipeline::sprite_decoded_bytes();
    assert_ne!(charge, 0);
    stats.note_arrival(ArrivalClass::Sprite, charge, 1);
    assert_ne!(stats.live, 0);
    stats.note_consumed(ArrivalClass::Sprite, charge);
    assert_eq!(stats.live, 0);
}

/// Two decoders must be able to run work at the same time. Each unit of
/// work waits until the other worker has also started its work, so the
/// test only passes when the shared receiver is not held across a
/// decode. With the guard held (the `while let` shape), the second
/// worker blocks on the lock, the first times out alone, and the
/// observation recorded here fails.
#[test]
fn decode_workers_run_concurrently() {
    let (tx, rx) = mpsc::sync_channel::<DecodeMsg>(8);
    let rx = Arc::new(Mutex::new(rx));
    let started = Arc::new(AtomicUsize::new(0));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let rx = rx.clone();
        let started = started.clone();
        let observed = observed.clone();
        handles.push(std::thread::spawn(move || {
            decode_worker(&rx, |msg| {
                if matches!(msg, DecodeMsg::Done) {
                    return false;
                }
                // Wait until the other worker has also started its work.
                started.fetch_add(1, Ordering::SeqCst);
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut saw_other = false;
                while Instant::now() < deadline {
                    if started.load(Ordering::SeqCst) >= 2 {
                        saw_other = true;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                observed.lock().expect("observed").push(saw_other);
                saw_other
            });
        }));
    }
    let _ = tx.send(DecodeMsg::Work(0, (PathBuf::new(), 0)));
    let _ = tx.send(DecodeMsg::Work(1, (PathBuf::new(), 0)));
    let _ = tx.send(DecodeMsg::Done);
    let _ = tx.send(DecodeMsg::Done);
    for handle in handles {
        handle.join().expect("decode worker");
    }
    let seen = observed.lock().expect("observed");
    assert_eq!(seen.len(), 2, "both workers handled a unit of work");
    assert!(
        seen.iter().all(|saw| *saw),
        "each worker saw the other running concurrently: {seen:?}"
    );
}

fn io_error(marker: &str) -> PlayerError {
    PlayerError::Io {
        path: PathBuf::from(marker),
        source: std::io::Error::other(marker),
    }
}

fn error_path(error: &PlayerError) -> String {
    match error {
        PlayerError::Io { path, .. } => path.to_string_lossy().into_owned(),
        other => panic!("expected an Io error, got {other:?}"),
    }
}

fn encode_test_pipeline(
    done_rx: mpsc::Receiver<EncodeDone>,
    pending_encodes: usize,
    encode_backlog: u64,
) -> Pipeline {
    Pipeline {
        decode_tx: mpsc::sync_channel::<DecodeMsg>(16).0,
        encode_tx: mpsc::sync_channel::<EncodeMsg>(8).0,
        decode_rx: mpsc::channel::<Decoded>().1,
        encode_done: done_rx,
        workers: Vec::new(),
        encoders: Vec::new(),
        io: None,
        next_submit: 0,
        prefetched: Vec::new(),
        pending: VecDeque::new(),
        pending_encodes,
        encode_backlog,
        first_encode_error: None,
        in_flight: Vec::new(),
        in_flight_total: 0,
        in_flight_count: 0,
        transient: Vec::new(),
        transient_total: 0,
        large_script_total: 0,
        stats: DecodeStats::default(),
    }
}

/// An encoder error delivered while `encode_bytes` waits on the
/// backlog must survive into `drain_encodes`: the wait consumes the
/// completion, but the plan still returns that sidecar's error.
#[test]
fn encode_error_during_backlog_wait_surfaces_from_drain_encodes() {
    let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
    let mut pipe = encode_test_pipeline(done_rx, 1, 33_554_704);
    let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
    let submit = std::thread::spawn(move || {
        let _ = started_tx.send(());
        pipe.encode_bytes(1, PathBuf::new(), vec![7u8; 16]);
        pipe
    });
    started_rx.recv().expect("submitter started");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!submit.is_finished(), "submission must wait on the backlog");
    let _ = done_tx.send(EncodeDone {
        seq: 0,
        result: Err(io_error("wait-error")),
        bytes: 33_554_704,
    });
    let mut pipe = submit.join().expect("submitter join");
    assert_eq!(pipe.pending_encodes, 1);
    assert_eq!(pipe.encode_backlog, 16);
    let _ = done_tx.send(EncodeDone {
        seq: 1,
        result: Ok(()),
        bytes: 16,
    });
    drop(done_tx);
    let error = pipe.drain_encodes().expect_err("wait error must surface");
    assert_eq!(error_path(&error), "wait-error");
}

/// The wait's error is kept with the lowest-seq rule: a lower seq
/// seen in the wait beats a higher seq seen in the drain.
#[test]
fn drain_encodes_returns_lower_seq_error_seen_during_wait() {
    let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
    let mut pipe = encode_test_pipeline(done_rx, 2, 33_554_704);
    let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
    let submit = std::thread::spawn(move || {
        let _ = started_tx.send(());
        pipe.encode_bytes(9, PathBuf::new(), vec![7u8; 16]);
        pipe
    });
    started_rx.recv().expect("submitter started");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!submit.is_finished(), "submission must wait on the backlog");
    let _ = done_tx.send(EncodeDone {
        seq: 2,
        result: Err(io_error("wait-seq2")),
        bytes: 33_554_704,
    });
    let mut pipe = submit.join().expect("submitter join");
    let _ = done_tx.send(EncodeDone {
        seq: 5,
        result: Err(io_error("drain-seq5")),
        bytes: 0,
    });
    let _ = done_tx.send(EncodeDone {
        seq: 9,
        result: Ok(()),
        bytes: 16,
    });
    drop(done_tx);
    let error = pipe
        .drain_encodes()
        .expect_err("an encode error must surface");
    assert_eq!(error_path(&error), "wait-seq2");
}

/// A lower seq seen in the drain beats a higher seq seen in the
/// wait: the wait's recorded error must not win unconditionally.
#[test]
fn drain_encodes_prefers_lower_seq_error_in_drain_over_wait_error() {
    let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
    let mut pipe = encode_test_pipeline(done_rx, 2, 33_554_704);
    let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
    let submit = std::thread::spawn(move || {
        let _ = started_tx.send(());
        pipe.encode_bytes(9, PathBuf::new(), vec![7u8; 16]);
        pipe
    });
    started_rx.recv().expect("submitter started");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!submit.is_finished(), "submission must wait on the backlog");
    let _ = done_tx.send(EncodeDone {
        seq: 5,
        result: Err(io_error("wait-seq5")),
        bytes: 33_554_704,
    });
    let mut pipe = submit.join().expect("submitter join");
    let _ = done_tx.send(EncodeDone {
        seq: 2,
        result: Err(io_error("drain-seq2")),
        bytes: 0,
    });
    let _ = done_tx.send(EncodeDone {
        seq: 9,
        result: Ok(()),
        bytes: 16,
    });
    drop(done_tx);
    let error = pipe
        .drain_encodes()
        .expect_err("an encode error must surface");
    assert_eq!(error_path(&error), "drain-seq2");
}

/// A small completion that leaves the backlog over budget does not
/// release the submission: the wait loops for a second completion
/// that actually brings the backlog under budget.
#[test]
fn encode_bytes_waits_for_second_completion_when_backlog_stays_over_budget() {
    let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
    let mut pipe = encode_test_pipeline(done_rx, 2, 33_554_704);
    let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
    let submit = std::thread::spawn(move || {
        let _ = started_tx.send(());
        pipe.encode_bytes(2, PathBuf::new(), vec![7u8; 16]);
        pipe
    });
    started_rx.recv().expect("submitter started");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!submit.is_finished(), "submission must wait on the backlog");
    let _ = done_tx.send(EncodeDone {
        seq: 0,
        result: Ok(()),
        bytes: 16,
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !submit.is_finished(),
        "a 16-byte completion leaves the backlog over budget, so the submission still waits"
    );
    let _ = done_tx.send(EncodeDone {
        seq: 1,
        result: Ok(()),
        bytes: 33_554_688,
    });
    let pipe = submit.join().expect("submitter join");
    assert_eq!(pipe.pending_encodes, 1);
    assert_eq!(pipe.encode_backlog, 16);
    let _ = done_tx.send(EncodeDone {
        seq: 2,
        result: Ok(()),
        bytes: 16,
    });
    drop(done_tx);
    drop(pipe);
}

/// When the encoder thread ends, the backlog wait stops instead of
/// blocking forever, and the plan reports the ended thread.
#[test]
fn encode_bytes_stops_waiting_when_encoder_thread_ends() {
    let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
    let mut pipe = encode_test_pipeline(done_rx, 1, 33_554_704);
    drop(done_tx);
    pipe.encode_bytes(1, PathBuf::new(), vec![7u8; 16]);
    assert_eq!(pipe.pending_encodes, 2);
    let error = pipe
        .drain_encodes()
        .expect_err("ended encoder must surface");
    assert_eq!(error_path(&error), "");
    assert!(
        format!("{error}").contains("encoder thread ended"),
        "got: {error}"
    );
}

fn script_data(
    fields: Vec<(
        std::sync::Arc<str>,
        worldrunner_unity_serialized::script_data::Value<std::sync::Arc<str>>,
    )>,
) -> OwnedScriptData {
    OwnedScriptData {
        class: None,
        name: String::new(),
        enabled: true,
        fields,
    }
}

#[test]
fn numeric_array_charges_value_slots() {
    use worldrunner_unity_serialized::script_data::Value;
    let count: usize = 100;
    let data = script_data(vec![(
        std::sync::Arc::<str>::from("nums"),
        Value::Array(
            (0..count)
                .map(|value| Value::Int(i64::try_from(value).expect("test index fits i64")))
                .collect(),
        ),
    )]);
    assert!(
        script_decoded_bytes(&data)
            >= count as u64 * std::mem::size_of::<Value<std::sync::Arc<str>>>() as u64
    );
}

#[test]
fn nested_struct_and_array_charge_heap_slots() {
    use worldrunner_unity_serialized::script_data::Value;
    let data = script_data(vec![(
        std::sync::Arc::<str>::from("outer"),
        Value::Struct(vec![(
            std::sync::Arc::<str>::from("inner"),
            Value::Array(vec![Value::Int(1), Value::Int(2)]),
        )]),
    )]);
    let value_size = std::mem::size_of::<Value<std::sync::Arc<str>>>() as u64;
    let tuple_size =
        std::mem::size_of::<(std::sync::Arc<str>, Value<std::sync::Arc<str>>)>() as u64;
    assert!(script_decoded_bytes(&data) >= 3 * value_size + 2 * tuple_size);
}

#[test]
fn script_payload_charge_uses_capacity_and_arc_header() {
    use worldrunner_unity_serialized::script_data::Value;
    let name = std::sync::Arc::<str>::from("field");
    let name_len = name.len() as u64;
    let text = String::with_capacity(128);
    let string_capacity = text.capacity() as u64;
    let data = script_data(vec![(name, Value::String(text))]);
    let arc_header = 2 * std::mem::size_of::<usize>() as u64;
    assert!(script_decoded_bytes(&data) >= name_len + arc_header + string_capacity);
}

#[test]
fn decoded_large_script_does_not_block_small_decode_budget() {
    let mut pipe = empty_test_pipeline();
    pipe.submit_in_flight(0, 0, ClassId::MONO_BEHAVIOUR, TRANSIENT_BYTE_BUDGET + 1);
    let before = pipe.in_flight_total;
    pipe.correct_in_flight(0, 8 * 1024 * 1024);
    assert_eq!(pipe.in_flight_total, before);
    assert!(budget_allows(
        pipe.in_flight_total,
        1024,
        DECODE_BYTE_BUDGET
    ));
}

#[test]
fn large_scripts_overlap_only_when_estimates_fit() {
    let budget = LARGE_SCRIPT_BYTE_BUDGET;
    let first = 300 * 1024 * 1024;
    let fits = budget - first;
    assert!(large_script_admitted(first, fits, budget));
    assert!(!large_script_admitted(first, fits + 1, budget));
}

#[test]
fn one_oversized_large_script_is_admitted_with_nothing_charged() {
    assert!(large_script_admitted(
        0,
        LARGE_SCRIPT_BYTE_BUDGET + 1,
        LARGE_SCRIPT_BYTE_BUDGET
    ));
}

#[test]
fn correcting_large_script_actual_size_frees_admission_room() {
    let mut pipe = empty_test_pipeline();
    let serialized = 10 * 1024 * 1024;
    pipe.submit_in_flight(0, 0, ClassId::MONO_BEHAVIOUR, serialized);
    assert_eq!(pipe.large_script_total, large_script_estimate(serialized));
    pipe.correct_in_flight(0, 32 * 1024 * 1024);
    assert_eq!(pipe.large_script_total, 32 * 1024 * 1024);
    assert!(large_script_admitted(
        pipe.large_script_total,
        200 * 1024 * 1024,
        LARGE_SCRIPT_BYTE_BUDGET
    ));
}

#[test]
fn large_script_charge_releases_after_consumption_and_failed_decode() {
    let mut pipe = empty_test_pipeline();
    pipe.submit_in_flight(0, 0, ClassId::MONO_BEHAVIOUR, TRANSIENT_BYTE_BUDGET + 1);
    let failed = Decoded {
        seq: 0,
        result: not_script(&(PathBuf::new(), 0)),
        mesh: not_mesh(&(PathBuf::new(), 0)),
        texture: not_texture(&(PathBuf::new(), 0)),
        sprite: not_sprite(&(PathBuf::new(), 0)),
    };
    pipe.correct_in_flight(0, failed.decoded_bytes());
    pipe.release_in_flight(&failed);
    assert_eq!(pipe.large_script_total, 0);

    pipe.submit_in_flight(1, 0, ClassId::MONO_BEHAVIOUR, TRANSIENT_BYTE_BUDGET + 1);
    let consumed = test_script_decoded(1, 10);
    pipe.correct_in_flight(1, consumed.decoded_bytes());
    pipe.release_in_flight(&consumed);
    assert_eq!(pipe.large_script_total, 0);
}

fn empty_test_pipeline() -> Pipeline {
    Pipeline {
        decode_tx: mpsc::sync_channel::<DecodeMsg>(16).0,
        encode_tx: mpsc::sync_channel::<EncodeMsg>(8).0,
        decode_rx: mpsc::channel::<Decoded>().1,
        encode_done: mpsc::channel::<EncodeDone>().1,
        workers: Vec::new(),
        encoders: Vec::new(),
        io: None,
        next_submit: 0,
        prefetched: Vec::new(),
        pending: VecDeque::new(),
        pending_encodes: 0,
        encode_backlog: 0,
        first_encode_error: None,
        in_flight: Vec::new(),
        in_flight_total: 0,
        in_flight_count: 0,
        transient: Vec::new(),
        transient_total: 0,
        large_script_total: 0,
        stats: DecodeStats::default(),
    }
}
