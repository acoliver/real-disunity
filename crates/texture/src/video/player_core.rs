use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use super::{
    Decoded, DecoderError, FramePixels, FrameRate, VideoDecoder, VideoError, VideoEvent, VideoInfo,
};

const DECODE_QUEUE_SIZE: usize = 4;

/// A decoded picture, as held by the core.
#[derive(Clone, Debug)]
pub struct PictureFrame {
    /// Count of new pictures before this one in the run.
    pub index: u32,
    /// The decoder index at which the picture appears.
    pub tick: u64,
    pub pts: Duration,
    pub pixels: FramePixels,
}

enum DecodeMessage {
    Picture(PictureFrame),
    End(Duration),
    Failed(VideoError),
}

#[derive(Clone, Copy)]
enum Outcome {
    Open,
    EndsAt(Duration),
    Ended,
    Failed,
}

struct Worker {
    cancel: Arc<AtomicBool>,
    receiver: Receiver<DecodeMessage>,
    thread: JoinHandle<Option<Box<dyn VideoDecoder>>>,
}

/// Decodes ahead on a worker thread and picks the picture due at a caller's position.
pub struct VideoCore {
    info: VideoInfo,
    /// The decoder while no run is active. The worker owns it otherwise.
    idle: Option<Box<dyn VideoDecoder>>,
    worker: Option<Worker>,
    queued: VecDeque<PictureFrame>,
    current: Option<PictureFrame>,
    /// Whether `current` belongs to this run and not to one before `stop`.
    presented: bool,
    revision: u64,
    outcome: Outcome,
    error: Option<VideoError>,
}

impl VideoCore {
    pub fn new(decoder: Box<dyn VideoDecoder>) -> Self {
        Self {
            info: decoder.info(),
            idle: Some(decoder),
            worker: None,
            queued: VecDeque::new(),
            current: None,
            presented: false,
            revision: 0,
            outcome: Outcome::Open,
            error: None,
        }
    }

    pub const fn info(&self) -> VideoInfo {
        self.info
    }

    /// Changes each time `update` shows a new picture, and carries on across runs. A
    /// replay whose first shown picture matches the retained one does not change it.
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// The picture last shown. It stays after `stop` until a new run shows another.
    pub fn current_frame(&self) -> Option<&PictureFrame> {
        self.current.as_ref()
    }

    /// Starts a run from index 0. Does nothing while a run exists, even one that has
    /// ended or failed, until `stop`.
    pub fn start(&mut self) -> Result<(), VideoError> {
        self.report_error()?;
        if self.worker.is_some() {
            return Ok(());
        }
        let rate = self.info.rate;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (sender, receiver) = mpsc::sync_channel(DECODE_QUEUE_SIZE);
        // The decoder follows once the thread exists, so a failed spawn does not lose it.
        let (hand_over, handed) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("video-decode".into())
            .spawn(move || {
                let decoder = handed.recv().ok()?;
                Some(decode_worker(decoder, rate, &worker_cancel, &sender))
            })?;
        let decoder = self.idle.take().ok_or(VideoError::WorkerStopped)?;
        hand_over
            .send(decoder)
            .map_err(|_| VideoError::WorkerStopped)?;
        self.worker = Some(Worker {
            cancel,
            receiver,
            thread,
        });
        Ok(())
    }

    /// Ends the run, waiting for a decode in progress. The next `start` begins again at
    /// index 0.
    pub fn stop(&mut self) {
        self.join_worker();
        self.queued.clear();
        self.presented = false;
        self.outcome = Outcome::Open;
    }

    /// Takes decoded work without blocking. Returns whether this run has anything to
    /// present, so that a clock can wait for the first picture.
    pub fn receive(&mut self) -> Result<bool, VideoError> {
        self.fill_queue();
        self.report_error()?;
        Ok(self.presented
            || !self.queued.is_empty()
            || matches!(self.outcome, Outcome::EndsAt(_) | Outcome::Ended))
    }

    /// Shows the latest picture due at `position`, without blocking. A position earlier
    /// than a previous one keeps the picture. `Ended` is returned once per run.
    pub fn update(&mut self, position: Duration) -> Result<Option<VideoEvent>, VideoError> {
        self.report_error()?;
        self.show_due(position);
        self.report_error()?;
        match self.outcome {
            Outcome::EndsAt(end) if position >= end => {
                self.outcome = Outcome::Ended;
                Ok(Some(VideoEvent::Ended))
            }
            _ => Ok(None),
        }
    }

    /// Blocks until the worker delivers one picture, the end or a failure.
    pub fn wait_for_next_frame(&mut self) -> Result<(), VideoError> {
        self.report_error()?;
        let worker = self.worker.as_ref().ok_or(VideoError::WorkerStopped)?;
        match worker.receiver.recv() {
            Ok(message) => self.accept(message),
            Err(_) if matches!(self.outcome, Outcome::EndsAt(_) | Outcome::Ended) => {}
            Err(_) => return Err(VideoError::WorkerStopped),
        }
        self.report_error()
    }

    pub(super) fn report_error(&mut self) -> Result<(), VideoError> {
        self.error.take().map_or(Ok(()), Err)
    }

    fn show_due(&mut self, position: Duration) {
        let mut newest = None;
        loop {
            self.fill_queue();
            let waiting = self.queued.len();
            while self
                .queued
                .front()
                .is_some_and(|frame| frame.pts <= position)
            {
                newest = self.queued.pop_front();
            }
            if self.queued.len() == waiting {
                break;
            }
        }
        let Some(frame) = newest else {
            return;
        };
        self.presented = true;
        // A replay that lands on the retained picture has nothing new to show.
        if self
            .current
            .as_ref()
            .is_none_or(|old| old.index != frame.index || old.tick != frame.tick)
        {
            self.current = Some(frame);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn fill_queue(&mut self) {
        while self.queued.len() < DECODE_QUEUE_SIZE {
            let Some(worker) = &self.worker else {
                return;
            };
            match worker.receiver.try_recv() {
                Ok(message) => self.accept(message),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    // The worker always leaves a verdict unless its run was stopped.
                    if matches!(self.outcome, Outcome::Open) {
                        self.accept(DecodeMessage::Failed(VideoError::WorkerStopped));
                    }
                    return;
                }
            }
        }
    }

    fn accept(&mut self, message: DecodeMessage) {
        match message {
            DecodeMessage::Picture(frame) => self.queued.push_back(frame),
            DecodeMessage::End(end) => self.outcome = Outcome::EndsAt(end),
            DecodeMessage::Failed(error) => {
                self.outcome = Outcome::Failed;
                self.error = Some(error);
            }
        }
    }

    fn join_worker(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        worker.cancel.store(true, Ordering::Release);
        // Releases a worker blocked on a full queue.
        drop(worker.receiver);
        // Joining leaves no picture alive on the worker and brings the decoder back.
        self.idle = worker.thread.join().ok().flatten();
    }
}

impl Drop for VideoCore {
    fn drop(&mut self) {
        self.join_worker();
    }
}

fn decode_worker(
    mut decoder: Box<dyn VideoDecoder>,
    rate: FrameRate,
    cancel: &AtomicBool,
    sender: &SyncSender<DecodeMessage>,
) -> Box<dyn VideoDecoder> {
    // Every run rewinds the decoder first, so a panic leaves nothing stale for the next one.
    let run = catch_unwind(AssertUnwindSafe(|| {
        decode_run(decoder.as_mut(), rate, cancel, sender)
    }));
    if let Err(error) = run.unwrap_or(Err(VideoError::WorkerStopped)) {
        // A closed channel means the run was stopped and nobody wants the verdict.
        let _ = sender.send(DecodeMessage::Failed(error));
    }
    decoder
}

fn decode_run(
    decoder: &mut dyn VideoDecoder,
    rate: FrameRate,
    cancel: &AtomicBool,
    sender: &SyncSender<DecodeMessage>,
) -> Result<(), VideoError> {
    decoder.rewind().map_err(video_error)?;
    let time_of = |tick| rate.time_of(tick).ok_or(VideoError::TimestampOverflow);
    let mut tick = 0_u64;
    let mut pictures = 0_u32;
    while !cancel.load(Ordering::Acquire) {
        let next = match decoder.frame(tick).map_err(video_error)? {
            Decoded::Frame { pixels, next } => {
                let frame = PictureFrame {
                    index: pictures,
                    tick,
                    pts: time_of(tick)?,
                    pixels,
                };
                pictures = pictures
                    .checked_add(1)
                    .ok_or(VideoError::TimestampOverflow)?;
                if sender.send(DecodeMessage::Picture(frame)).is_err() {
                    break;
                }
                next
            }
            Decoded::Unchanged { next } => next,
            Decoded::End => {
                // As above, a closed channel means the run was stopped.
                let _ = sender.send(DecodeMessage::End(time_of(tick)?));
                break;
            }
        };
        tick = following(tick, next)?;
    }
    Ok(())
}

fn following(tick: u64, next: Option<u64>) -> Result<u64, VideoError> {
    match next {
        Some(next) if next <= tick => Err(VideoError::NonIncreasingIndex { asked: tick, next }),
        Some(next) => Ok(next),
        None => tick.checked_add(1).ok_or(VideoError::TimestampOverflow),
    }
}

/// Keeps the variant of an error that a decoder raised as a `VideoError`.
fn video_error(error: DecoderError) -> VideoError {
    match error.downcast::<VideoError>() {
        Ok(error) => *error,
        Err(error) => VideoError::Decoder(error),
    }
}

#[cfg(test)]
mod tests;
