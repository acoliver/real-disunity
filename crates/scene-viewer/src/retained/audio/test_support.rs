/// Four mono PCM16 frames at 4 Hz, lasting exactly one second.
pub(in crate::retained) fn clip() -> Vec<u8> {
    let mut bytes = b"RIFF".to_vec();
    bytes.extend(44_u32.to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(4_u32.to_le_bytes());
    bytes.extend(8_u32.to_le_bytes());
    bytes.extend(2_u16.to_le_bytes());
    bytes.extend(16_u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(8_u32.to_le_bytes());
    bytes.extend([0; 8]);
    bytes
}

/// A ready device whose playback the test drives.
pub(in crate::retained) struct FakeDevice(std::sync::Arc<super::ring::Ring>);
impl FakeDevice {
    pub fn attach(audio: &mut super::AudioService) -> Self {
        let ring = super::ring::Ring::new();
        audio.status = super::AudioStatus::Ready { sample_rate: 48000 };
        audio.ring = Some(ring.clone());
        Self(ring)
    }
    /// Mixes as far ahead as the ring allows, then plays `frames`.
    pub fn play(&self, audio: &super::AudioService, frames: usize) {
        use super::{ring::BLOCK, worker::render_block};
        let mut output = [[0.0; 2]; BLOCK];
        let mut left = frames;
        while left != 0 {
            while self.0.free() >= BLOCK {
                let mut state = audio.state.lock().unwrap();
                render_block(&mut state, &self.0, &mut output);
            }
            let count = left.min(BLOCK);
            self.0.fill(&mut vec![0_f32; count * 2], 2);
            left -= count;
        }
    }
    pub fn lose(&self) {
        self.0
            .lost
            .store(true, std::sync::atomic::Ordering::Release);
    }
}
