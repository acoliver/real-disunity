//! The render thread: the owner of the renderer's recording work.
//!
//! The state the thread works on is built on the thread, so it never has to be `Send`. Main sends
//! `Message`s through an ordered channel with room for one queued message behind the one being
//! worked on. `Drain` is acknowledged once everything before it has been worked on, and `Shutdown`
//! drops whatever is still queued (settling its receipts as cancelled) and ends the thread.

mod drain;
pub(crate) mod frame;
#[cfg(test)]
pub(crate) mod gate;
pub(crate) mod remote;
#[cfg(test)]
mod tests;

pub use drain::RenderDrain;

use crate::{
    ViewerError,
    cpu_profile::{CpuProfile, SpanBatch, WorkerSpans},
};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
};
use std::thread::JoinHandle;

/// What main asks of the thread, in order.
pub(crate) enum Message<P> {
    /// One frame's work.
    Frame(P),
    /// Acknowledges once every earlier message has been worked on.
    Drain(SyncSender<()>),
    /// Ends the thread after the message being worked on.
    Shutdown,
}

/// What the thread hands back for one frame, with the spans it recorded.
pub(crate) struct Finished<R> {
    pub(crate) result: R,
    pub(crate) spans: SpanBatch,
}

/// Why a frame could not be queued.
pub(crate) enum Queued<P> {
    Sent,
    /// A frame is already queued behind the one being worked on; the packet comes back.
    Full(P),
}

/// Progress of messages through the thread, shared with the drain handle.
pub(crate) struct Progress {
    /// Messages sent to the thread.
    sent: u64,
    /// Messages the thread has worked on.
    done: u64,
    /// Whether the thread has ended.
    ended: bool,
}

pub(crate) struct RenderThread<P, R> {
    messages: Option<SyncSender<Message<P>>>,
    finished: Receiver<Finished<R>>,
    closing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    progress: Arc<(Mutex<Progress>, Condvar)>,
}

impl<P: Send + 'static, R: Send + 'static> RenderThread<P, R> {
    /// Builds the state with `build` on the new thread and works each frame on it with `work`.
    ///
    /// # Errors
    /// Returns the error `build` returned, or fails when the thread cannot start.
    pub(crate) fn spawn<S: 'static>(
        build: impl FnOnce() -> Result<S, ViewerError> + Send + 'static,
        work: impl Fn(&mut S, P) -> R + Send + 'static,
    ) -> Result<Self, ViewerError> {
        let (messages, inbox) = mpsc::sync_channel::<Message<P>>(1);
        let (outbox, finished) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel::<Result<(), ViewerError>>(1);
        let closing = Arc::new(AtomicBool::new(false));
        let progress = Arc::new((
            Mutex::new(Progress {
                sent: 0,
                done: 0,
                ended: false,
            }),
            Condvar::new(),
        ));
        let spans = CpuProfile::worker();
        let thread = std::thread::Builder::new()
            .name("render".into())
            .spawn({
                let closing = Arc::clone(&closing);
                let progress = Arc::clone(&progress);
                move || {
                    run(
                        build,
                        work,
                        Channels {
                            inbox,
                            outbox,
                            ready,
                        },
                        &closing,
                        &spans,
                        &progress,
                    );
                }
            })
            .map_err(|error| {
                ViewerError::Driver(format!("render thread did not start: {error}"))
            })?;
        let mut render = Self {
            messages: Some(messages),
            finished,
            closing,
            thread: Some(thread),
            progress,
        };
        started
            .recv()
            .unwrap_or_else(|_| Err(render.panic_error()))?;
        Ok(render)
    }

    /// Queues one frame without waiting, or hands the packet back when the queue is full.
    ///
    /// # Errors
    /// Fails when the thread has panicked or ended.
    pub(crate) fn send(&mut self, packet: P) -> Result<Queued<P>, ViewerError> {
        self.check()?;
        let Some(messages) = &self.messages else {
            return Err(ViewerError::Driver("render thread is closed".into()));
        };
        match messages.try_send(Message::Frame(packet)) {
            Ok(()) => {
                self.bump_sent();
                Ok(Queued::Sent)
            }
            Err(TrySendError::Full(Message::Frame(packet))) => Ok(Queued::Full(packet)),
            Err(_) => Err(self.panic_error()),
        }
    }

    /// Queues one frame, waiting for room when one is already queued.
    ///
    /// # Errors
    /// Fails when the thread has panicked or ended.
    pub(crate) fn send_waiting(&mut self, packet: P) -> Result<(), ViewerError> {
        self.check()?;
        let sent = match &self.messages {
            Some(messages) => messages.send(Message::Frame(packet)).is_ok(),
            None => return Err(ViewerError::Driver("render thread is closed".into())),
        };
        if sent {
            self.bump_sent();
            Ok(())
        } else {
            Err(self.panic_error())
        }
    }

    /// The drain that waits for every message sent before the call, without taking results.
    ///
    /// # Errors
    /// Fails when the thread has ended.
    pub(crate) fn drain_handle(&self) -> crate::RenderDrain {
        let progress = Arc::clone(&self.progress);
        crate::RenderDrain::new(move || {
            let (lock, changed) = &*progress;
            let mut state = lock
                .lock()
                .map_err(|_| ViewerError::Driver("render thread drain lock is poisoned".into()))?;
            let wanted = state.sent;
            while state.done < wanted {
                if state.ended {
                    return Err(ViewerError::Driver("render thread ended".into()));
                }
                state = changed.wait(state).map_err(|_| {
                    ViewerError::Driver("render thread drain lock is poisoned".into())
                })?;
            }
            Ok(())
        })
    }

    fn bump_sent(&self) {
        let (lock, _) = &*self.progress;
        if let Ok(mut state) = lock.lock() {
            state.sent += 1;
        }
    }

    /// The results of frames the thread has finished, merged spans included, in frame order.
    ///
    /// # Errors
    /// Fails once the thread has panicked.
    pub(crate) fn results(&mut self) -> Result<Vec<R>, ViewerError> {
        let results = self
            .finished
            .try_iter()
            .map(|finished| {
                CpuProfile::merge(finished.spans);
                finished.result
            })
            .collect();
        self.check()?;
        Ok(results)
    }

    /// Waits until every message sent before this call has been worked on.
    ///
    /// # Errors
    /// Fails when the thread panicked before it could acknowledge.
    pub(crate) fn drain(&mut self) -> Result<(), ViewerError> {
        let (ack, acknowledged) = mpsc::sync_channel(1);
        let messages = self
            .messages
            .as_ref()
            .ok_or_else(|| ViewerError::Driver("render thread is closed".into()))?;
        if messages.send(Message::Drain(ack)).is_err() || acknowledged.recv().is_err() {
            return Err(self.panic_error());
        }
        Ok(())
    }

    /// Takes the thread down and reports whether it panicked, marking it ended for drainers.
    fn finish_thread(&mut self) -> Result<(), ViewerError> {
        let result = match self.thread.take().map(JoinHandle::join) {
            Some(Err(_)) => Err(self.panic_error()),
            _ => self.check(),
        };
        self.mark_ended();
        result
    }

    /// Drops the frames still queued, waits for the one being worked on, and joins the thread.
    ///
    /// # Errors
    /// Fails when the thread had panicked.
    pub(crate) fn shutdown(&mut self) -> Result<(), ViewerError> {
        self.closing.store(true, Ordering::SeqCst);
        if let Some(messages) = self.messages.take() {
            let _ = messages.send(Message::Shutdown);
        }
        self.finish_thread()
    }

    fn check(&mut self) -> Result<(), ViewerError> {
        if let Some(thread) = &self.thread
            && thread.is_finished()
            && self.messages.is_some()
        {
            return Err(self.panic_error());
        }
        Ok(())
    }

    fn panic_error(&mut self) -> ViewerError {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.messages = None;
        self.mark_ended();
        ViewerError::Driver("render thread panicked".into())
    }
}

impl<P: Send + 'static, R: Send + 'static> RenderThread<P, R> {
    fn mark_ended(&self) {
        if let Ok(mut state) = self.progress.0.lock() {
            state.ended = true;
        }
        self.progress.1.notify_all();
    }
}

impl<P, R> Drop for RenderThread<P, R> {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        if let Some(messages) = self.messages.take() {
            let _ = messages.send(Message::Shutdown);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Ok(mut state) = self.progress.0.lock() {
            state.ended = true;
        }
        self.progress.1.notify_all();
    }
}

/// Marks the thread ended when `run` returns or panics, so drain waiters do not hang.
struct EndMark<'a> {
    progress: &'a Arc<(Mutex<Progress>, Condvar)>,
}

impl Drop for EndMark<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.progress.0.lock() {
            state.ended = true;
        }
        self.progress.1.notify_all();
    }
}

/// The channel ends the render thread owns: its message inbox, its finished
/// results outbox, and the startup handshake.
struct Channels<P, R> {
    inbox: Receiver<Message<P>>,
    outbox: mpsc::Sender<Finished<R>>,
    ready: SyncSender<Result<(), ViewerError>>,
}

fn run<S, P, R>(
    build: impl FnOnce() -> Result<S, ViewerError>,
    work: impl Fn(&mut S, P) -> R,
    channels: Channels<P, R>,
    closing: &AtomicBool,
    spans: &WorkerSpans,
    progress: &Arc<(Mutex<Progress>, Condvar)>,
) {
    let _end = EndMark { progress };
    let _recorder = spans.install();
    let Channels {
        inbox,
        outbox,
        ready,
    } = channels;
    let mut state = match build() {
        Ok(state) => {
            let _ = ready.send(Ok(()));
            state
        }
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let mut worked = 0u64;
    while let Ok(message) = inbox.recv() {
        match message {
            Message::Frame(packet) => {
                if closing.load(Ordering::SeqCst) {
                    // Dropping the packet settles its receipt as cancelled.
                    record_work(progress, &mut worked);
                    continue;
                }
                let result = work(&mut state, packet);
                if !send_finished(result, spans, &outbox) {
                    return;
                }
                record_work(progress, &mut worked);
            }
            Message::Drain(ack) => {
                let _ = ack.send(());
            }
            Message::Shutdown => return,
        }
    }
}

fn record_work(progress: &Arc<(Mutex<Progress>, Condvar)>, worked: &mut u64) {
    *worked += 1;
    if let Ok(mut state) = progress.0.lock() {
        state.done = *worked;
    }
    progress.1.notify_all();
}

fn send_finished<R>(result: R, spans: &WorkerSpans, outbox: &mpsc::Sender<Finished<R>>) -> bool {
    outbox
        .send(Finished {
            result,
            spans: spans.take(),
        })
        .is_ok()
}

const _: () = {
    const fn send<T: Send>() {}
    send::<Message<u8>>();
    send::<Finished<u8>>();
};
