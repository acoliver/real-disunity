//! Windowless end-to-end session runs over the socket: a prepared portable
//! fixture is played through `play_player_windowless_session` while this
//! module drives it as a client, sending `step`, `capture`, `ui_tree` and
//! `quit` JSON lines and reading one `SessionResult` per line.

use crate::GpuLaunch;
use crate::retained_driver::ui_tests::{fixture_config, fixture_turn};
use crate::session_protocol::{Condition, SessionCommand, SessionResult};
use crate::*;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

fn prepared(request: &str) -> (PreparedPlayer, tempfile::TempDir) {
    let data = tempfile::tempdir().unwrap();
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let prepared = PreparedPlayer {
        config: fixture_config(),
        request: root.join("csharp/PortableFixture").join(request),
        data: data.path().to_owned(),
        screen: None,
        gpu: GpuLaunch::default(),
    };
    (prepared, data)
}

fn window(size: [u32; 2]) -> PlayerWindow {
    PlayerWindow {
        title: "windowless session".into(),
        size,
        fixed_dt: Some(Duration::from_millis(16)),
        max_frames: None,
        capture_frames: BTreeSet::new(),
        capture_files: Vec::new(),
        keys: vec![],
        pointer_events: Vec::new(),
    }
}

fn spawn_session(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    path: std::path::PathBuf,
) -> std::thread::JoinHandle<Result<Vec<Capture>, PlayError>> {
    let config = prepared.config.clone();
    let request = prepared.request.clone();
    let data = prepared.data.clone();
    let gpu = prepared.gpu.clone();
    let window = window.clone();
    std::thread::spawn(move || {
        let prepared = PreparedPlayer {
            config,
            request,
            data,
            screen: None,
            gpu,
        };
        play_player_windowless_session(
            &prepared,
            &window,
            &path,
            Duration::from_nanos(1_000_000_000 / 60),
        )
    })
}

fn connect(path: &std::path::Path) -> UnixStream {
    let deadline = std::time::Instant::now() + Duration::from_mins(2);
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => return stream,
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => panic!(
                "the session socket never appeared at {}: {error}",
                path.display()
            ),
        }
    }
}

struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Client {
    fn send(&mut self, command: &SessionCommand) -> SessionResult {
        let mut line = serde_json::to_string(command).unwrap();
        line.push('\n');
        self.stream.write_all(line.as_bytes()).unwrap();
        self.stream.flush().unwrap();
        let mut text = String::new();
        self.reader
            .read_line(&mut text)
            .unwrap_or_else(|error| panic!("no reply to {command:?}: {error}"));
        assert!(
            !text.is_empty(),
            "the session closed without a reply to {command:?}"
        );
        serde_json::from_str(text.trim()).unwrap()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

fn client(path: &std::path::Path) -> Client {
    let stream = connect(path);
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let reader = BufReader::new(stream.try_clone().unwrap());
    Client { stream, reader }
}

#[test]
fn session_socket_steps_captures_lists_labels_and_quits() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 64]), socket.clone());
    let mut client = client(&socket);

    let stepped = client.send(&SessionCommand::Step { ticks: 3 });
    assert!(stepped.error.is_none(), "{stepped:?}");
    assert_eq!(stepped.tick, 3);

    let capture_path = dir.path().join("session-frame.png");
    let captured = client.send(&SessionCommand::Capture {
        path: capture_path.clone(),
    });
    assert!(captured.error.is_none(), "{captured:?}");
    assert_eq!(captured.tick, 3);
    assert_eq!(captured.frame, 2);
    assert!(capture_path.is_file(), "the capture was not written");

    let tree = client.send(&SessionCommand::UiTree);
    assert!(tree.error.is_none(), "{tree:?}");
    let labels: Vec<serde_json::Value> = tree
        .value
        .clone()
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    assert!(
        labels.iter().any(|label| label["text"] == "Waiting"),
        "the session fixture exposes its status label: {labels:?}"
    );
    assert!(
        labels.iter().any(|label| label["text"] == "Press"),
        "the session fixture exposes its button label: {labels:?}"
    );

    let quit = client.send(&SessionCommand::Quit);
    assert!(quit.error.is_none(), "{quit:?}");
    drop(client);
    let result = handle.join().unwrap();
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn quit_writes_the_last_result_then_closes_without_waiting_for_client_eof() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 64]), socket.clone());
    let mut client = client(&socket);
    let stepped = client.send(&SessionCommand::Step { ticks: 1 });
    let quit = client.send(&SessionCommand::Quit);
    let mut trailing = String::new();
    let eof = client.reader.read_line(&mut trailing);
    drop(client);
    handle.join().unwrap().unwrap();

    assert!(stepped.error.is_none(), "{stepped:?}");
    assert!(quit.error.is_none(), "{quit:?}");
    assert_eq!((quit.frame, quit.tick), (0, 1));
    assert_eq!(eof.expect("server must close after the quit reply"), 0);
    assert!(!socket.exists());
}

#[test]
fn disconnecting_the_only_client_ends_the_session_without_quit() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 64]), socket.clone());
    let mut client = client(&socket);
    let stepped = client.send(&SessionCommand::Step { ticks: 1 });
    assert!(stepped.error.is_none(), "{stepped:?}");
    drop(client);

    let (finished, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || finished.send(handle.join()).unwrap());
    result
        .recv_timeout(Duration::from_secs(30))
        .expect("Play kept running after its only client disconnected")
        .unwrap()
        .unwrap();
    assert!(!socket.exists());
}

#[test]
fn session_capture_matches_a_screen_capture_of_the_same_update() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("screen-count.fixture");

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 32]), socket.clone());
    let mut client = client(&socket);
    let stepped = client.send(&SessionCommand::Step { ticks: 3 });
    assert!(stepped.error.is_none(), "{stepped:?}");
    assert_eq!(stepped.tick, 3);
    let capture_path = dir.path().join("session-frame.png");
    let captured = client.send(&SessionCommand::Capture {
        path: capture_path.clone(),
    });
    assert!(captured.error.is_none(), "{captured:?}");
    assert_eq!(captured.tick, 3);
    assert_eq!(captured.frame, 2);
    let quit = client.send(&SessionCommand::Quit);
    assert!(quit.error.is_none(), "{quit:?}");
    drop(client);
    assert!(handle.join().unwrap().is_ok());

    let mut screen_window = window([64, 32]);
    screen_window.max_frames = Some(3);
    screen_window.capture_files = vec![(2, dir.path().join("screen-frame.png"))];
    let screen = play_player_windowless(&prepared, &screen_window).unwrap();
    assert_eq!(screen.len(), 1);
    assert_eq!(screen[0].frame, 2);

    let session_png = std::fs::read(&capture_path).unwrap();
    let screen_png = std::fs::read(dir.path().join("screen-frame.png")).unwrap();
    assert_eq!(
        session_png, screen_png,
        "the session capture differs from the --screen capture"
    );
}

#[test]
fn session_click_label_changes_the_status_label_text() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 64]), socket.clone());
    let mut client = client(&socket);

    let stepped = client.send(&SessionCommand::Step { ticks: 1 });
    assert!(stepped.error.is_none(), "{stepped:?}");

    let tree = client.send(&SessionCommand::UiTree);
    assert!(tree.error.is_none(), "{tree:?}");
    let labels: Vec<serde_json::Value> = tree
        .value
        .clone()
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    assert!(
        labels.iter().any(|label| label["text"] == "Waiting"),
        "the status label is in the tree: {labels:?}"
    );
    assert!(
        labels.iter().any(|label| label["text"] == "Press"),
        "the button label is in the tree: {labels:?}"
    );

    let clicked = client.send(&SessionCommand::ClickLabel {
        label: "Press".into(),
        nth: None,
    });
    assert!(clicked.error.is_none(), "{clicked:?}");

    let waited = client.send(&SessionCommand::RunUntil {
        condition: Condition::LabelPresent {
            label: "Clicked".into(),
        },
        timeout_ticks: 5,
    });
    assert!(waited.error.is_none(), "{waited:?}");
    let changed = client.send(&SessionCommand::UiTree);
    assert!(changed.error.is_none(), "{changed:?}");
    assert!(
        changed.value.unwrap().to_string().contains("Clicked"),
        "the status label changed after the click"
    );

    let quit = client.send(&SessionCommand::Quit);
    assert!(quit.error.is_none(), "{quit:?}");
    drop(client);
    assert!(handle.join().unwrap().is_ok());
}

#[test]
fn a_timed_out_label_wait_keeps_the_tree_and_capture_at_the_last_tick() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 64]), socket.clone());
    let mut client = client(&socket);
    let timeout = client.send(&SessionCommand::RunUntil {
        condition: Condition::LabelPresent {
            label: "missing".into(),
        },
        timeout_ticks: 2,
    });
    let tree = client.send(&SessionCommand::UiTree);
    let path = dir.path().join("after-timeout.png");
    let capture = client.send(&SessionCommand::Capture { path: path.clone() });
    let step = client.send(&SessionCommand::Step { ticks: 1 });
    let quit = client.send(&SessionCommand::Quit);
    drop(client);
    handle.join().unwrap().unwrap();

    assert_eq!(timeout.tick, 2);
    assert_eq!(
        timeout.error.as_deref(),
        Some("condition timed out: label_present:missing")
    );
    for reply in [&tree, &capture, &step, &quit] {
        assert!(reply.error.is_none(), "{reply:?}");
    }
    assert_eq!((tree.frame, tree.tick), (1, 2));
    assert!(
        tree.value
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|label| label["text"] == "Waiting")
    );
    assert_eq!((capture.frame, capture.tick), (1, 2));
    assert!(path.is_file());
    assert_eq!((step.frame, step.tick), (2, 3));
}

#[test]
fn a_wait_can_succeed_on_its_only_tick_and_resume_after_a_miss() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 64]), socket.clone());
    let mut client = client(&socket);
    let one_tick = |tick| SessionCommand::RunUntil {
        condition: Condition::TickReached { tick },
        timeout_ticks: 1,
    };

    let first = client.send(&one_tick(1));
    let held = client.send(&SessionCommand::UiTree);
    let missed = client.send(&one_tick(3));
    let resumed = client.send(&SessionCommand::Step { ticks: 1 });
    let last = client.send(&one_tick(4));
    let quit = client.send(&SessionCommand::Quit);
    drop(client);
    handle.join().unwrap().unwrap();

    for result in [&first, &held, &resumed, &last, &quit] {
        assert!(result.error.is_none(), "{result:?}");
    }
    assert_eq!((first.frame, first.tick), (0, 1));
    assert_eq!((held.frame, held.tick), (0, 1));
    assert_eq!((missed.frame, missed.tick), (1, 2));
    assert_eq!(
        missed.error.as_deref(),
        Some("condition timed out: tick_reached:3")
    );
    assert_eq!((resumed.frame, resumed.tick), (2, 3));
    assert_eq!((last.frame, last.tick), (3, 4));
    assert_eq!((quit.frame, quit.tick), (3, 4));
}
