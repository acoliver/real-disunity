//! The socket thread forwards commands to the update thread and writes results back,
//! one JSON line each, without the update loop reading the socket.

use super::*;
use crate::session_protocol::{SessionCommand, SessionResult};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc;
use std::time::Duration;

fn finishes_within(timeout: Duration, operation: impl FnOnce() + Send + 'static) -> bool {
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::spawn(move || {
        operation();
        let _ = done_tx.send(());
    });
    done_rx.recv_timeout(timeout).is_ok()
}

fn join_within(socket: SessionSocket, timeout: Duration) -> bool {
    finishes_within(timeout, move || socket.join())
}

fn write_line(client: &mut UnixStream, line: &[u8]) {
    client.write_all(line).unwrap();
    client.flush().unwrap();
}

fn read_result(client: &UnixStream) -> SessionResult {
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(client.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    serde_json::from_str(line.trim()).unwrap()
}

#[test]
fn write_loop_retries_interrupted_and_writes_short_counts() {
    let payload = b"hello";
    let mut written = Vec::new();
    let mut attempts = 0usize;
    write_all_with_deadline(
        payload,
        Instant::now() + Duration::from_secs(2),
        |rest, _remaining| {
            attempts += 1;
            if matches!(attempts, 1 | 3) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let count = rest.len().min(2);
            written.extend_from_slice(&rest[..count]);
            Ok(count)
        },
    )
    .unwrap();
    assert_eq!(written, payload);
    assert_eq!(attempts, 5);
}

#[test]
fn write_loop_reports_zero_and_permanent_errors() {
    let deadline = Instant::now() + Duration::from_secs(2);
    let zero = write_all_with_deadline(b"x", deadline, |_, _| Ok(0));
    assert_eq!(zero.unwrap_err().kind(), std::io::ErrorKind::WriteZero);
    let broken = write_all_with_deadline(b"x", deadline, |_, _| {
        Err(std::io::ErrorKind::BrokenPipe.into())
    });
    assert_eq!(broken.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
}

#[test]
fn a_command_line_is_forwarded_and_the_reply_line_is_written_back() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands_tx, commands_rx) = mpsc::channel();
    let (replies_tx, replies_rx) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands_tx, replies_rx).unwrap();

    let mut client = UnixStream::connect(&path).unwrap();
    client
        .write_all(b"{\"command\":\"step\",\"ticks\":3}\n")
        .unwrap();
    client.flush().unwrap();

    let command = commands_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(command, SessionCommand::Step { ticks: 3 });
    replies_tx
        .send(SessionResult::ok(3, 3, 0.05, 0.05, 0.05, None))
        .unwrap();

    let result = read_result(&client);
    assert_eq!((result.frame, result.tick), (3, 3));
    assert!(result.error.is_none());

    drop(client);
    assert!(join_within(socket, Duration::from_secs(2)));
}

#[test]
fn quit_reply_flushes_and_join_completes_without_client_close() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands_tx, commands_rx) = mpsc::channel();
    let (replies_tx, replies_rx) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands_tx, replies_rx).unwrap();

    let mut client = UnixStream::connect(&path).unwrap();
    write_line(&mut client, b"{\"command\":\"quit\"}\n");
    assert_eq!(commands_rx.recv().unwrap(), SessionCommand::Quit);
    replies_tx
        .send(SessionResult::ok(7, 7, 0.1, 0.1, 0.1, None))
        .unwrap();

    let result = read_result(&client);
    assert_eq!((result.frame, result.tick), (7, 7));

    // Client stays open: join must complete after the flushed reply.
    assert!(
        join_within(socket, Duration::from_secs(2)),
        "join hung after Quit reply"
    );
    assert!(!path.exists(), "socket path should be removed");
    drop(client);
}

#[test]
fn driver_error_stops_socket_without_client_close_or_outstanding_reply() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands_tx, commands_rx) = mpsc::channel();
    let (replies_tx, replies_rx) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands_tx, replies_rx).unwrap();

    let mut client = UnixStream::connect(&path).unwrap();
    write_line(&mut client, b"{\"command\":\"step\",\"ticks\":1}\n");
    assert_eq!(
        commands_rx.recv().unwrap(),
        SessionCommand::Step { ticks: 1 }
    );
    drop(commands_rx);
    // No reply is sent: driver error ends the session. Join must not await
    // the outstanding reply or a client close.
    assert!(
        join_within(socket, Duration::from_secs(2)),
        "join hung on outstanding reply after driver error"
    );
    assert!(!path.exists(), "socket path should be removed");
    drop(client);
    drop(replies_tx);
}

#[test]
fn watchdog_drop_stops_socket_before_any_client_connects() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands_tx, _commands_rx) = mpsc::channel();
    let (replies_tx, replies_rx) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands_tx, replies_rx).unwrap();
    drop(replies_tx);
    // Watchdog drops its reply sender before any client connects. Join must
    // not wait in accept, and must not race a drop while accepting.
    assert!(
        join_within(socket, Duration::from_secs(2)),
        "join hung waiting for a client after watchdog drop"
    );
    assert!(!path.exists(), "socket path should be removed");
}

#[test]
fn watchdog_drop_stops_blocked_line_read_without_client_close() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands_tx, commands_rx) = mpsc::channel();
    let (replies_tx, replies_rx) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands_tx, replies_rx).unwrap();

    let mut client = UnixStream::connect(&path).unwrap();
    // Complete one real exchange first so the socket thread is in the
    // connected reader, not still in accept.
    write_line(&mut client, b"{\"command\":\"step\",\"ticks\":1}\n");
    assert_eq!(
        commands_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        SessionCommand::Step { ticks: 1 }
    );
    replies_tx
        .send(SessionResult::ok(1, 1, 0.05, 0.05, 0.05, None))
        .unwrap();
    assert_eq!(read_result(&client).tick, 1);
    // The reader is now blocked on the next line. Dropping the watchdog
    // reply sender must stop it without a client close.
    drop(replies_tx);
    assert!(
        join_within(socket, Duration::from_secs(2)),
        "join hung on a blocked line read after watchdog drop"
    );
    assert!(!path.exists(), "socket path should be removed");
    drop(client);
}

#[test]
fn ordinary_operation_keeps_partial_input_for_the_next_line() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands_tx, commands_rx) = mpsc::channel();
    let (replies_tx, replies_rx) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands_tx, replies_rx).unwrap();

    let mut client = UnixStream::connect(&path).unwrap();
    // Split one command across two writes: the partial bytes must be kept.
    write_line(&mut client, b"{\"command\":\"step\",\"ticks\":");
    write_line(&mut client, b"2}\n");
    assert_eq!(
        commands_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        SessionCommand::Step { ticks: 2 }
    );
    replies_tx
        .send(SessionResult::ok(2, 2, 0.05, 0.05, 0.05, None))
        .unwrap();
    assert_eq!(read_result(&client).tick, 2);

    drop(client);
    assert!(join_within(socket, Duration::from_secs(2)));
    assert!(!path.exists());
}

#[test]
fn dropping_the_session_cancels_an_outstanding_reply_and_unlinks_the_path() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands, inbox) = mpsc::channel();
    let (_replies, results) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands, results).unwrap();
    let mut client = UnixStream::connect(&path).unwrap();
    let limit = Duration::from_secs(2);
    client.set_read_timeout(Some(limit)).unwrap();
    write_line(&mut client, b"{\"command\":\"step\",\"ticks\":1}\n");
    assert_eq!(
        inbox.recv_timeout(limit).unwrap(),
        SessionCommand::Step { ticks: 1 }
    );
    assert!(
        finishes_within(limit, move || drop(socket)),
        "drop hung with an outstanding reply"
    );
    assert!(!path.exists(), "drop must unlink the socket");
    assert_eq!(
        inbox.recv_timeout(limit),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert_eq!(
        BufReader::new(client)
            .read_line(&mut String::new())
            .unwrap(),
        0
    );
}

#[test]
fn a_client_that_stops_reading_a_reply_cannot_hold_the_session_open() {
    use std::io::Read;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands, results).unwrap();
    let mut client = UnixStream::connect(&path).unwrap();
    let limit = Duration::from_secs(3);
    client.set_read_timeout(Some(limit)).unwrap();
    write_line(&mut client, b"{\"command\":\"ui_tree\"}\n");
    assert_eq!(inbox.recv_timeout(limit).unwrap(), SessionCommand::UiTree);
    replies
        .send(SessionResult::error(0, 0, "x".repeat(4 * 1024 * 1024)))
        .unwrap();
    // Observe the start of a response larger than the socket buffer, then stop reading.
    let mut first = [0];
    client.read_exact(&mut first).unwrap();
    assert_eq!(first, *b"{");
    assert!(join_within(socket, limit), "join hung during a write");
    assert!(!path.exists());
}

#[test]
fn joining_immediately_after_sending_the_quit_result_preserves_the_reply() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands, results).unwrap();
    let mut client = UnixStream::connect(&path).unwrap();
    let limit = Duration::from_secs(2);
    client.set_read_timeout(Some(limit)).unwrap();
    write_line(&mut client, b"{\"command\":\"quit\"}\n");
    assert_eq!(inbox.recv_timeout(limit).unwrap(), SessionCommand::Quit);
    // Keep send and join adjacent: starting a new thread between them can mask the race.
    assert!(
        finishes_within(limit, move || {
            replies
                .send(SessionResult::ok(8, 9, 0.1, 0.1, 0.1, None))
                .unwrap();
            socket.join();
        }),
        "join hung immediately after sending the Quit result"
    );
    let mut line = String::new();
    let mut reader = BufReader::new(client);
    assert!(
        reader.read_line(&mut line).unwrap() > 0,
        "lost the Quit reply during join"
    );
    let reply: SessionResult = serde_json::from_str(&line).unwrap();
    assert_eq!((reply.frame, reply.tick), (8, 9));
    assert_eq!(reader.read_line(&mut line).unwrap(), 0);
    assert!(!path.exists());
}

#[test]
fn a_timeout_in_the_middle_of_a_unicode_command_keeps_the_complete_line() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands, results).unwrap();
    let mut client = UnixStream::connect(&path).unwrap();
    let limit = Duration::from_secs(2);
    client.set_read_timeout(Some(limit)).unwrap();
    write_line(&mut client, b"{\"command\":\"text\",\"text\":\"\xc3");
    assert_eq!(
        inbox.recv_timeout(Duration::from_millis(250)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    write_line(&mut client, b"\xa9\"}\n");
    assert_eq!(
        inbox.recv_timeout(limit).unwrap(),
        SessionCommand::Text { text: "é".into() }
    );
    replies
        .send(SessionResult::ok(1, 1, 0.1, 0.1, 0.1, None))
        .unwrap();
    assert_eq!(read_result(&client).tick, 1);
    drop(socket);
    assert!(!path.exists());
}

#[test]
fn disconnect_during_a_long_step_releases_the_inbox_without_a_reply() {
    for completed in [0, 2] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.sock");
        let (commands, inbox) = mpsc::channel();
        let (replies, results) = mpsc::channel();
        let socket = SessionSocket::listen(&path, commands, results).unwrap();
        let mut client = UnixStream::connect(&path).unwrap();
        let limit = Duration::from_secs(2);
        for tick in 1..=completed {
            write_line(&mut client, b"{\"command\":\"step\",\"ticks\":1}\n");
            assert_eq!(
                inbox.recv_timeout(limit).unwrap(),
                SessionCommand::Step { ticks: 1 }
            );
            replies
                .send(SessionResult::ok(tick - 1, tick, 0., 0., 0., None))
                .unwrap();
            assert_eq!(read_result(&client).tick, tick);
        }
        write_line(
            &mut client,
            b"{\"command\":\"step\",\"ticks\":1000000000}\n",
        );
        assert_eq!(
            inbox.recv_timeout(limit).unwrap(),
            SessionCommand::Step {
                ticks: 1_000_000_000
            }
        );
        drop(client);
        // The driver still owns the reply channel and has not finished the step.
        assert_eq!(
            inbox.recv_timeout(limit),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(join_within(socket, limit));
        assert!(!path.exists());
        drop(replies);
    }
}

#[test]
fn closing_only_the_write_end_preserves_the_pending_reply() {
    for command in [SessionCommand::Step { ticks: 2 }, SessionCommand::Quit] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.sock");
        let (commands, inbox) = mpsc::channel();
        let (replies, results) = mpsc::channel();
        let socket = SessionSocket::listen(&path, commands, results).unwrap();
        let mut client = UnixStream::connect(&path).unwrap();
        writeln!(client, "{}", serde_json::to_string(&command).unwrap()).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let limit = Duration::from_secs(2);
        assert_eq!(inbox.recv_timeout(limit).unwrap(), command);
        assert_eq!(
            inbox.recv_timeout(POLL * 3),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        replies
            .send(SessionResult::ok(1, 2, 0., 0., 0., None))
            .unwrap();
        let result = read_result(&client);
        assert_eq!((result.frame, result.tick), (1, 2));
        assert!(join_within(socket, limit));
        assert!(!path.exists());
    }
}

#[test]
fn session_path_failed_bind_keeps_existing_regular_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    std::fs::write(&path, b"keep me").unwrap();
    let (commands, _inbox) = mpsc::channel();
    let (_replies, results) = mpsc::channel();
    let Err(error) = SessionSocket::listen(&path, commands, results) else {
        panic!("bind over an existing file must fail");
    };
    assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
    assert_eq!(std::fs::read(&path).unwrap(), b"keep me");
}

#[test]
fn session_path_failed_bind_keeps_active_listener_usable() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let original = UnixListener::bind(&path).unwrap();
    let (commands, _inbox) = mpsc::channel();
    let (_replies, results) = mpsc::channel();
    let Err(error) = SessionSocket::listen(&path, commands, results) else {
        panic!("bind over an active listener must fail");
    };
    assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
    original.set_nonblocking(true).unwrap();
    let _client = UnixStream::connect(&path).unwrap();
    original.accept().unwrap();
}

#[test]
fn session_path_drop_keeps_replaced_regular_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands, _inbox) = mpsc::channel();
    let (_replies, results) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands, results).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, b"replacement").unwrap();
    drop(socket);
    assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
}

#[test]
fn session_path_drop_keeps_replaced_listener() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.sock");
    let (commands, _inbox) = mpsc::channel();
    let (_replies, results) = mpsc::channel();
    let socket = SessionSocket::listen(&path, commands, results).unwrap();
    std::fs::remove_file(&path).unwrap();
    let replacement = UnixListener::bind(&path).unwrap();
    drop(socket);
    replacement.set_nonblocking(true).unwrap();
    let _client = UnixStream::connect(&path).unwrap();
    replacement.accept().unwrap();
}
