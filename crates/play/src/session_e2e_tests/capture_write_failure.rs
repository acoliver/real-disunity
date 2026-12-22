use super::*;

#[test]
fn a_capture_to_a_missing_parent_reports_an_error_and_ends_the_session() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("session.sock");
    let handle = spawn_session(&prepared, &window([64, 64]), socket.clone());
    let mut client = client(&socket);

    let stepped = client.send(&SessionCommand::Step { ticks: 3 });
    assert!(stepped.error.is_none(), "{stepped:?}");
    assert_eq!((stepped.frame, stepped.tick), (2, 3));

    let path = dir.path().join("missing").join("frame.png");
    let failed = client.send(&SessionCommand::Capture { path: path.clone() });
    assert_eq!((failed.frame, failed.tick), (2, 3), "{failed:?}");
    assert!(failed.value.is_none(), "{failed:?}");
    let error = failed.error.as_deref().unwrap_or_else(|| {
        panic!("a capture to a missing parent must not report success: {failed:?}")
    });
    assert!(
        error.contains(&path.display().to_string()),
        "the error must name the capture path: {error}"
    );
    assert!(
        error.contains("frame 2"),
        "the error must name the capture frame: {error}"
    );
    assert_eq!(
        client.reader.read_line(&mut String::new()).unwrap(),
        0,
        "the session must close after the failed capture"
    );
    drop(client);
    let Err(player_error) = handle.join().unwrap() else {
        panic!("a failed capture write must fail the player run");
    };
    assert!(
        player_error
            .to_string()
            .contains(&path.display().to_string()),
        "the player error must name the capture path: {player_error}"
    );
    assert!(
        player_error.to_string().contains(error),
        "the player error must carry the socket error: {player_error} vs {error}"
    );
    assert!(!path.exists());
    assert!(!socket.exists());
}
