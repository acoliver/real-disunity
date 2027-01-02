use super::{AudioError, MAX_WAV_BYTES, Pitch, validate_rate};
use crate::TimeSpan;
use std::sync::Arc;

/// A decoded WAV file.
#[derive(Clone, Debug)]
pub struct Clip {
    rate: u32,
    samples: Arc<[[f32; 2]]>,
}

/// What the mixer plays: a decoded WAV file or 16-bit PCM.
#[derive(Clone, Debug)]
pub(super) struct Source {
    rate: u32,
    storage: Storage,
}

#[derive(Clone, Debug)]
enum Storage {
    Float(Arc<[[f32; 2]]>),
    Int16(Arc<[[i16; 2]]>),
}

impl Storage {
    fn len(&self) -> usize {
        match self {
            Self::Float(samples) => samples.len(),
            Self::Int16(samples) => samples.len(),
        }
    }
    fn byte_len(&self) -> usize {
        match self {
            Self::Float(samples) => std::mem::size_of_val(&**samples),
            Self::Int16(samples) => std::mem::size_of_val(&**samples),
        }
    }
    fn sample(&self, index: usize, channel: usize) -> f32 {
        match self {
            Self::Float(samples) => samples[index][channel],
            Self::Int16(samples) => f32::from(samples[index][channel]) / 32768.0,
        }
    }
}
impl Clip {
    /// Parses little-endian RIFF PCM WAV. Float samples are clamped to [-1, 1].
    /// Validates size, chunk extents and format before allocating decoded storage.
    pub fn from_wav(bytes: &[u8]) -> Result<Self, AudioError> {
        if bytes.len() > MAX_WAV_BYTES {
            return Err(AudioError::ClipTooLarge);
        }
        if bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
            return Err(AudioError::MalformedWav);
        }
        let size = usize::try_from(read_u32(bytes, 4)?).map_err(|_| AudioError::MalformedWav)?;
        if size.checked_add(8) != Some(bytes.len()) {
            return Err(AudioError::MalformedWav);
        }
        let (format, data) = chunks(bytes)?;
        let format = Format::parse(format)?;
        if data.is_empty() || data.len() % usize::from(format.align) != 0 {
            return Err(AudioError::MalformedWav);
        }
        let samples = data
            .chunks_exact(usize::from(format.align))
            .map(|frame| format.frame(frame))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            rate: format.rate,
            samples: samples.into(),
        })
    }
    pub fn sample_rate(&self) -> u32 {
        self.rate
    }
    /// Decoded stereo frames.
    pub fn samples(&self) -> &[[f32; 2]] {
        &self.samples
    }
    /// Exact playing time of a voice of this clip from `start_frame` at `pitch`, whatever the
    /// output rate. A voice consumes `step` source frames per second, so this is
    /// `(len - start_frame) / step` seconds; a mixer rounds it up to whole output frames.
    pub fn duration(&self, pitch: Pitch, start_frame: u64) -> Result<TimeSpan, AudioError> {
        let frames = self.samples.len() as u64;
        let step = step(self.rate, frames, pitch, start_frame)?;
        let remaining = frames - start_frame;
        Ok(TimeSpan::new(remaining, step)?)
    }
}

impl From<Clip> for Source {
    fn from(clip: Clip) -> Self {
        Self {
            rate: clip.rate,
            storage: Storage::Float(clip.samples),
        }
    }
}

impl Source {
    /// Takes interleaved stereo i16 samples at `rate`, with no WAV wrapper.
    /// The samples stay 16-bit until mixing. Refuses a zero rate, an out-of-range rate
    /// and an empty sample list.
    pub(super) fn from_pcm(rate: u32, samples: Arc<[[i16; 2]]>) -> Result<Self, AudioError> {
        validate_rate(rate)?;
        if samples.is_empty() {
            return Err(AudioError::EmptyClip);
        }
        Ok(Self {
            rate,
            storage: Storage::Int16(samples),
        })
    }
    /// Decoded size in bytes: 8 per frame for float samples, 4 for i16.
    pub(super) fn byte_len(&self) -> usize {
        self.storage.byte_len()
    }
    /// Number of stereo frames.
    pub(super) fn frame_count(&self) -> usize {
        self.storage.len()
    }
    /// The float sample at `index`, `channel`, converting i16 storage on the fly.
    pub(super) fn sample(&self, index: usize, channel: usize) -> f32 {
        self.storage.sample(index, channel)
    }
    /// See `step`.
    pub(super) fn step(&self, pitch: Pitch, start_frame: u64) -> Result<u64, AudioError> {
        step(self.rate, self.frame_count() as u64, pitch, start_frame)
    }
}

/// Phase units a voice advances per output frame, where one source frame is `output_rate`
/// units. Refuses a pitch that would never advance the clip and a start at or past its end.
fn step(rate: u32, frames: u64, pitch: Pitch, start_frame: u64) -> Result<u64, AudioError> {
    let step = (u64::from(rate) * u64::from(pitch.units())) >> 16;
    if step == 0 {
        return Err(AudioError::InvalidPitch);
    }
    if start_frame >= frames {
        return Err(AudioError::StartBeyondEnd);
    }
    Ok(step)
}

fn chunks(bytes: &[u8]) -> Result<(&[u8], &[u8]), AudioError> {
    let mut cursor = 12_usize;
    let (mut format, mut data) = (None, None);
    while cursor < bytes.len() {
        let tag = bytes
            .get(cursor..cursor + 4)
            .ok_or(AudioError::MalformedWav)?;
        let size =
            usize::try_from(read_u32(bytes, cursor + 4)?).map_err(|_| AudioError::MalformedWav)?;
        let start = cursor + 8;
        let end = start.checked_add(size).ok_or(AudioError::MalformedWav)?;
        let chunk = bytes.get(start..end).ok_or(AudioError::MalformedWav)?;
        match tag {
            b"fmt " if format.replace(chunk).is_some() => return Err(AudioError::MalformedWav),
            b"data" if data.replace(chunk).is_some() => return Err(AudioError::MalformedWav),
            _ => {}
        }
        cursor = end.checked_add(size % 2).ok_or(AudioError::MalformedWav)?;
        if cursor > bytes.len() {
            return Err(AudioError::MalformedWav);
        }
    }
    Ok((
        format.ok_or(AudioError::MalformedWav)?,
        data.ok_or(AudioError::MalformedWav)?,
    ))
}
struct Format {
    tag: u16,
    channels: u16,
    rate: u32,
    align: u16,
    bits: u16,
}
impl Format {
    fn parse(bytes: &[u8]) -> Result<Self, AudioError> {
        let format = Self {
            tag: read_u16(bytes, 0)?,
            channels: read_u16(bytes, 2)?,
            rate: read_u32(bytes, 4)?,
            align: read_u16(bytes, 12)?,
            bits: read_u16(bytes, 14)?,
        };
        if !matches!((format.tag, format.bits), (1, 8 | 16 | 24) | (3, 32))
            || !(1..=2).contains(&format.channels)
        {
            return Err(AudioError::UnsupportedFormat);
        }
        validate_rate(format.rate)?;
        let align = format.channels * (format.bits / 8);
        if format.align != align || read_u32(bytes, 8)? != format.rate * u32::from(align) {
            return Err(AudioError::MalformedWav);
        }
        match bytes.len() {
            16 => {}
            18.. if usize::from(read_u16(bytes, 16)?) + 18 == bytes.len() => {}
            _ => return Err(AudioError::MalformedWav),
        }
        Ok(format)
    }
    fn frame(&self, bytes: &[u8]) -> Result<[f32; 2], AudioError> {
        let size = usize::from(self.bits / 8);
        let left = self.sample(&bytes[..size])?;
        let right = if self.channels == 2 {
            self.sample(&bytes[size..])?
        } else {
            left
        };
        Ok([left, right])
    }
    fn sample(&self, bytes: &[u8]) -> Result<f32, AudioError> {
        let value = match self.bits {
            8 => (f32::from(bytes[0]) - 128.0) / 128.0,
            16 => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32768.0,
            24 => {
                f32::from(i16::from_le_bytes([bytes[1], bytes[2]])) / 32768.0
                    + f32::from(bytes[0]) / 8_388_608.0
            }
            32 => f32::from_le_bytes(bytes.try_into().map_err(|_| AudioError::MalformedWav)?),
            _ => unreachable!("validated encoding"),
        };
        if !value.is_finite() {
            return Err(AudioError::InvalidSample);
        }
        Ok(value.clamp(-1.0, 1.0))
    }
}
fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, AudioError> {
    Ok(u16::from_le_bytes(
        bytes
            .get(offset..offset + 2)
            .ok_or(AudioError::MalformedWav)?
            .try_into()
            .map_err(|_| AudioError::MalformedWav)?,
    ))
}
fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, AudioError> {
    Ok(u32::from_le_bytes(
        bytes
            .get(offset..offset + 4)
            .ok_or(AudioError::MalformedWav)?
            .try_into()
            .map_err(|_| AudioError::MalformedWav)?,
    ))
}
