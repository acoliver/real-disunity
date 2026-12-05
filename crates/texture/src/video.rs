use std::{
    collections::VecDeque,
    fs,
    path::Path,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread::{self, JoinHandle},
    time::Duration,
};

use thiserror::Error;
use vp8_decoder::{Decoder, ivf::IvfReader};

const DECODE_QUEUE_SIZE: usize = 4;

#[derive(Debug, Error)]
pub enum VideoError {
    #[error("could not read video file: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid IVF file: {0}")]
    Ivf(String),
    #[error("IVF codec {0:?} is not VP8")]
    UnsupportedCodec([u8; 4]),
    #[error("IVF has zero dimensions or an invalid timebase")]
    InvalidHeader,
    #[error("VP8 decode failed: {0}")]
    Decode(#[from] vp8_decoder::DecodeError),
    #[error("IVF presentation timestamp exceeds Duration")]
    TimestampOverflow,
    #[error("video decode thread stopped unexpectedly")]
    WorkerStopped,
}

#[derive(Debug)]
pub struct VideoFrame {
    pub index: u32,
    pub pts: Duration,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

enum DecodeMessage {
    Frame(VideoFrame),
    Finished(Option<u32>),
    Failed(VideoError),
}

pub struct VideoStream {
    width: u32,
    height: u32,
    frame_rate: f64,
    frame_count: u32,
    receiver: Receiver<DecodeMessage>,
    worker: Option<JoinHandle<()>>,
    queued: VecDeque<VideoFrame>,
    next: Option<VideoFrame>,
    current: Option<VideoFrame>,
    finished: bool,
    last_frame_index: Option<u32>,
    error: Option<VideoError>,
}

impl VideoStream {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, VideoError> {
        Self::from_bytes(fs::read(path)?)
    }

    fn from_bytes(bytes: Vec<u8>) -> Result<Self, VideoError> {
        let reader = IvfReader::new(&bytes).map_err(|error| VideoError::Ivf(error.to_string()))?;
        let header = reader.header();
        if header.fourcc != *b"VP80" {
            return Err(VideoError::UnsupportedCodec(header.fourcc));
        }
        if header.width == 0
            || header.height == 0
            || header.timebase.0 == 0
            || header.timebase.1 == 0
        {
            return Err(VideoError::InvalidHeader);
        }
        let width = u32::from(header.width);
        let height = u32::from(header.height);
        let frame_count = header.frame_count;
        let frame_rate = f64::from(header.timebase.1) / f64::from(header.timebase.0);
        let (sender, receiver) = mpsc::sync_channel(DECODE_QUEUE_SIZE);
        let worker = thread::Builder::new()
            .name("vp8-video-decode".to_owned())
            .spawn(move || decode_frames(&bytes, &sender))?;
        Ok(Self {
            width,
            height,
            frame_rate,
            frame_count,
            receiver,
            worker: Some(worker),
            queued: VecDeque::new(),
            next: None,
            current: None,
            finished: false,
            last_frame_index: None,
            error: None,
        })
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub const fn frame_rate(&self) -> f64 {
        self.frame_rate
    }

    pub const fn frame_count(&self) -> u32 {
        self.frame_count
    }

    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(f64::from(self.frame_count) / self.frame_rate)
    }

    pub fn frame_at(&mut self, time: Duration) -> Result<Option<&VideoFrame>, VideoError> {
        self.report_error()?;
        loop {
            let candidate = if let Some(next) = self.next.take() {
                Some(next)
            } else {
                self.queued.pop_front()
            };
            let Some(frame) = candidate else {
                match self.receiver.try_recv() {
                    Ok(DecodeMessage::Frame(frame)) => {
                        if frame.pts <= time {
                            self.current = Some(frame);
                            continue;
                        }
                        self.next = Some(frame);
                        break;
                    }
                    Ok(message) => {
                        self.accept_terminal(message);
                        self.report_error()?;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if !self.finished {
                            self.error = Some(VideoError::WorkerStopped);
                            self.report_error()?;
                        }
                        break;
                    }
                }
            };
            if frame.pts <= time {
                self.current = Some(frame);
            } else {
                self.next = Some(frame);
                break;
            }
        }
        Ok(self.current.as_ref())
    }

    /// Waits for one decoded frame to become available without sleeping or polling.
    pub fn wait_for_next_frame(&mut self) -> Result<(), VideoError> {
        self.report_error()?;
        match self.receiver.recv() {
            Ok(DecodeMessage::Frame(frame)) => self.queued.push_back(frame),
            Ok(message) => self.accept_terminal(message),
            Err(_) if !self.finished => self.error = Some(VideoError::WorkerStopped),
            Err(_) => {}
        }
        self.report_error()
    }

    pub fn is_finished(&self) -> bool {
        self.finished
            && self.last_frame_index.is_none_or(|last| {
                self.current
                    .as_ref()
                    .is_some_and(|frame| frame.index == last)
            })
    }

    fn accept_terminal(&mut self, message: DecodeMessage) {
        match message {
            DecodeMessage::Finished(last_frame_index) => {
                self.finished = true;
                self.last_frame_index = last_frame_index;
            }
            DecodeMessage::Failed(error) => self.error = Some(error),
            DecodeMessage::Frame(_) => unreachable!("frame handled separately"),
        }
    }

    fn report_error(&mut self) -> Result<(), VideoError> {
        match self.error.take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        self.receiver = mpsc::sync_channel(0).1;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn decode_frames(bytes: &[u8], sender: &SyncSender<DecodeMessage>) {
    let message = match decode_ivf(bytes, sender) {
        Ok(last_frame_index) => DecodeMessage::Finished(last_frame_index),
        Err(error) => DecodeMessage::Failed(error),
    };
    let _ = sender.send(message);
}

fn decode_ivf(bytes: &[u8], sender: &SyncSender<DecodeMessage>) -> Result<Option<u32>, VideoError> {
    let reader = IvfReader::new(bytes).map_err(|error| VideoError::Ivf(error.to_string()))?;
    let timebase = reader.header().timebase;
    let mut decoder = Decoder::new();
    let mut last_frame_index = None;
    for (index, packet) in reader.enumerate() {
        let packet = packet.map_err(|error| VideoError::Ivf(error.to_string()))?;
        if let Some(picture) = decoder.decode(packet.data)? {
            let pts = pts_duration(packet.timestamp, timebase.0, timebase.1)?;
            let width = picture.width;
            let height = picture.height;
            let mut i420 = picture.to_i420();
            let luma_size = usize::try_from(width)
                .ok()
                .and_then(|width| {
                    usize::try_from(height)
                        .ok()
                        .and_then(|height| width.checked_mul(height))
                })
                .ok_or(VideoError::InvalidHeader)?;
            let chroma_size = usize::try_from(width.div_ceil(2))
                .ok()
                .and_then(|width| {
                    usize::try_from(height.div_ceil(2))
                        .ok()
                        .and_then(|height| width.checked_mul(height))
                })
                .ok_or(VideoError::InvalidHeader)?;
            let v = i420.split_off(luma_size + chroma_size);
            let u = i420.split_off(luma_size);
            let frame_index = u32::try_from(index).map_err(|_| VideoError::InvalidHeader)?;
            let frame = VideoFrame {
                index: frame_index,
                pts,
                y: i420,
                u,
                v,
                width,
                height,
            };
            sender
                .send(DecodeMessage::Frame(frame))
                .map_err(|_| VideoError::WorkerStopped)?;
            last_frame_index = Some(frame_index);
        }
    }
    Ok(last_frame_index)
}

fn pts_duration(timestamp: u64, numerator: u32, denominator: u32) -> Result<Duration, VideoError> {
    let nanos = u128::from(timestamp)
        .checked_mul(u128::from(numerator))
        .and_then(|ticks| ticks.checked_mul(1_000_000_000))
        .ok_or(VideoError::TimestampOverflow)?
        / u128::from(denominator);
    let nanos = u64::try_from(nanos).map_err(|_| VideoError::TimestampOverflow)?;
    Ok(Duration::from_nanos(nanos))
}
