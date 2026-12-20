//! Unix-domain JSON-lines session socket. One client at a time. Socket I/O runs on its
//! own thread and hands commands to the update thread through a channel; the update
//! loop never blocks on the socket.
//!
//! The socket thread reads one JSON `SessionCommand` per line, forwards it to the
//! update thread, and writes one JSON `SessionResult` per line from the reply channel.
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;

use worldrunner_session::{SessionCommand, SessionResult};

pub(crate) struct SessionSocket {
    handle: thread::JoinHandle<()>,
    path: std::path::PathBuf,
}

impl SessionSocket {
    /// Binds `path` and spawns the socket thread. `commands` carries commands to the
    /// update thread; `replies` carries results back to the client.
    pub(crate) fn listen(
        path: &Path,
        commands: Sender<SessionCommand>,
        replies: Receiver<SessionResult>,
    ) -> Result<Self, std::io::Error> {
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        let handle = thread::spawn(move || serve(listener, commands, replies));
        Ok(Self {
            handle,
            path: path.to_path_buf(),
        })
    }

    pub(crate) fn join(self) {
        let _ = self.handle.join();
        let _ = std::fs::remove_file(&self.path);
    }
}

fn serve(
    listener: UnixListener,
    commands: Sender<SessionCommand>,
    replies: Receiver<SessionResult>,
) {
    let Ok((stream, _)) = listener.accept() else {
        return;
    };
    let _ = handle_client(stream, commands, replies);
    let _ = listener;
}

fn handle_client(
    stream: UnixStream,
    commands: Sender<SessionCommand>,
    replies: Receiver<SessionResult>,
) -> std::io::Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let command: SessionCommand = match serde_json::from_str(trimmed) {
            Ok(command) => command,
            Err(error) => {
                write_result(
                    &mut writer,
                    &SessionResult::error(0, 0, format!("invalid command: {error}")),
                )?;
                continue;
            }
        };
        if commands.send(command).is_err() {
            return Ok(());
        }
        match replies.recv() {
            Ok(result) => write_result(&mut writer, &result)?,
            Err(_) => return Ok(()),
        }
    }
}

fn write_result(writer: &mut UnixStream, result: &SessionResult) -> std::io::Result<()> {
    let mut line = serde_json::to_string(result).unwrap_or_else(|_| "{}".into());
    line.push('\n');
    writer.write_all(line.as_bytes())?;
    writer.flush()
}

#[cfg(test)]
#[path = "session_socket_tests.rs"]
mod tests;
