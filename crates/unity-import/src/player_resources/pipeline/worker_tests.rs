use super::tests::test_decoded;
use super::workers::run_decoder;
use super::*;
use crate::player_resources::ObjectKey;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Runs `work` on its own thread, so a lost worker fails the test instead of hanging it.
fn bounded<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx.recv_timeout(Duration::from_secs(10))
        .expect("the pipeline finishes within 10 seconds")
}

fn key(seq: usize) -> ObjectKey {
    (PathBuf::from(format!("level{seq}")), 7)
}

fn decode_or_panic(msg: &DecodeMsg) -> Option<Decoded> {
    match msg {
        DecodeMsg::Work(0, _) => panic!("boom"),
        DecodeMsg::Work(seq, _) => Some(test_decoded(*seq, 64)),
        _ => None,
    }
}

fn write_or_panic(
    path: &Path,
    _io: Option<&crate::plan_io::PlanIo>,
    _job: EncodeJob,
) -> Result<(), PlayerError> {
    match path.to_str() {
        Some("panics") => panic!("boom"),
        Some("fails") => Err(PlayerError::Io {
            path: path.to_owned(),
            source: std::io::Error::other("disk full"),
        }),
        _ => Ok(()),
    }
}

fn pipeline(decoders: usize, encoders: usize) -> Pipeline {
    let (decode_tx, decode_rx) = mpsc::sync_channel::<DecodeMsg>(LOOKAHEAD * 2);
    let (decoded_tx, decoded_rx) = mpsc::channel::<Decoded>();
    let (encode_tx, encode_rx) = mpsc::sync_channel::<EncodeMsg>(LOOKAHEAD);
    let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
    let decode_rx = Arc::new(Mutex::new(decode_rx));
    let encode_rx = Arc::new(Mutex::new(encode_rx));
    let workers = (0..decoders)
        .map(|_| {
            let (rx, tx) = (decode_rx.clone(), decoded_tx.clone());
            std::thread::spawn(move || run_decoder(&rx, &tx, |msg| decode_or_panic(&msg)))
        })
        .collect();
    let encoders = (0..encoders)
        .map(|_| {
            let (rx, done) = (encode_rx.clone(), done_tx.clone());
            std::thread::spawn(move || run_encoder(&rx, &done, write_or_panic))
        })
        .collect();
    Pipeline {
        decode_tx,
        encode_tx,
        decode_rx: decoded_rx,
        encode_done: done_rx,
        workers,
        encoders,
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

fn submit_two(pipe: &mut Pipeline) {
    pipe.transient = vec![10, 20];
    pipe.transient_total = 30;
    for seq in 0..2 {
        pipe.submit_in_flight(seq, 0, ClassId::MONO_BEHAVIOUR, TRANSIENT_BYTE_BUDGET + 1);
        pipe.decode_tx
            .send(DecodeMsg::Work(seq, key(seq)))
            .expect("a decoder is running");
    }
}

fn assert_nothing_charged(pipe: &Pipeline) {
    assert_eq!(pipe.in_flight_total, 0);
    assert_eq!(pipe.in_flight_count, 0);
    assert_eq!(pipe.transient_total, 0);
    assert_eq!(pipe.large_script_total, 0);
}

fn assert_io<T>(result: Result<T, PlayerError>, path: &Path, text: &str) {
    let Err(PlayerError::Io {
        path: found,
        source,
    }) = result
    else {
        panic!("expected an I/O error");
    };
    assert_eq!(found, path);
    assert_eq!(source.to_string(), text);
}

fn assert_decoder_panic(decoded: Decoded) {
    let path = key(0).0;
    let text = "decoder panicked on object 7: boom";
    assert_io(decoded.result, &path, text);
    assert_io(decoded.mesh, &path, text);
    assert_io(decoded.texture, &path, text);
    assert_io(decoded.sprite, &path, text);
}

#[test]
fn decoder_panic_is_reported_at_its_queue_position() {
    bounded(|| {
        let mut pipe = pipeline(2, 0);
        submit_two(&mut pipe);
        let failed = pipe.take(0, ClassId::MONO_BEHAVIOUR).expect("a result");
        assert_decoder_panic(failed);
        let next = pipe.take(1, ClassId::MONO_BEHAVIOUR).expect("a result");
        assert!(next.mesh.is_ok());
        assert_nothing_charged(&pipe);
    });
}

#[test]
fn decoder_panic_that_arrives_early_waits_for_its_turn() {
    bounded(|| {
        // One decoder, so the failure of 0 always arrives before the result of 1.
        let mut pipe = pipeline(1, 0);
        submit_two(&mut pipe);
        let next = pipe.take(1, ClassId::MONO_BEHAVIOUR).expect("a result");
        assert!(next.mesh.is_ok());
        let failed = pipe.take(0, ClassId::MONO_BEHAVIOUR).expect("a result");
        assert_decoder_panic(failed);
        assert_nothing_charged(&pipe);
    });
}

#[test]
fn encoder_panic_is_reported_with_its_path() {
    bounded(|| {
        let mut pipe = pipeline(0, 2);
        pipe.encode_bytes(5, PathBuf::from("panics"), vec![0; 3]);
        pipe.encode_bytes(6, PathBuf::from("later"), vec![0; 4]);
        let result = pipe.drain_encodes();
        assert_io(result, Path::new("panics"), "encoder panicked: boom");
        assert_eq!(pipe.encode_backlog, 0);
    });
}

#[test]
fn earlier_encode_error_wins_over_an_encoder_panic() {
    bounded(|| {
        let mut pipe = pipeline(0, 2);
        pipe.encode_bytes(5, PathBuf::from("panics"), vec![0; 3]);
        pipe.encode_bytes(2, PathBuf::from("fails"), vec![0; 4]);
        let result = pipe.drain_encodes();
        assert_io(result, Path::new("fails"), "disk full");
        assert_eq!(pipe.encode_backlog, 0);
    });
}

#[test]
fn dropping_the_pipeline_after_an_encoder_panic_returns() {
    bounded(|| {
        let mut pipe = pipeline(0, 2);
        pipe.encode_bytes(0, PathBuf::from("panics"), vec![0; 3]);
        drop(pipe);
    });
}

/// Fails the spawn after `limit` threads. Returns the error and how many bodies ran to their end.
fn fail_spawn_after(limit: usize) -> (PlayerError, usize) {
    bounded(move || {
        let finished = Arc::new(AtomicUsize::new(0));
        let mut started = 0;
        let result = Pipeline::with_spawner(
            Path::new("game_Data"),
            &ScriptLayouts::default(),
            None,
            |builder, body| {
                if started == limit {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::WouldBlock,
                        "no threads left",
                    ));
                }
                started += 1;
                let finished = finished.clone();
                builder.spawn(move || {
                    body();
                    finished.fetch_add(1, Ordering::SeqCst);
                })
            },
        );
        let error = result.err().expect("the spawn failure is returned");
        (error, finished.load(Ordering::SeqCst))
    })
}

fn assert_spawn_failure(limit: usize, text: &str) {
    let (error, finished) = fail_spawn_after(limit);
    assert_eq!(finished, limit);
    let PlayerError::Io { path, source } = error else {
        panic!("expected an I/O error");
    };
    assert_eq!(path, Path::new("game_Data"));
    assert_eq!(source.kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(source.to_string(), text);
}

#[test]
fn failed_decoder_spawn_stops_the_started_threads() {
    assert_spawn_failure(3, "cannot start thread decode-3: no threads left");
}

#[test]
fn failed_encoder_spawn_stops_the_started_threads() {
    assert_spawn_failure(8, "cannot start thread encode-0: no threads left");
}

#[test]
fn stopped_decoder_releases_large_script_charge() {
    let mut pipe = pipeline(0, 0);
    pipe.submit_in_flight(0, 0, ClassId::MONO_BEHAVIOUR, TRANSIENT_BYTE_BUDGET + 1);
    assert_ne!(pipe.large_script_total, 0);
    assert!(pipe.take(0, ClassId::MONO_BEHAVIOUR).is_none());
    assert_nothing_charged(&pipe);
}
