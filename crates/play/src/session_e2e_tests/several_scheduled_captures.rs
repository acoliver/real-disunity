use super::*;

#[test]
fn a_session_writes_every_scheduled_capture_at_its_own_frame() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("screen-count.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let files = [(0, "first.png"), (2, "third.png"), (2, "third-copy.png")]
        .map(|(frame, name)| (frame, dir.path().join(name)));
    let mut scheduled = window([64, 32]);
    scheduled.capture_files = files.to_vec();
    let handle = spawn_session(&prepared, &scheduled, socket.clone());
    let mut client = client(&socket);

    let step = client.send(&SessionCommand::Step { ticks: 3 });
    let clock = client.send(&SessionCommand::Clock);
    let quit = client.send(&SessionCommand::Quit);
    drop(client);
    let captures = handle.join().unwrap().unwrap();

    for reply in [&step, &clock, &quit] {
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (2, 3), "{reply:?}");
    }
    let frames: Vec<_> = captures.iter().map(|capture| capture.frame).collect();
    assert_eq!(frames, [0, 2]);
    for (frame, file) in &files {
        let expected = dir.path().join("expected.png");
        let capture = captures.iter().find(|capture| capture.frame == *frame);
        capture.unwrap().write_png(&expected).unwrap();
        assert_eq!(
            std::fs::read(file).unwrap(),
            std::fs::read(&expected).unwrap(),
            "{} does not hold frame {frame}",
            file.display()
        );
    }
}
