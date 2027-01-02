//! Windowless end-to-end session runs over the socket: a prepared portable
//! fixture is played through `play_player_windowless_session` while this
//! module drives it as a client, sending `step`, `capture`, `ui_tree` and
//! `quit` JSON lines and reading one `SessionResult` per line.

#[path = "session_e2e_tests/capture_write_failure.rs"]
mod capture_write_failure;
#[path = "session_e2e_tests/late_scheduled_click.rs"]
mod late_scheduled_click;
#[path = "session_e2e_tests/several_scheduled_captures.rs"]
mod several_scheduled_captures;

use crate::GpuLaunch;
use crate::retained_driver::ui_tests::{fixture_config, fixture_turn};
use crate::session_protocol::{Condition, SessionCommand, SessionResult};
use crate::*;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;
use worldrunner_render_plan::{SceneDirection, SceneSun};
use worldrunner_scene_viewer::{
    RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick, RetainedUpdate,
};

/// Keeps the refusal the viewer reports, so a test can deliver it later.
#[derive(Default)]
struct HeldRefusal(Option<RetainedEvent>);

impl RetainedDriver for HeldRefusal {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        Ok(())
    }

    fn event(
        &mut self,
        _: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.0 = Some(event.clone());
        Ok(())
    }
}

/// Queues lit settings in `viewer`.
pub(crate) fn queue_settings(viewer: &mut RetainedHost) {
    let sun = SceneSun {
        direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
        irradiance_micro: 1_000_000,
    };
    let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
    viewer
        .apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
}

/// Queues settings and has `viewer` refuse them. Returns the refusal, which no driver has seen.
pub(crate) fn refuse_unseen(viewer: &mut RetainedHost) -> RetainedEvent {
    queue_settings(viewer);
    let mut held = HeldRefusal::default();
    viewer.refuse_settings_for_test(&mut held);
    held.0.expect("the viewer reports the refusal")
}

pub(crate) fn prepared(request: &str) -> (PreparedPlayer, tempfile::TempDir) {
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

pub(crate) fn window(size: [u32; 2]) -> PlayerWindow {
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
    let labels = tree.value.as_ref().unwrap().as_array().unwrap();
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
    let labels = tree.value.as_ref().unwrap().as_array().unwrap();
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

#[test]
fn a_window_capture_cannot_answer_the_clients_step_or_clock() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let local = dir.path().join("local.png");
    let mut scheduled = window([64, 64]);
    scheduled.capture_files.push((0, local.clone()));
    let handle = spawn_session(&prepared, &scheduled, socket.clone());
    let mut client = client(&socket);

    let stepped = client.send(&SessionCommand::Step { ticks: 2 });
    let clock = client.send(&SessionCommand::Clock);
    let quit = client.send(&SessionCommand::Quit);
    drop(client);
    handle.join().unwrap().unwrap();

    assert!(
        local.is_file(),
        "the scheduled capture must still be written"
    );
    for reply in [&stepped, &clock, &quit] {
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (1, 2), "{reply:?}");
    }
    assert!(clock.value.unwrap()["game_time"].is_number());
    assert!(quit.value.is_none());
}

#[test]
fn scheduled_keys_leave_socket_commands_in_order() {
    let mut scheduled = window([64, 64]);
    scheduled.keys.push(ScheduledKey {
        frame: 1,
        code: 97,
        pressed: true,
    });
    check_scheduled_input(&scheduled);
}

#[test]
fn a_scheduled_move_neither_clicks_nor_advances_the_session() {
    let mut scheduled = window([64, 64]);
    scheduled.pointer_events.push(ScheduledPointer {
        frame: 1,
        event: worldrunner_world_simulation::PointerEvent::Moved([32., 32.]),
    });
    check_scheduled_input(&scheduled);
}

fn check_scheduled_input(scheduled: &PlayerWindow) {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, scheduled, socket.clone());
    let mut client = client(&socket);
    let first = client.send(&SessionCommand::Clock);
    let stepped = client.send(&SessionCommand::Step { ticks: 2 });
    let tree = client.send(&SessionCommand::UiTree);
    let clock = client.send(&SessionCommand::Clock);
    let quit = client.send(&SessionCommand::Quit);
    drop(client);
    handle.join().unwrap().unwrap();

    assert_eq!((first.frame, first.tick), (0, 0));
    assert!(first.value.unwrap()["game_time"].is_number());
    for reply in [&stepped, &tree, &clock, &quit] {
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (1, 2));
    }
    let labels = tree.value.unwrap();
    assert!(
        labels
            .as_array()
            .unwrap()
            .iter()
            .any(|label| label["text"] == "Waiting")
    );
    assert!(clock.value.unwrap()["game_time"].is_number());
}

fn direct_input_session(check: impl FnOnce(&mut Client)) {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 64]), socket.clone());
    let mut client = client(&socket);
    let stepped = client.send(&SessionCommand::Step { ticks: 1 });
    assert!(stepped.error.is_none(), "{stepped:?}");
    assert_eq!((stepped.frame, stepped.tick), (0, 1));
    client
        .stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    check(&mut client);
    let quit = client.send(&SessionCommand::Quit);
    assert!(quit.error.is_none(), "{quit:?}");
    drop(client);
    handle.join().unwrap().unwrap();
    assert!(!socket.exists());
}

fn assert_unshifted_read_replies(client: &mut Client) {
    let clock = client.send(&SessionCommand::Clock);
    assert!(clock.error.is_none(), "{clock:?}");
    assert_eq!((clock.frame, clock.tick), (0, 1));
    assert!(
        clock
            .value
            .as_ref()
            .is_some_and(|value| value["game_time"].is_number())
    );

    let tree = client.send(&SessionCommand::UiTree);
    assert!(tree.error.is_none(), "{tree:?}");
    assert_eq!((tree.frame, tree.tick), (0, 1));
    assert!(tree.value.as_ref().is_some_and(serde_json::Value::is_array));

    let next = client.send(&SessionCommand::Step { ticks: 1 });
    assert!(next.error.is_none(), "{next:?}");
    assert_eq!((next.frame, next.tick), (1, 2));
}

#[test]
fn direct_key_replies_before_clock_ui_and_step_results() {
    direct_input_session(|client| {
        let reply = client.send(&SessionCommand::Key {
            name: "w".into(),
            action: crate::session_protocol::KeyAction::Tap,
        });
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (0, 1));
        assert_unshifted_read_replies(client);
    });
}

#[test]
fn direct_utf8_text_replies_before_clock_ui_and_step_results() {
    direct_input_session(|client| {
        let reply = client.send(&SessionCommand::Text {
            text: "café 🦀".into(),
        });
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (0, 1));
        assert_unshifted_read_replies(client);
    });
}

#[test]
fn direct_pointer_replies_before_clock_ui_and_step_results() {
    direct_input_session(|client| {
        let reply = client.send(&SessionCommand::Pointer { x: 12.5, y: 8.25 });
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (0, 1));
        assert_unshifted_read_replies(client);
    });
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("pointer.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 64]), socket.clone());
    let mut client = client(&socket);
    // The fixture checks the press and signed scroll on its first step, a held button
    // with no scroll on the second, and a release on the third.
    let step = r#"{"command":"step","ticks":1}"#;
    let invalid = r#"{"command":"button","button":"sideways","action":"down"}"#;
    let commands = [
        (r#"{"command":"pointer","x":20,"y":10}"#, 0_u64),
        (r#"{"command":"button","button":"left","action":"down"}"#, 0),
        (r#"{"command":"wheel","dx":1.5,"dy":-2.0}"#, 0),
        (step, 1),
        (r#"{"command":"pointer","x":21,"y":10}"#, 1),
        (step, 2),
        (r#"{"command":"button","button":"left","action":"up"}"#, 2),
        (step, 3),
        (invalid, 3),
        (r#"{"command":"clock"}"#, 3),
    ];
    let exchange = |client: &mut Client| -> std::io::Result<_> {
        let mut replies = Vec::<SessionResult>::new();
        for (line, _) in commands {
            // Collect both input errors before deciding whether the fixture can step.
            if line == step && replies.iter().any(|reply| reply.error.is_some()) {
                break;
            }
            writeln!(client.stream, "{line}")?;
            let mut text = String::new();
            client.reader.read_line(&mut text)?;
            replies.push(serde_json::from_str(&text)?);
        }
        let quit = client.send(&SessionCommand::Quit);
        let trailing = client.reader.read_line(&mut String::new())?;
        Ok((replies, quit, trailing))
    };
    let response = exchange(&mut client);
    drop(client);
    handle.join().unwrap().unwrap();
    let (replies, quit, trailing) = response.unwrap();
    assert_eq!(trailing, 0, "extra reply after quit");
    assert!(quit.error.is_none() && quit.value.is_none(), "{quit:?}");
    assert_eq!(
        replies.len(),
        commands.len(),
        "drag or wheel refused: {replies:?}"
    );
    assert_eq!((quit.frame, quit.tick), (2, 3));
    assert!(!socket.exists());
    for ((line, tick), reply) in commands.into_iter().zip(replies) {
        let error = (line == invalid).then_some("unknown pointer button `sideways`");
        assert_eq!(reply.error.as_deref(), error, "{line}: {reply:?}");
        assert_eq!((reply.frame, reply.tick), (tick.saturating_sub(1), tick));
        if line == r#"{"command":"clock"}"# {
            assert!(reply.value.unwrap()["game_time"].is_number());
        } else {
            assert!(reply.value.is_none(), "{line}: {reply:?}");
        }
    }
}

#[test]
fn direct_coordinate_click_changes_the_visible_status_label() {
    direct_input_session(|client| {
        let reply = client.send(&SessionCommand::Click {
            x: 32.0,
            y: 32.0,
            button: "left".into(),
        });
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (0, 1));
        // Press and release each need their own update after the acknowledgement.
        let clock = client.send(&SessionCommand::Clock);
        assert!(clock.error.is_none(), "{clock:?}");
        assert_eq!((clock.frame, clock.tick), (2, 3));
        assert!(clock.value.unwrap()["game_time"].is_number());
        let waited = client.send(&SessionCommand::RunUntil {
            condition: Condition::LabelPresent {
                label: "Clicked".into(),
            },
            timeout_ticks: 5,
        });
        assert!(waited.error.is_none(), "{waited:?}");
        let tree = client.send(&SessionCommand::UiTree);
        assert!(tree.error.is_none(), "{tree:?}");
        assert!(tree.value.unwrap().to_string().contains("Clicked"));
    });
}

#[test]
fn unknown_direct_key_replies_with_error_and_keeps_session_usable() {
    direct_input_session(|client| {
        let reply = client.send(&SessionCommand::Key {
            name: "not-a-key".into(),
            action: crate::session_protocol::KeyAction::Down,
        });
        assert_eq!(reply.error.as_deref(), Some("unknown key `not-a-key`"));
        assert_eq!((reply.frame, reply.tick), (0, 1));
        assert_unshifted_read_replies(client);
    });
}

#[test]
fn unknown_direct_button_replies_with_error_and_keeps_session_usable() {
    direct_input_session(|client| {
        let reply = client.send(&SessionCommand::Click {
            x: 6.0,
            y: 9.0,
            button: "sideways".into(),
        });
        assert_eq!(
            reply.error.as_deref(),
            Some("unknown pointer button `sideways`")
        );
        assert_eq!((reply.frame, reply.tick), (0, 1));
        assert_unshifted_read_replies(client);
    });
}

#[test]
fn a_window_frame_limit_does_not_close_the_session_before_its_reply() {
    let mut scheduled = window([64, 64]);
    scheduled.max_frames = Some(1);
    check_scheduled_input(&scheduled);
}

#[test]
fn an_initial_capture_cannot_consume_the_scheduled_first_frame() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("screen-count.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let initial = dir.path().join("initial.png");
    let first = dir.path().join("first.png");
    let mut scheduled = window([64, 32]);
    scheduled.capture_files.push((0, first.clone()));
    let handle = spawn_session(&prepared, &scheduled, socket.clone());
    let mut client = client(&socket);
    let early = client.send(&SessionCommand::Capture {
        path: initial.clone(),
    });
    assert!(!first.exists(), "no game update has run yet");
    assert!(!initial.exists());
    assert_eq!(
        early.error.as_deref(),
        Some("capture requires a completed update")
    );
    let step = client.send(&SessionCommand::Step { ticks: 1 });
    let capture = client.send(&SessionCommand::Capture {
        path: initial.clone(),
    });
    let quit = client.send(&SessionCommand::Quit);
    drop(client);
    handle.join().unwrap().unwrap();
    for reply in [&step, &capture, &quit] {
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (0, 1));
    }
    assert_eq!(
        std::fs::read(first).unwrap(),
        std::fs::read(initial).unwrap()
    );
}

#[test]
fn a_session_returns_the_scheduled_capture_after_the_window_limit() {
    let mut scheduled = window([64, 32]);
    scheduled.max_frames = Some(1);
    scheduled.capture_frames.insert(0);
    check_session_capture(&scheduled, 0);
}

#[test]
fn quitting_reports_a_missing_scheduled_file_after_the_quit_reply() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let mut scheduled = window([64, 64]);
    scheduled
        .capture_files
        .push((3, dir.path().join("late.png")));
    let handle = spawn_session(&prepared, &scheduled, socket.clone());
    let mut client = client(&socket);
    let quit = client.send(&SessionCommand::Quit);
    drop(client);
    assert!(quit.error.is_none());
    let Err(error) = handle.join().unwrap() else {
        panic!("missing scheduled file");
    };
    assert!(error.to_string().contains("frame 3 to"), "{error}");
    assert!(error.to_string().contains("late.png"));
    assert!(!socket.exists());
}

#[test]
fn rejected_text_does_not_close_the_session() {
    direct_input_session(|client| {
        let reply = client.send(&SessionCommand::Text {
            text: "é".repeat(32769),
        });
        assert!(reply.error.is_some());
        assert_unshifted_read_replies(client);
    });
}

#[test]
fn a_finite_max_frames_session_delivers_a_frame_one_capture_and_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let scheduled_png = dir.path().join("scheduled.png");
    let mut scheduled = window([64, 32]);
    scheduled.max_frames = Some(1);
    scheduled.capture_files.push((1, scheduled_png.clone()));
    scheduled.pointer_events.push(ScheduledPointer {
        frame: 1,
        event: worldrunner_world_simulation::PointerEvent::Moved([32., 16.]),
    });
    check_session_capture(&scheduled, 1);
    assert!(scheduled_png.is_file());
}

fn check_session_capture(scheduled: &PlayerWindow, frame: u64) {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("screen-count.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let ticks = frame + 1;
    let handle = spawn_session(&prepared, scheduled, socket.clone());
    let mut client = client(&socket);
    let step = client.send(&SessionCommand::Step { ticks });
    let clock = client.send(&SessionCommand::Clock);
    let quit = client.send(&SessionCommand::Quit);
    drop(client);
    let captures = handle.join().unwrap().unwrap();
    assert_eq!(captures.len(), 1);
    assert_eq!(captures[0].frame, frame);
    for reply in [&step, &clock, &quit] {
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (frame, ticks), "{reply:?}");
    }
    assert!(clock.value.unwrap()["game_time"].is_number());
    assert!(quit.value.is_none());
    assert!(!socket.exists());
}

#[test]
fn a_session_rejects_invalid_positions_even_past_the_window_limit() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let mut scheduled = window([64, 64]);
    scheduled.max_frames = Some(1);
    scheduled.pointer_events.push(ScheduledPointer {
        frame: 1,
        event: worldrunner_world_simulation::PointerEvent::Moved([f64::NAN, 32.]),
    });
    let Err(error) = crate::retained_driver::start_driver_for_session(&prepared, &scheduled) else {
        panic!("an invalid scheduled pointer was accepted");
    };
    assert!(
        error
            .to_string()
            .contains("pointer event at frame 1 is invalid"),
        "{error}"
    );
}
