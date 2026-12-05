use std::{
    collections::VecDeque,
    fs::File,
    io::{BufReader, Read},
    path::Path,
    sync::Arc,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread::{self, JoinHandle},
    time::Duration,
};

use thiserror::Error;
use vp8_decoder::Decoder;

const DECODE_QUEUE_SIZE: usize = 4;
const IVF_HEADER_SIZE: usize = 32;
const IVF_FRAME_HEADER_SIZE: usize = 12;
const MAX_FRAME_PAYLOAD_SIZE: usize = 16 * 1024 * 1024;
const COLOR_FIXED_SCALE: i32 = 1 << 16;
const COLOR_LUT_SIZE: usize = (COLOR_FIXED_SCALE as usize) + 1;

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
    pub y: Arc<Vec<u8>>,
    pub u: Arc<Vec<u8>>,
    pub v: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

/// Converts decoded YUV frames to display-ready RGBA8 pixels.
pub struct VideoRgba8Converter {
    table: Box<[u8; COLOR_LUT_SIZE]>,
    luma: [i32; 256],
    u_green: [i32; 256],
    u_blue: [i32; 256],
    v_red: [i32; 256],
    v_green: [i32; 256],
}

impl VideoRgba8Converter {
    /// Builds a transfer table for the caller-selected display exponent.
    #[must_use]
    pub fn new(exponent: f32) -> Self {
        let scale = f64::from(COLOR_FIXED_SCALE);
        let table = Box::new(std::array::from_fn(|index| {
            let linear = f64::from(u32::try_from(index).expect("lookup index fits u32")) / scale;
            rounded_byte(linear.powf(f64::from(exponent)) * 255.0)
        }));
        let luma = std::array::from_fn(|sample| {
            fixed_point(f64::from(u16::try_from(sample).expect("sample fits u16")) / 255.0 * scale)
        });
        let chroma = |sample: usize, coefficient: f64| {
            let normalized = f64::from(u16::try_from(sample).expect("sample fits u16")) / 255.0;
            fixed_point((normalized - 0.5) * coefficient * scale)
        };
        let u_green = std::array::from_fn(|sample| chroma(sample, -0.344));
        let u_blue = std::array::from_fn(|sample| chroma(sample, 1.772));
        let v_red = std::array::from_fn(|sample| chroma(sample, 1.402));
        let v_green = std::array::from_fn(|sample| chroma(sample, -0.714));
        Self {
            table,
            luma,
            u_green,
            u_blue,
            v_red,
            v_green,
        }
    }

    fn chroma_terms(&self, u: u8, v: u8) -> [i32; 3] {
        let u = usize::from(u);
        let v = usize::from(v);
        [
            self.v_red[v],
            self.u_green[u] + self.v_green[v],
            self.u_blue[u],
        ]
    }

    fn apply(&self, y: u8, chroma: [i32; 3]) -> [u8; 3] {
        let luma = self.luma[usize::from(y)];
        [
            self.table[table_index(luma + chroma[0])],
            self.table[table_index(luma + chroma[1])],
            self.table[table_index(luma + chroma[2])],
        ]
    }
}

fn table_index(value: i32) -> usize {
    usize::try_from(value.clamp(0, COLOR_FIXED_SCALE)).expect("clamped lookup index fits usize")
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn rounded_byte(value: f64) -> u8 {
    value.round() as u8
}

#[allow(clippy::cast_possible_truncation)]
fn fixed_point(value: f64) -> i32 {
    value.round() as i32
}

impl VideoFrame {
    /// Writes full-range BT.601 pixels as RGBA8 using the caller's converter.
    /// The caller picks the exponent; a value of 1 writes the decoded RGB as is.
    pub fn write_rgba8(&self, converter: &VideoRgba8Converter, out: &mut [u8]) {
        let width = usize::try_from(self.width).expect("frame width fits usize");
        let height = usize::try_from(self.height).expect("frame height fits usize");
        assert_eq!(
            out.len(),
            width * height * 4,
            "RGBA output must be width * height * 4 bytes"
        );
        if width == 0 || height == 0 {
            return;
        }
        let row_pairs = height.div_ceil(2);
        let workers = thread::available_parallelism()
            .map_or(1, std::num::NonZero::get)
            .min(row_pairs);
        let pairs_per_worker = row_pairs.div_ceil(workers);
        let bytes_per_worker = pairs_per_worker * 2 * width * 4;
        thread::scope(|scope| {
            for (worker, output) in out.chunks_mut(bytes_per_worker).enumerate() {
                let first_pair = worker * pairs_per_worker;
                let pair_count = (row_pairs - first_pair).min(pairs_per_worker);
                scope.spawn(move || {
                    self.write_row_pairs(converter, output, first_pair, pair_count);
                });
            }
        });
    }

    fn write_row_pairs(
        &self,
        converter: &VideoRgba8Converter,
        out: &mut [u8],
        first_pair: usize,
        pair_count: usize,
    ) {
        let width = usize::try_from(self.width).expect("frame width fits usize");
        let height = usize::try_from(self.height).expect("frame height fits usize");
        let chroma_width = width.div_ceil(2);
        for pair_offset in 0..pair_count {
            let pair = first_pair + pair_offset;
            let row = pair * 2;
            let rows = (height - row).min(2);
            for chroma_x in 0..chroma_width {
                let chroma_index = pair * chroma_width + chroma_x;
                let chroma = converter.chroma_terms(self.u[chroma_index], self.v[chroma_index]);
                let x = chroma_x * 2;
                for row_offset in 0..rows {
                    let luma_row =
                        &self.y[(row + row_offset) * width..(row + row_offset + 1) * width];
                    let output_start = (pair_offset * 2 + row_offset) * width * 4;
                    let output_row = &mut out[output_start..output_start + width * 4];
                    for pixel_index in 0..(width - x).min(2) {
                        let output_pixel =
                            &mut output_row[(x + pixel_index) * 4..(x + pixel_index) * 4 + 4];
                        let [red, green, blue] = converter.apply(luma_row[x + pixel_index], chroma);
                        output_pixel[0] = red;
                        output_pixel[1] = green;
                        output_pixel[2] = blue;
                        output_pixel[3] = 255;
                    }
                }
            }
        }
    }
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
        let file = File::open(path)?;
        let mut reader = BufReader::new(file);
        let mut header = [0; IVF_HEADER_SIZE];
        reader.read_exact(&mut header).map_err(|error| {
            if error.kind() == std::io::ErrorKind::UnexpectedEof {
                VideoError::Ivf("truncated IVF header".to_owned())
            } else {
                VideoError::Io(error)
            }
        })?;
        if &header[..4] != b"DKIF" {
            return Err(VideoError::Ivf("no DKIF signature".to_owned()));
        }
        if u16::from_le_bytes([header[4], header[5]]) != 0
            || u16::from_le_bytes([header[6], header[7]]) != 32
        {
            return Err(VideoError::Ivf("unsupported IVF header".to_owned()));
        }
        let fourcc = [header[8], header[9], header[10], header[11]];
        if fourcc != *b"VP80" {
            return Err(VideoError::UnsupportedCodec(fourcc));
        }
        let width = u16::from_le_bytes([header[12], header[13]]);
        let height = u16::from_le_bytes([header[14], header[15]]);
        let timebase_denominator = u32::from_le_bytes(header[16..20].try_into().unwrap());
        let timebase_numerator = u32::from_le_bytes(header[20..24].try_into().unwrap());
        if width == 0 || height == 0 || timebase_numerator == 0 || timebase_denominator == 0 {
            return Err(VideoError::InvalidHeader);
        }
        let width = u32::from(width);
        let height = u32::from(height);
        let frame_count = u32::from_le_bytes(header[24..28].try_into().unwrap());
        let frame_rate = f64::from(timebase_denominator) / f64::from(timebase_numerator);
        let (sender, receiver) = mpsc::sync_channel(DECODE_QUEUE_SIZE);
        let worker = thread::Builder::new()
            .name("vp8-video-decode".to_owned())
            .spawn(move || {
                decode_frames(reader, timebase_numerator, timebase_denominator, &sender);
            })?;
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

fn decode_frames(
    reader: BufReader<File>,
    numerator: u32,
    denominator: u32,
    sender: &SyncSender<DecodeMessage>,
) {
    let message = match decode_ivf(reader, numerator, denominator, sender) {
        Ok(last_frame_index) => DecodeMessage::Finished(last_frame_index),
        Err(error) => DecodeMessage::Failed(error),
    };
    let _ = sender.send(message);
}

fn decode_ivf(
    mut reader: BufReader<File>,
    numerator: u32,
    denominator: u32,
    sender: &SyncSender<DecodeMessage>,
) -> Result<Option<u32>, VideoError> {
    let mut decoder = Decoder::new();
    let mut last_frame_index = None;
    let mut payload = Vec::new();
    let mut header = [0; IVF_FRAME_HEADER_SIZE];
    let mut index = 0usize;
    loop {
        match reader.read(&mut header[..1]) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => return Err(VideoError::Io(error)),
        }
        reader
            .read_exact(&mut header[1..])
            .map_err(ivf_read_error("truncated frame header"))?;
        let payload_size = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        if payload_size > MAX_FRAME_PAYLOAD_SIZE {
            return Err(VideoError::Ivf(format!(
                "frame payload exceeds {MAX_FRAME_PAYLOAD_SIZE} bytes"
            )));
        }
        payload.resize(payload_size, 0);
        reader
            .read_exact(&mut payload)
            .map_err(ivf_read_error("truncated frame payload"))?;
        let timestamp = u64::from_le_bytes(header[4..].try_into().unwrap());
        if let Some(picture) = decoder.decode(&payload)? {
            let pts = pts_duration(timestamp, numerator, denominator)?;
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
                y: Arc::new(i420),
                u: Arc::new(u),
                v: Arc::new(v),
                width,
                height,
            };
            sender
                .send(DecodeMessage::Frame(frame))
                .map_err(|_| VideoError::WorkerStopped)?;
            last_frame_index = Some(frame_index);
        }
        index += 1;
    }
    Ok(last_frame_index)
}

fn ivf_read_error(message: &'static str) -> impl FnOnce(std::io::Error) -> VideoError {
    move |error| {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            VideoError::Ivf(message.to_owned())
        } else {
            VideoError::Io(error)
        }
    }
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
