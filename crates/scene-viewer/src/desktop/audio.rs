use crate::{
    AudioService, AudioServiceError, AudioStatus, AudioUnavailable, ClipHandle, RetainedHost,
    VoiceHandle,
};
use std::collections::{HashMap, hash_map::Entry};

const WAV_RATE: u32 = 24_000;

#[derive(Default)]
pub(super) struct Audio {
    clips: HashMap<i32, ClipHandle>,
    voices: Vec<VoiceHandle>,
}

impl Audio {
    pub(super) fn finished(&mut self, voice: &VoiceHandle) {
        self.voices.retain(|active| active != voice);
    }

    pub(super) fn apply(
        &mut self,
        host: &mut RetainedHost,
        sounds: crate::desktop::Sounds,
    ) -> Result<(), String> {
        let crate::desktop::Sounds { clips, plays, stop } = sounds;
        let service = host.audio();
        start_default_device(service);
        self.load_clips(service, clips)?;
        let plays = self.prepare_plays(plays)?;
        if stop {
            self.stop_voices(service);
        }
        if accepts_playback(service.status()) {
            self.play(service, plays)?;
        }
        Ok(())
    }

    fn load_clips(
        &mut self,
        service: &mut AudioService,
        clips: Vec<(i32, Vec<u8>)>,
    ) -> Result<(), String> {
        for (id, bytes) in clips {
            if let Entry::Vacant(entry) = self.clips.entry(id) {
                let clip = service
                    .load_wav(&bytes)
                    .map_err(|error| format!("could not load WAV clip {id}: {error}"))?;
                entry.insert(clip);
            }
        }
        Ok(())
    }

    fn prepare_plays(&self, plays: Vec<(i32, i32)>) -> Result<Vec<(ClipHandle, f32)>, String> {
        plays
            .into_iter()
            .map(|(id, percent)| {
                let clip = self
                    .clips
                    .get(&id)
                    .ok_or_else(|| format!("unknown audio clip id {id}"))?;
                Ok((clip.clone(), gain_from_percent(percent)?))
            })
            .collect()
    }

    fn stop_voices(&mut self, service: &mut AudioService) {
        for voice in self.voices.drain(..) {
            service.stop(&voice);
        }
    }

    fn play(
        &mut self,
        service: &mut AudioService,
        plays: Vec<(ClipHandle, f32)>,
    ) -> Result<(), String> {
        for (clip, gain) in plays {
            match service.play(&clip, gain) {
                Ok(voice) => self.voices.push(voice),
                Err(AudioServiceError::Unavailable(_)) => return Ok(()),
                Err(error) => return Err(format!("could not play audio clip: {error}")),
            }
        }
        Ok(())
    }
}

fn start_default_device(service: &mut AudioService) {
    if service.status() == AudioStatus::Unavailable(AudioUnavailable::NotStarted) {
        let _ = service.start_device(AudioService::open_default_device);
    }
}

fn accepts_playback(status: AudioStatus) -> bool {
    matches!(
        status,
        AudioStatus::Ready { .. } | AudioStatus::Unavailable(AudioUnavailable::NullDevice)
    )
}

fn gain_from_percent(percent: i32) -> Result<f32, String> {
    if !(0..=100).contains(&percent) {
        return Err(format!("audio gain must be in 0..=100: {percent}"));
    }
    Ok(f32::from(u8::try_from(percent).expect("validated gain")) / 100.0)
}

pub fn wav(samples: &[i16]) -> Vec<u8> {
    let max_samples = usize::try_from((u32::MAX - 36) / 2).expect("u32 fits usize");
    let samples = &samples[..samples.len().min(max_samples)];
    let data_size = u32::try_from(samples.len() * 2).expect("sample count is bounded");
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend(b"RIFF");
    bytes.extend((data_size + 36).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(WAV_RATE.to_le_bytes());
    bytes.extend((WAV_RATE * 2).to_le_bytes());
    bytes.extend(2_u16.to_le_bytes());
    bytes.extend(16_u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(data_size.to_le_bytes());
    for sample in samples {
        bytes.extend(sample.to_le_bytes());
    }
    bytes
}

pub(super) struct Offline {
    mixer: worldrunner_world_simulation::audio::AudioMixer,
    clips: HashMap<i32, worldrunner_world_simulation::audio::ClipHandle>,
    ticks: u64,
}

impl Offline {
    pub(super) fn new() -> Result<Self, String> {
        let mixer = worldrunner_world_simulation::audio::AudioMixer::new(WAV_RATE)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            mixer,
            clips: HashMap::new(),
            ticks: 0,
        })
    }

    pub(super) fn dispatch(&mut self, sounds: crate::desktop::Sounds) -> Result<(), String> {
        for (id, bytes) in sounds.clips {
            if let Entry::Vacant(entry) = self.clips.entry(id) {
                let clip = self
                    .mixer
                    .load_wav(&bytes)
                    .map_err(|error| error.to_string())?;
                entry.insert(clip);
            }
        }
        if sounds.stop {
            self.mixer.clear_voices();
        }
        for (id, gain) in sounds.plays {
            let clip = self
                .clips
                .get(&id)
                .ok_or_else(|| format!("unknown audio clip id {id}"))?;
            self.mixer
                .play(clip, gain_from_percent(gain)?)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub(super) fn advance(&mut self, hz: u32, output: Option<&mut Vec<i16>>) {
        let rate = u128::from(WAV_RATE);
        let denominator = u128::from(hz);
        let start = u128::from(self.ticks) * rate / denominator;
        let end = u128::from(self.ticks + 1) * rate / denominator;
        let frame_count = usize::try_from(end - start).expect("one tick fits memory bounds");
        let mut block = vec![[0.0; 2]; frame_count];
        self.mixer.render(&mut block);
        while self.mixer.take_finished().is_some() {}
        if let Some(samples) = output {
            samples.extend(
                block
                    .iter()
                    .map(|frame| <i16 as cpal::Sample>::from_sample(frame[0])),
            );
        }
        self.ticks += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::{Offline, gain_from_percent, wav};
    use crate::desktop::Sounds;

    #[test]
    fn gain_percentage_maps_to_normalized_audio_gain() {
        assert_eq!(gain_from_percent(0).unwrap(), 0.0);
        assert_eq!(gain_from_percent(100).unwrap(), 1.0);
        assert!(gain_from_percent(-1).is_err());
        assert!(gain_from_percent(101).is_err());
    }

    #[test]
    fn replay_uses_rational_sample_counts_and_reclaims_finished_voices() {
        let mut replay = Offline::new().unwrap();
        let mut pcm = Vec::new();
        replay
            .dispatch(Sounds {
                clips: vec![(4, wav(&[4096; 100]))],
                ..Sounds::default()
            })
            .unwrap();
        for _ in 0..80 {
            replay
                .dispatch(Sounds {
                    plays: vec![(4, 50)],
                    ..Sounds::default()
                })
                .unwrap();
            replay.advance(59, Some(&mut pcm));
        }
        assert_eq!(pcm.len(), 80 * 24_000 / 59);
        assert!(pcm[0] > 0 && pcm[300] == 0);
    }
}
