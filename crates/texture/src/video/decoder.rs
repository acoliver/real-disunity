use std::{num::NonZeroU32, sync::Arc, time::Duration};

/// Indices per second as a ratio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRate {
    pub numerator: NonZeroU32,
    pub denominator: NonZeroU32,
}

impl FrameRate {
    /// The position at which `index` becomes due, or `None` if it exceeds `Duration`.
    pub fn time_of(self, index: u64) -> Option<Duration> {
        let ticks = u128::from(index) * u128::from(self.denominator.get());
        let numerator = u128::from(self.numerator.get());
        let seconds = u64::try_from(ticks / numerator).ok()?;
        let nanos = u32::try_from(ticks % numerator * 1_000_000_000 / numerator).ok()?;
        Some(Duration::new(seconds, nanos))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoInfo {
    /// Width and height, fixed for the whole clip.
    pub size: [u32; 2],
    pub rate: FrameRate,
    /// What the source declares. It never decides where the clip ends.
    pub frame_count: Option<u64>,
}

#[derive(Clone, Debug)]
pub enum FramePixels {
    /// Top row first, no padding.
    Rgba8(Arc<Vec<u8>>),
    /// The Y, U and V planes, with chroma at half resolution rounded up.
    Yuv420([Arc<Vec<u8>>; 3]),
}

/// What a decoder shows at an index. `next` is the index of the next new picture, or of
/// the end when no picture remains, if the decoder knows it. It must exceed the index
/// that was asked for.
#[derive(Debug)]
pub enum Decoded {
    Frame {
        pixels: FramePixels,
        next: Option<u64>,
    },
    Unchanged {
        next: Option<u64>,
    },
    /// The clip stops at this index.
    End,
}

pub type DecoderError = Box<dyn std::error::Error + Send + Sync>;

pub trait VideoDecoder: Send {
    fn info(&self) -> VideoInfo;

    /// The picture shown at `index`. Between rewinds the player only asks for
    /// increasing indices, and it may skip some.
    fn frame(&mut self, index: u64) -> Result<Decoded, DecoderError>;

    /// Returns to index 0. The player calls this before every run, including the one
    /// after a failure or panic in `frame`, so it must reset all decoding state.
    fn rewind(&mut self) -> Result<(), DecoderError>;
}
