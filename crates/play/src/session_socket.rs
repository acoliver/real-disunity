//! Unix-domain JSON-lines session socket. One client at a time. Socket I/O runs on its
//! own thread and hands commands to the update thread through a channel; the update
//! loop never blocks on the socket.
//!
//! The socket thread reads one JSON `SessionCommand` per line, forwards it to the
//! update thread, and writes one JSON `SessionResult` per line from the reply channel.
//! Join follows a queued Quit reply. Every blocking operation checks for shutdown
//! between chunks or has a deadline, so even a stalled client cannot hold the driver.
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::session_protocol::{SessionCommand, SessionResult};

const POLL: Duration = Duration::from_millis(50);
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

pub(crate) struct SessionSocket {
    handle: Option<thread::JoinHandle<()>>,
    path: std::path::PathBuf,
    identity: (u64, u64),
    stop: Arc<AtomicBool>,
}

impl SessionSocket {
    /// Binds `path` and spawns the socket thread. `commands` carries commands to the
    /// update thread; `replies` carries results back to the client.
    pub(crate) fn listen(
        path: &Path,
        commands: Sender<SessionCommand>,
        replies: Receiver<SessionResult>,
    ) -> Result<Self, std::io::Error> {
        let listener = UnixListener::bind(path)?;
        let mut socket = Self {
            handle: None,
            path: path.to_path_buf(),
            identity: socket_identity(path)?,
            stop: Arc::new(AtomicBool::new(false)),
        };
        listener.set_nonblocking(true)?;
        let stopping = Arc::clone(&socket.stop);
        socket.handle = Some(thread::spawn(move || {
            serve(&listener, &commands, &replies, &stopping);
        }));
        Ok(socket)
    }

    /// The caller has queued the Quit result before joining.
    pub(crate) fn join(self) {
        drop(self);
    }
}

impl Drop for SessionSocket {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
        if socket_identity(&self.path).ok() == Some(self.identity) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

// The name can be reused while the session still holds its original listener.
fn socket_identity(path: &Path) -> std::io::Result<(u64, u64)> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() {
        return Err(std::io::Error::other("session path is no longer a socket"));
    }
    Ok((meta.dev(), meta.ino()))
}

fn serve(
    listener: &UnixListener,
    commands: &Sender<SessionCommand>,
    replies: &Receiver<SessionResult>,
    stop: &AtomicBool,
) {
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                thread::park_timeout(POLL);
            }
            Err(_) => return,
        }
    };
    if stop.load(Ordering::Acquire) {
        return;
    }
    let _ = handle_client(stream, commands, replies, stop);
}

fn handle_client(
    stream: UnixStream,
    commands: &Sender<SessionCommand>,
    replies: &Receiver<SessionResult>,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(POLL))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    while !stop.load(Ordering::Acquire) {
        // A timeout can fall inside a UTF-8 codepoint. Decode only complete lines.
        // Check stop between buffers even if a client never sends a newline.
        let bytes = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let eof = bytes.is_empty();
        let len = bytes
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| i + 1);
        line.extend_from_slice(&bytes[..len]);
        reader.consume(len);
        if eof || line.ends_with(b"\n") {
            let command = std::str::from_utf8(&line).map_err(std::io::Error::other)?;
            if process_line(command, &mut writer, commands, replies, stop)? == LineOutcome::Done
                || eof
            {
                break;
            }
            line.clear();
        }
    }
    Ok(())
}

#[derive(PartialEq)]
enum LineOutcome {
    Continue,
    Done,
}

fn process_line(
    line: &str,
    writer: &mut UnixStream,
    commands: &Sender<SessionCommand>,
    replies: &Receiver<SessionResult>,
    stop: &AtomicBool,
) -> std::io::Result<LineOutcome> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(LineOutcome::Continue);
    }
    let command: SessionCommand = match serde_json::from_str(trimmed) {
        Ok(command) => command,
        Err(error) => {
            write_result(
                writer,
                &SessionResult::error(0, 0, format!("invalid command: {error}")),
            )?;
            return Ok(LineOutcome::Continue);
        }
    };
    let is_quit = matches!(command, SessionCommand::Quit);
    if commands.send(command).is_err() {
        return Ok(LineOutcome::Done);
    }
    let Some(result) = wait_reply(writer, replies, stop) else {
        return Ok(LineOutcome::Done);
    };
    write_result(writer, &result)?;
    if is_quit {
        // The reply is flushed; do not wait for the client to close.
        return Ok(LineOutcome::Done);
    }
    Ok(LineOutcome::Continue)
}

fn wait_reply(
    client: &UnixStream,
    replies: &Receiver<SessionResult>,
    stop: &AtomicBool,
) -> Option<SessionResult> {
    while !stop.load(Ordering::Acquire) {
        match replies.recv_timeout(POLL) {
            Ok(result) => return Some(result),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if client_disconnected(client) {
                    return None;
                }
            }
        }
    }
    // A timeout may race the final send. Check the queue after observing stop.
    replies.try_recv().ok()
}

// Read EOF can mean the client is still waiting for its reply. Check for a full
// hangup without consuming any bytes of the next command.
fn client_disconnected(client: &UnixStream) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let mut fds = [PollFd::new(client, PollFlags::empty())];
    poll(&mut fds, Some(&Timespec::default())).is_ok() && fds[0].revents().contains(PollFlags::HUP)
}

fn write_result(writer: &mut UnixStream, result: &SessionResult) -> std::io::Result<()> {
    let mut line = serde_json::to_string(result).unwrap_or_else(|_| "{}".into());
    line.push('\n');
    let deadline = Instant::now() + WRITE_TIMEOUT;
    write_all_with_deadline(line.as_bytes(), deadline, |bytes, remaining| {
        writer.set_write_timeout(Some(remaining))?;
        writer.write(bytes)
    })?;
    writer.flush()
}

/// Writes all of `bytes` through `write`, which may write partially, return
/// zero, or fail. An `Interrupted` error retries against the same absolute
/// deadline. Returns the error from the first permanent failure, or
/// `WriteZero` if a write reports zero progress. `write` receives the
/// remaining bytes and the time left before the deadline.
fn write_all_with_deadline<F>(bytes: &[u8], deadline: Instant, mut write: F) -> std::io::Result<()>
where
    F: FnMut(&[u8], Duration) -> std::io::Result<usize>,
{
    let mut rest = bytes;
    while !rest.is_empty() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        match write(rest, remaining) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(written) => rest = &rest[written..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "session_socket_tests.rs"]
mod tests;
