use std::{
    collections::VecDeque,
    io::{BufReader, Read, Seek, SeekFrom},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use thiserror::Error;

const IVF_HEADER_SIZE: usize = 32;
const DECODE_QUEUE_SIZE: usize = 4;
const MAX_FRAME_PAYLOAD_SIZE: usize = 16 * 1024 * 1024;
const COLOR_FIXED_SCALE: i32 = 1 << 16;

#[derive(Debug, Error)]
pub enum VideoError {
    #[error("video I/O failed: {0}")]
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
    table: Box<[u8]>,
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
        let table = (0..=COLOR_FIXED_SCALE)
            .map(|index| {
                let linear = f64::from(index) / scale;
                rounded_byte(linear.powf(f64::from(exponent)) * 255.0)
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let luma = sample_table(|sample| fixed_point(f64::from(sample) / 255.0 * scale));
        let chroma = |sample: u8, coefficient: f64| {
            let normalized = f64::from(sample) / 255.0;
            fixed_point((normalized - 0.5) * coefficient * scale)
        };
        let u_green = sample_table(|sample| chroma(sample, -0.344));
        let u_blue = sample_table(|sample| chroma(sample, 1.772));
        let v_red = sample_table(|sample| chroma(sample, 1.402));
        let v_green = sample_table(|sample| chroma(sample, -0.714));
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

fn sample_table(mut value: impl FnMut(u8) -> i32) -> [i32; 256] {
    let mut table = [0; 256];
    for (entry, sample) in table.iter_mut().zip(0_u8..=u8::MAX) {
        *entry = value(sample);
    }
    table
}

fn table_index(value: i32) -> usize {
    usize::try_from(value.clamp(0, COLOR_FIXED_SCALE)).unwrap_or(0)
}

fn rounded_byte(value: f64) -> u8 {
    if value.is_nan() || value < 0.5 {
        return 0;
    }
    if value >= 254.5 {
        return u8::MAX;
    }
    let mut lower = 1_u8;
    let mut upper = u8::MAX;
    while lower < upper {
        let middle = lower + (upper - lower).div_ceil(2);
        if value >= f64::from(middle) - 0.5 {
            lower = middle;
        } else {
            upper = middle - 1;
        }
    }
    lower
}

fn fixed_point(value: f64) -> i32 {
    if value.is_nan() {
        return 0;
    }
    if value <= f64::from(i32::MIN) {
        return i32::MIN;
    }
    if value >= f64::from(i32::MAX) {
        return i32::MAX;
    }
    let mut lower = i64::from(i32::MIN);
    let mut upper = i64::from(i32::MAX);
    while lower < upper {
        let middle = lower + (upper - lower + 1) / 2;
        let boundary = f64::from(i32::try_from(middle).unwrap_or(i32::MAX)) - 0.5;
        let rounds_at_least_middle = if middle <= 0 {
            value > boundary
        } else {
            value >= boundary
        };
        if rounds_at_least_middle {
            lower = middle;
        } else {
            upper = middle - 1;
        }
    }
    i32::try_from(lower).unwrap_or(i32::MIN)
}

impl VideoFrame {
    /// Writes full-range BT.601 pixels as RGBA8 using the caller's converter.
    /// The caller picks the exponent; a value of 1 writes the decoded RGB as is.
    pub fn write_rgba8(&self, converter: &VideoRgba8Converter, out: &mut [u8]) {
        let width = self.width as usize;
        let height = self.height as usize;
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
        let width = self.width as usize;
        let height = self.height as usize;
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

trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}
type Source = Arc<Mutex<Box<dyn ReadSeek>>>;

enum DecodeMessage {
    Frame(u64, VideoFrame),
    End(u64, Option<Duration>, Duration),
    Failed(u64, VideoError),
}

/// Metadata read synchronously from the IVF header.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoMetadata {
    pub width: u32,
    pub height: u32,
    pub frame_count: u32,
    pub duration: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoEvent {
    Ended,
}

/// A caller-clocked VP8 player. The last visible frame interval is the delta between
/// the final two visible timestamps; a one-frame stream uses one IVF timebase tick.
pub struct VideoPlayer {
    metadata: VideoMetadata,
    timebase_num: u32,
    timebase_den: u32,
    source: Source,
    generation: u64,
    receiver: Option<Receiver<DecodeMessage>>,
    cancel: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<()>>,
    queued: VecDeque<VideoFrame>,
    current: Option<VideoFrame>,
    revision: u64,
    playing: bool,
    paused_at: Option<Duration>,
    play_started: Option<Duration>,
    finished: bool,
    final_pts: Option<Duration>,
    last_interval: Duration,
    last_pts: Option<Duration>,
    ended_sent: bool,
    error: Option<VideoError>,
}

impl VideoPlayer {
    pub fn open(source: impl Read + Seek + Send + 'static) -> Result<Self, VideoError> {
        let mut reader = BufReader::new(source);
        let mut header = [0; IVF_HEADER_SIZE];
        reader
            .read_exact(&mut header)
            .map_err(ivf_read_error("truncated IVF header"))?;
        if &header[..4] != b"DKIF" {
            return Err(VideoError::Ivf("no DKIF signature".into()));
        }
        if u16::from_le_bytes([header[4], header[5]]) != 0
            || u16::from_le_bytes([header[6], header[7]]) != 32
        {
            return Err(VideoError::Ivf("unsupported IVF header".into()));
        }
        let fourcc = [header[8], header[9], header[10], header[11]];
        if fourcc != *b"VP80" {
            return Err(VideoError::UnsupportedCodec(fourcc));
        }
        let width = u32::from(u16::from_le_bytes([header[12], header[13]]));
        let height = u32::from(u16::from_le_bytes([header[14], header[15]]));
        let den = u32::from_le_bytes(header[16..20].try_into().unwrap());
        let num = u32::from_le_bytes(header[20..24].try_into().unwrap());
        if width == 0 || height == 0 || den == 0 || num == 0 {
            return Err(VideoError::InvalidHeader);
        }
        let frame_count = u32::from_le_bytes(header[24..28].try_into().unwrap());
        let seconds = u128::from(frame_count) * u128::from(num) / u128::from(den);
        let nanos = (u128::from(frame_count) * u128::from(num) % u128::from(den)) * 1_000_000_000
            / u128::from(den);
        let duration = Duration::new(
            u64::try_from(seconds).map_err(|_| VideoError::TimestampOverflow)?,
            u32::try_from(nanos).unwrap(),
        );
        let source = Arc::new(Mutex::new(Box::new(reader) as Box<dyn ReadSeek>));
        Ok(Self {
            metadata: VideoMetadata {
                width,
                height,
                frame_count,
                duration,
            },
            timebase_num: num,
            timebase_den: den,
            source,
            generation: 0,
            receiver: None,
            cancel: None,
            worker: None,
            queued: VecDeque::new(),
            current: None,
            revision: 0,
            playing: false,
            paused_at: None,
            play_started: None,
            finished: false,
            final_pts: None,
            last_interval: Duration::from_secs_f64(f64::from(num) / f64::from(den)),
            last_pts: None,
            ended_sent: false,
            error: None,
        })
    }

    pub const fn metadata(&self) -> VideoMetadata {
        self.metadata
    }
    pub const fn width(&self) -> u32 {
        self.metadata.width
    }
    pub const fn height(&self) -> u32 {
        self.metadata.height
    }
    pub const fn frame_count(&self) -> u32 {
        self.metadata.frame_count
    }
    pub const fn duration(&self) -> Duration {
        self.metadata.duration
    }
    pub const fn frame_revision(&self) -> u64 {
        self.revision
    }
    pub fn current_frame(&self) -> Option<&VideoFrame> {
        self.current.as_ref()
    }

    pub fn play(&mut self) -> Result<(), VideoError> {
        self.report_error()?;
        if self.playing {
            return Ok(());
        }
        if self.receiver.is_none() {
            self.start_generation()?;
        }
        self.playing = true;
        self.play_started = None;
        Ok(())
    }
    pub fn pause(&mut self, now: Duration) {
        if self.playing {
            self.paused_at = Some(self.elapsed(now));
            self.playing = false;
        }
    }
    pub fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.cancel_worker();
        self.queued.clear();
        self.finished = false;
        self.final_pts = None;
        self.ended_sent = false;
        self.last_pts = None;
        self.playing = false;
        self.paused_at = None;
        self.play_started = None;
    }
    pub fn update(&mut self, now: Duration) -> Result<Option<VideoEvent>, VideoError> {
        self.report_error()?;
        if !self.playing {
            return Ok(None);
        }
        if self.receiver.is_none() {
            self.start_generation()?;
        }
        self.receive_messages()?;
        self.report_error()?;
        let paused = self.paused_at.take();
        if let Some(elapsed) = paused {
            self.play_started = Some(now.saturating_sub(elapsed));
        }
        Ok(self.update_position(now, paused))
    }

    fn receive_messages(&mut self) -> Result<(), VideoError> {
        let receiver = self.receiver.as_ref().ok_or(VideoError::WorkerStopped)?;
        loop {
            match receiver.try_recv() {
                Ok(DecodeMessage::Frame(generation, frame)) if generation == self.generation => {
                    self.queued.push_back(frame);
                }
                Ok(DecodeMessage::End(generation, final_pts, interval))
                    if generation == self.generation =>
                {
                    self.finished = true;
                    self.final_pts = final_pts;
                    self.last_interval = interval;
                }
                Ok(DecodeMessage::Failed(generation, error)) if generation == self.generation => {
                    self.finished = true;
                    self.error = Some(error);
                }
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) if self.finished || self.error.is_some() => {
                    return Ok(());
                }
                Err(mpsc::TryRecvError::Disconnected) => return Err(VideoError::WorkerStopped),
            }
        }
    }

    fn update_position(&mut self, now: Duration, paused: Option<Duration>) -> Option<VideoEvent> {
        let first_pts = self
            .queued
            .front()
            .map(|frame| frame.pts)
            .or_else(|| self.current.as_ref().map(|frame| frame.pts));
        let first_pts = first_pts?;
        let elapsed = paused.unwrap_or_else(|| {
            let start = *self
                .play_started
                .get_or_insert(now.saturating_sub(first_pts));
            now.saturating_sub(start)
        });
        self.select_due_frame(elapsed);
        if self.should_end(elapsed) {
            self.ended_sent = true;
            self.playing = false;
            return Some(VideoEvent::Ended);
        }
        None
    }

    fn select_due_frame(&mut self, elapsed: Duration) {
        let mut newest = None;
        while self
            .queued
            .front()
            .is_some_and(|frame| frame.pts <= elapsed)
        {
            newest = self.queued.pop_front();
        }
        if let Some(frame) = newest
            && self
                .current
                .as_ref()
                .is_none_or(|old| old.index != frame.index || old.pts != frame.pts)
        {
            self.last_pts = self.current.as_ref().map(|old| old.pts);
            if let Some(previous) = self.last_pts {
                self.last_interval = frame.pts.saturating_sub(previous);
            }
            self.current = Some(frame);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn should_end(&self, elapsed: Duration) -> bool {
        self.finished
            && self
                .final_pts
                .is_some_and(|pts| self.current.as_ref().is_some_and(|frame| frame.pts == pts))
            && !self.ended_sent
            && self
                .current
                .as_ref()
                .is_some_and(|frame| elapsed >= frame.pts.saturating_add(self.last_interval))
    }
    pub fn wait_for_next_frame(&mut self) -> Result<(), VideoError> {
        self.report_error()?;
        let message = self
            .receiver
            .as_ref()
            .ok_or(VideoError::WorkerStopped)?
            .recv();
        let message = match message {
            Ok(message) => message,
            Err(_) if self.finished => return Ok(()),
            Err(_) => return Err(VideoError::WorkerStopped),
        };
        match message {
            DecodeMessage::Frame(g, f) if g == self.generation => self.queued.push_back(f),
            DecodeMessage::Failed(g, e) if g == self.generation => {
                self.finished = true;
                self.error = Some(e);
            }
            DecodeMessage::End(g, final_pts, interval) if g == self.generation => {
                self.finished = true;
                self.final_pts = final_pts;
                self.last_interval = interval;
            }
            _ => {}
        }
        self.report_error()
    }
    fn elapsed(&self, now: Duration) -> Duration {
        self.paused_at.unwrap_or_else(|| {
            self.play_started
                .map_or(Duration::ZERO, |start| now.saturating_sub(start))
        })
    }
    fn report_error(&mut self) -> Result<(), VideoError> {
        match self.error.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
    fn cancel_worker(&mut self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.receiver.take();
        self.worker.take();
    }
    fn start_generation(&mut self) -> Result<(), VideoError> {
        let generation = self.generation;
        let source = self.source.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(DECODE_QUEUE_SIZE);
        let num = self.timebase_num;
        let den = self.timebase_den;
        let worker = thread::Builder::new()
            .name("vp8-video-decode".into())
            .spawn(move || decode_worker(&source, num, den, generation, &worker_cancel, &tx))?;
        self.cancel = Some(cancel);
        self.receiver = Some(rx);
        self.worker = Some(worker);
        Ok(())
    }
}
impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.cancel_worker();
    }
}

fn decode_worker(
    source: &Source,
    num: u32,
    den: u32,
    generation: u64,
    cancel: &AtomicBool,
    tx: &SyncSender<DecodeMessage>,
) {
    let result = decode_ivf(source, num, den, generation, cancel, tx);
    match result {
        Err(error) => {
            let _ = tx.send(DecodeMessage::Failed(generation, error));
        }
        Ok((final_pts, interval)) if !cancel.load(Ordering::Acquire) => {
            let _ = tx.send(DecodeMessage::End(generation, final_pts, interval));
        }
        Ok(_) => {}
    }
}
fn decode_ivf(
    source: &Source,
    num: u32,
    den: u32,
    generation: u64,
    cancel: &AtomicBool,
    tx: &SyncSender<DecodeMessage>,
) -> Result<(Option<Duration>, Duration), VideoError> {
    let mut source = source
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Every generation rewinds before reading, so a panicked read leaves no stale cursor state.
    source.seek(SeekFrom::Start(IVF_HEADER_SIZE as u64))?;
    let mut reader = BufReader::new(&mut **source);
    let mut decoder = vp8_decoder::Decoder::new();
    let mut first_pts = None;
    let mut previous_visible_pts = None;
    let mut final_interval = None;
    let mut visible = 0_u32;
    while !cancel.load(Ordering::Acquire) {
        let Some((timestamp, payload)) = read_frame_packet(&mut reader)? else {
            break;
        };
        if let Some(picture) = decoder.decode(&payload)? {
            let raw = pts_duration(timestamp, num, den)?;
            let first = *first_pts.get_or_insert(raw);
            let pts = raw.saturating_sub(first);
            if let Some(previous) = previous_visible_pts {
                final_interval = Some(pts.saturating_sub(previous));
            }
            previous_visible_pts = Some(pts);
            let frame = build_video_frame(picture, visible, pts)?;
            visible = visible.checked_add(1).ok_or(VideoError::InvalidHeader)?;
            tx.send(DecodeMessage::Frame(generation, frame))
                .map_err(|_| VideoError::WorkerStopped)?;
        }
    }
    // A stream without a picture has no final dwell interval to end on.
    if previous_visible_pts.is_none() {
        return Err(VideoError::Ivf("stream has no visible frames".to_owned()));
    }
    Ok((
        previous_visible_pts,
        final_interval.unwrap_or(pts_duration(1, num, den)?),
    ))
}

fn read_frame_packet(reader: &mut impl Read) -> Result<Option<(u64, Vec<u8>)>, VideoError> {
    let mut size_bytes = [0; 4];
    match reader.read(&mut size_bytes[..1]) {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(error) => return Err(error.into()),
    }
    reader
        .read_exact(&mut size_bytes[1..])
        .map_err(ivf_read_error("truncated frame header"))?;
    let size =
        usize::try_from(u32::from_le_bytes(size_bytes)).map_err(|_| VideoError::InvalidHeader)?;
    let mut timestamp_bytes = [0; 8];
    reader
        .read_exact(&mut timestamp_bytes)
        .map_err(ivf_read_error("truncated frame header"))?;
    if size > MAX_FRAME_PAYLOAD_SIZE {
        return Err(VideoError::Ivf(format!(
            "frame payload exceeds {MAX_FRAME_PAYLOAD_SIZE} bytes"
        )));
    }
    let mut payload = vec![0; size];
    reader
        .read_exact(&mut payload)
        .map_err(ivf_read_error("truncated frame payload"))?;
    Ok(Some((u64::from_le_bytes(timestamp_bytes), payload)))
}

fn build_video_frame(
    picture: vp8_decoder::Picture,
    index: u32,
    pts: Duration,
) -> Result<VideoFrame, VideoError> {
    let width = picture.width;
    let height = picture.height;
    let mut planes = picture.to_i420();
    let ys = usize::try_from(width)
        .map_err(|_| VideoError::InvalidHeader)?
        .checked_mul(usize::try_from(height).map_err(|_| VideoError::InvalidHeader)?)
        .ok_or(VideoError::InvalidHeader)?;
    let cs = usize::try_from(width.div_ceil(2))
        .map_err(|_| VideoError::InvalidHeader)?
        .checked_mul(usize::try_from(height.div_ceil(2)).map_err(|_| VideoError::InvalidHeader)?)
        .ok_or(VideoError::InvalidHeader)?;
    let chroma_end = ys.checked_add(cs).ok_or(VideoError::InvalidHeader)?;
    let expected = chroma_end
        .checked_add(cs)
        .ok_or(VideoError::InvalidHeader)?;
    if planes.len() < expected {
        return Err(VideoError::InvalidHeader);
    }
    let v = planes.split_off(chroma_end);
    let u = planes.split_off(ys);
    Ok(VideoFrame {
        index,
        pts,
        y: Arc::new(planes),
        u: Arc::new(u),
        v: Arc::new(v),
        width,
        height,
    })
}

fn ivf_read_error(message: &'static str) -> impl FnOnce(std::io::Error) -> VideoError {
    move |error| {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            VideoError::Ivf(message.into())
        } else {
            VideoError::Io(error)
        }
    }
}
fn pts_duration(timestamp: u64, num: u32, den: u32) -> Result<Duration, VideoError> {
    let nanos = u128::from(timestamp)
        .checked_mul(u128::from(num))
        .and_then(|ticks| ticks.checked_mul(1_000_000_000))
        .ok_or(VideoError::TimestampOverflow)?
        / u128::from(den);
    Ok(Duration::from_nanos(
        u64::try_from(nanos).map_err(|_| VideoError::TimestampOverflow)?,
    ))
}
// Video playback implementation follows the immutable frame conversion helpers.

#[cfg(test)]
mod quality_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn rounded_byte_matches_literal_boundaries() {
        let cases = [
            (f64::NAN, 0),
            (f64::NEG_INFINITY, 0),
            (f64::INFINITY, 255),
            (0.0, 0),
            (-0.0, 0),
            (0.499_999_999_999_999_94, 0),
            (0.5, 1),
            (-0.5, 0),
            (1.5, 2),
            (-1.5, 0),
            (254.49, 254),
            (254.5, 255),
            (255.0, 255),
            (300.0, 255),
        ];
        for (value, expected) in cases {
            assert_eq!(rounded_byte(value), expected, "value {value}");
        }
    }

    #[test]
    fn fixed_point_matches_literal_boundaries() {
        let cases = [
            (f64::NAN, 0),
            (f64::NEG_INFINITY, i32::MIN),
            (f64::INFINITY, i32::MAX),
            (0.0, 0),
            (-0.0, 0),
            (0.499_999_999_999_999_94, 0),
            (0.5, 1),
            (-0.5, -1),
            (1.5, 2),
            (-1.5, -2),
            (254.49, 254),
            (254.5, 255),
            (255.0, 255),
            (300.0, 300),
            (f64::from(i32::MIN), i32::MIN),
            (f64::from(i32::MAX), i32::MAX),
            (f64::from(i32::MIN) - 1.0, i32::MIN),
            (f64::from(i32::MAX) + 1.0, i32::MAX),
        ];
        for (value, expected) in cases {
            assert_eq!(fixed_point(value), expected, "value {value}");
        }
    }

    #[test]
    fn update_returns_stored_decode_error_after_worker_disconnects() {
        let mut header = [0; IVF_HEADER_SIZE];
        header[..4].copy_from_slice(b"DKIF");
        header[6..8].copy_from_slice(&32_u16.to_le_bytes());
        header[8..12].copy_from_slice(b"VP80");
        header[12..14].copy_from_slice(&1_u16.to_le_bytes());
        header[14..16].copy_from_slice(&1_u16.to_le_bytes());
        header[16..20].copy_from_slice(&1_u32.to_le_bytes());
        header[20..24].copy_from_slice(&1_u32.to_le_bytes());
        let mut player = VideoPlayer::open(Cursor::new(header)).unwrap();
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .send(DecodeMessage::Failed(
                player.generation,
                VideoError::InvalidHeader,
            ))
            .unwrap();
        drop(sender);
        player.receiver = Some(receiver);
        player.playing = true;

        assert!(matches!(
            player.update(Duration::ZERO),
            Err(VideoError::InvalidHeader)
        ));
    }
}
