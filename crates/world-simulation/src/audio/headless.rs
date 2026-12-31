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
    /// Refuses (`CaptureTooLarge`) a payload that exceeds the 32-bit RIFF size.
    pub fn to_wav(&self) -> Result<Vec<u8>, AudioError> {
        let (size, riff_size) = riff_sizes(self.frames.len()).ok_or(AudioError::CaptureTooLarge)?;
        let mut wav = Vec::with_capacity(self.frames.len() * 8 + 44);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&riff_size.to_le_bytes());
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
        Ok(wav)
    }
}
/// The `data` and `RIFF` chunk sizes for a float32 stereo capture.
fn riff_sizes(frames: usize) -> Option<(u32, u32)> {
    let data = u32::try_from(frames.checked_mul(8)?).ok()?;
    Some((data, data.checked_add(36)?))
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
        let mut bytes = [0; RENDER_BLOCK * 8];
        for block in frames.chunks(RENDER_BLOCK) {
            for (frame, encoded) in block.iter().zip(bytes.chunks_exact_mut(8)) {
                encoded[..4].copy_from_slice(&frame[0].to_bits().to_le_bytes());
                encoded[4..].copy_from_slice(&frame[1].to_bits().to_le_bytes());
            }
            self.hasher.update(&bytes[..block.len() * 8]);
        }
        self.frames += frames.len() as u64;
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
            let count = usize::try_from(remaining).map_or(RENDER_BLOCK, |n| n.min(RENDER_BLOCK));
            mixer.render(&mut block[..count]);
            sink.accept(&block[..count]);
            remaining -= count as u64;
        }
        Ok(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::riff_sizes;

    #[test]
    fn riff_sizes_stop_at_the_last_frame_the_header_can_describe() {
        let last = (u32::MAX as usize - 36) / 8;
        assert_eq!(riff_sizes(last), Some((4_294_967_256, 4_294_967_292)));
        assert_eq!(riff_sizes(last + 1), None);
        assert_eq!(riff_sizes(usize::MAX), None);
    }
}
