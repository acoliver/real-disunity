use super::*;
use worldrunner_world_simulation::{PointerButton, PointerEvent};

fn check_status(client: &mut Client, ticks: u64, tick: u64, expected: &str) {
    let step = client.send(&SessionCommand::Step { ticks });
    let tree = client.send(&SessionCommand::UiTree);
    let clock = client.send(&SessionCommand::Clock);
    for reply in [&step, &tree, &clock] {
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (tick - 1, tick), "{reply:?}");
    }
    assert!(step.value.is_none());
    assert!(clock.value.unwrap()["game_time"].is_number());
    let labels = tree.value.unwrap();
    let texts: Vec<_> = labels
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|label| label["text"].as_str())
        .collect();
    assert!(texts.contains(&"Press"), "missing button: {texts:?}");
    assert!(texts.contains(&expected), "expected {expected}: {texts:?}");
    assert!(!(texts.contains(&"Waiting") && texts.contains(&"Clicked")));
}

#[test]
fn a_scheduled_click_beyond_max_frames_changes_the_status_label() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let mut scheduled = window([64, 64]);
    scheduled.max_frames = Some(1);
    scheduled.pointer_events.push(ScheduledPointer {
        frame: 1,
        event: PointerEvent::Moved([32., 32.]),
    });
    scheduled.pointer_events.push(ScheduledPointer {
        frame: 1,
        event: PointerEvent::Button {
            button: PointerButton::Left,
            pressed: true,
        },
    });
    scheduled.pointer_events.push(ScheduledPointer {
        frame: 2,
        event: PointerEvent::Button {
            button: PointerButton::Left,
            pressed: false,
        },
    });
    let handle = spawn_session(&prepared, &scheduled, socket.clone());
    let mut client = client(&socket);

    check_status(&mut client, 1, 1, "Waiting");
    check_status(&mut client, 2, 3, "Clicked");

    let quit = client.send(&SessionCommand::Quit);
    assert!(quit.error.is_none(), "{quit:?}");
    assert_eq!((quit.frame, quit.tick), (2, 3));
    assert!(quit.value.is_none());
    assert_eq!(client.reader.read_line(&mut String::new()).unwrap(), 0);
    drop(client);
    handle.join().unwrap().unwrap();
    assert!(!socket.exists());
}
