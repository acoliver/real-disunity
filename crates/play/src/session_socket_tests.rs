//! The socket thread forwards commands to the update thread and writes results back,
//! one JSON line each, without the update loop reading the socket.

use super::*;
use crate::session_protocol::{SessionCommand, SessionResult};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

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

    let command = commands_rx.recv().unwrap();
    assert_eq!(command, SessionCommand::Step { ticks: 3 });
    replies_tx
        .send(SessionResult::ok(3, 3, 0.05, 0.05, 0.05, None))
        .unwrap();

    let mut reader = BufReader::new(client.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let result: SessionResult = serde_json::from_str(line.trim()).unwrap();
    assert_eq!((result.frame, result.tick), (3, 3));
    assert!(result.error.is_none());

    drop(reader);
    drop(client);
    socket.join();
}
