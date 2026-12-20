//! Deterministic fixed-step rendering and sinks for offline audio.
use super::{AudioError, AudioMixer, validate_rate};
use crate::TimeSpan;

/// Frames per render call and per [`AudioSink::accept`], matching the device worker block.
pub const RENDER_BLOCK: usize = 128;
/// Longest step a renderer accepts.
pub const MAX_RENDER_STEP: TimeSpan = TimeSpan::ONE;

/// Receives each fixed-size render block, except the final short block of a step.
pub trait AudioSink {
    fn accept(&mut self, frames: &[[f32; 2]]);
}

#[derive(Clone, Debug, PartialEq)]
pub struct BufferSink {
    rate: u32,
    frames: Vec<[f32; 2]>,
}
impl BufferSink {
    /// Builds a float32 stereo buffer at a valid output rate.
    pub fn new(rate: u32) -> Result<Self, AudioError> {
        validate_rate(rate)?;
        Ok(Self {
            rate,
            frames: Vec::new(),
        })
    }
    pub fn frames(&self) -> &[[f32; 2]] {
        &self.frames
    }
    /// Encodes the captured frames as float32 stereo RIFF/WAVE.
    ///
    /// # Panics
    ///
    /// If the payload exceeds the 32-bit RIFF size.
    pub fn to_wav(&self) -> Vec<u8> {
        let payload = self
            .frames
            .len()
            .checked_mul(8)
            .expect("WAV payload size overflow");
        assert!(
            payload <= (u32::MAX as usize) - 36,
            "WAV payload exceeds RIFF size"
        );
        let size = u32::try_from(payload).expect("checked RIFF payload size");
        let mut wav = Vec::with_capacity(payload + 44);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(size + 36).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x03\0\x02\0");
        wav.extend_from_slice(&self.rate.to_le_bytes());
        wav.extend_from_slice(&(self.rate * 8).to_le_bytes());
        wav.extend_from_slice(&[8, 0, 32, 0]);
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&size.to_le_bytes());
        for frame in &self.frames {
            wav.extend_from_slice(&frame[0].to_le_bytes());
            wav.extend_from_slice(&frame[1].to_le_bytes());
        }
        wav
    }
}
impl AudioSink for BufferSink {
    fn accept(&mut self, frames: &[[f32; 2]]) {
        self.frames.extend_from_slice(frames);
    }
}

#[derive(Clone, Debug, Default)]
pub struct HashSink {
    hasher: blake3::Hasher,
    frames: u64,
}
impl HashSink {
    pub fn frames(&self) -> u64 {
        self.frames
    }
    pub fn finish(&self) -> [u8; 32] {
        *self.hasher.clone().finalize().as_bytes()
    }
}
impl AudioSink for HashSink {
    fn accept(&mut self, frames: &[[f32; 2]]) {
        for frame in frames {
            self.hasher.update(&frame[0].to_bits().to_le_bytes());
            self.hasher.update(&frame[1].to_bits().to_le_bytes());
        }
        self.frames += u64::try_from(frames.len()).expect("slice length fits u64");
    }
}

#[derive(Debug)]
pub struct TickRenderer {
    rate: u32,
    num: u64,
    den: u64,
    remainder: u64,
}
impl TickRenderer {
    /// Creates a renderer for nonzero steps no longer than one second.
    pub fn new(rate: u32, step: TimeSpan) -> Result<Self, AudioError> {
        validate_rate(rate)?;
        let (num, den) = step.parts();
        if num == 0 || step > MAX_RENDER_STEP {
            return Err(AudioError::InvalidStep);
        }
        Ok(Self {
            rate,
            num,
            den,
            remainder: 0,
        })
    }
    pub fn frames_for_next_step(&self) -> u64 {
        (u64::from(self.rate) * self.num + self.remainder) / self.den
    }
    /// Renders one step in fixed blocks, advancing its fractional-frame remainder.
    pub fn render_step(
        &mut self,
        mixer: &mut AudioMixer,
        sink: &mut dyn AudioSink,
    ) -> Result<u64, AudioError> {
        if mixer.output_rate() != self.rate {
            return Err(AudioError::RateMismatch);
        }
        let total = u64::from(self.rate) * self.num + self.remainder;
        let frames = total / self.den;
        self.remainder = total % self.den;
        let mut block = [[0.0; 2]; RENDER_BLOCK];
        let mut remaining = frames;
        while remaining != 0 {
            let count =
                usize::try_from(remaining.min(RENDER_BLOCK as u64)).expect("bounded render block");
            mixer.render(&mut block[..count]);
            sink.accept(&block[..count]);
            remaining -= count as u64;
        }
        Ok(frames)
    }
}
