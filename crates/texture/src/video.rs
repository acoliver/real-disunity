use std::{
    io::{Read, Seek},
    sync::Arc,
    thread,
    time::Duration,
};

use thiserror::Error;

mod decoder;
mod player_core;
mod vp8;

pub use decoder::{Decoded, DecoderError, FramePixels, FrameRate, VideoDecoder, VideoInfo};
pub use player_core::{PictureFrame, VideoCore};
pub use vp8::Vp8Decoder;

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
    #[error("video decoder failed: {0}")]
    Decoder(#[source] DecoderError),
    #[error("video decoder asked at index {asked} named {next} as the next one")]
    NonIncreasingIndex { asked: u64, next: u64 },
    #[error("video player shows only YUV 4:2:0 pictures")]
    UnsupportedPixels,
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
    core: VideoCore,
    current: Option<VideoFrame>,
    playing: bool,
    paused_at: Option<Duration>,
    play_started: Option<Duration>,
}

impl VideoPlayer {
    pub fn open(source: impl Read + Seek + Send + 'static) -> Result<Self, VideoError> {
        let decoder = Vp8Decoder::open(source)?;
        let info = decoder.info();
        // An IVF header always carries a 32-bit frame count.
        let frame_count = info
            .frame_count
            .and_then(|count| u32::try_from(count).ok())
            .ok_or(VideoError::InvalidHeader)?;
        let duration = info
            .rate
            .time_of(u64::from(frame_count))
            .ok_or(VideoError::TimestampOverflow)?;
        let [width, height] = info.size;
        Ok(Self {
            metadata: VideoMetadata {
                width,
                height,
                frame_count,
                duration,
            },
            core: VideoCore::new(Box::new(decoder)),
            current: None,
            playing: false,
            paused_at: None,
            play_started: None,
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
        self.core.revision()
    }
    pub fn current_frame(&self) -> Option<&VideoFrame> {
        self.current.as_ref()
    }

    pub fn play(&mut self) -> Result<(), VideoError> {
        self.core.report_error()?;
        if self.playing {
            return Ok(());
        }
        self.core.start()?;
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
        self.core.stop();
        self.playing = false;
        self.paused_at = None;
        self.play_started = None;
    }
    pub fn update(&mut self, now: Duration) -> Result<Option<VideoEvent>, VideoError> {
        self.core.report_error()?;
        // The clock of a run starts when its first picture can be shown.
        if !self.playing || !self.core.receive()? {
            return Ok(None);
        }
        let paused = self.paused_at.take();
        if let Some(elapsed) = paused {
            self.play_started = Some(now.saturating_sub(elapsed));
        }
        let position = paused.unwrap_or_else(|| {
            let start = *self.play_started.get_or_insert(now);
            now.saturating_sub(start)
        });
        let revision = self.core.revision();
        let event = self.core.update(position);
        if self.core.revision() != revision {
            self.current = self
                .core
                .current_frame()
                .map(|frame| self.yuv_frame(frame))
                .transpose()?;
        }
        if matches!(event, Ok(Some(VideoEvent::Ended))) {
            self.playing = false;
        }
        event
    }
    pub fn wait_for_next_frame(&mut self) -> Result<(), VideoError> {
        self.core.wait_for_next_frame()
    }
    fn elapsed(&self, now: Duration) -> Duration {
        self.paused_at.unwrap_or_else(|| {
            self.play_started
                .map_or(Duration::ZERO, |start| now.saturating_sub(start))
        })
    }
    fn yuv_frame(&self, frame: &PictureFrame) -> Result<VideoFrame, VideoError> {
        let FramePixels::Yuv420([y, u, v]) = &frame.pixels else {
            return Err(VideoError::UnsupportedPixels);
        };
        Ok(VideoFrame {
            index: frame.index,
            pts: frame.pts,
            y: Arc::clone(y),
            u: Arc::clone(u),
            v: Arc::clone(v),
            width: self.metadata.width,
            height: self.metadata.height,
        })
    }
}

#[cfg(test)]
#[path = "video_quality_tests.rs"]
mod quality_tests;
