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
    Arc,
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

pub(crate) struct RenderThread<P, R> {
    messages: Option<SyncSender<Message<P>>>,
    finished: Receiver<Finished<R>>,
    closing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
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
        let spans = CpuProfile::worker();
        let thread = std::thread::Builder::new()
            .name("render".into())
            .spawn({
                let closing = Arc::clone(&closing);
                move || run(build, work, inbox, outbox, ready, &closing, &spans)
            })
            .map_err(|error| {
                ViewerError::Driver(format!("render thread did not start: {error}"))
            })?;
        let mut render = Self {
            messages: Some(messages),
            finished,
            closing,
            thread: Some(thread),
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
            Ok(()) => Ok(Queued::Sent),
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
            Ok(())
        } else {
            Err(self.panic_error())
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

    /// Drops the frames still queued, waits for the one being worked on, and joins the thread.
    ///
    /// # Errors
    /// Fails when the thread had panicked.
    pub(crate) fn shutdown(&mut self) -> Result<(), ViewerError> {
        self.closing.store(true, Ordering::SeqCst);
        if let Some(messages) = self.messages.take() {
            let _ = messages.send(Message::Shutdown);
        }
        match self.thread.take().map(JoinHandle::join) {
            Some(Err(_)) => Err(self.panic_error()),
            _ => self.check(),
        }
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
        ViewerError::Driver("render thread panicked".into())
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
    }
}

fn run<S, P, R>(
    build: impl FnOnce() -> Result<S, ViewerError>,
    work: impl Fn(&mut S, P) -> R,
    inbox: Receiver<Message<P>>,
    outbox: mpsc::Sender<Finished<R>>,
    ready: SyncSender<Result<(), ViewerError>>,
    closing: &AtomicBool,
    spans: &WorkerSpans,
) {
    let _recorder = spans.install();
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
    while let Ok(message) = inbox.recv() {
        match message {
            Message::Frame(packet) => {
                if closing.load(Ordering::SeqCst) {
                    // Dropping the packet settles its receipt as cancelled.
                    continue;
                }
                let result = work(&mut state, packet);
                let finished = Finished {
                    result,
                    spans: spans.take(),
                };
                if outbox.send(finished).is_err() {
                    return;
                }
            }
            Message::Drain(ack) => {
                let _ = ack.send(());
            }
            Message::Shutdown => return,
        }
    }
}

const _: () = {
    const fn send<T: Send>() {}
    send::<Message<u8>>();
    send::<Finished<u8>>();
};
