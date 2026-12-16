use std::collections::{HashMap, hash_map::Entry};
use worldrunner::scene::viewer::{
    AudioService, AudioServiceError, AudioStatus, AudioUnavailable, ClipHandle, RetainedHost,
    VoiceHandle,
};

#[derive(Default)]
pub(crate) struct Audio {
    clips: HashMap<i32, ClipHandle>,
    voices: Vec<VoiceHandle>,
}

impl Audio {
    pub(crate) fn finished(&mut self, id: &VoiceHandle) {
        self.voices.retain(|voice| voice != id);
    }
    pub(crate) fn apply(
        &mut self,
        host: &mut RetainedHost,
        commands: crate::Sounds,
    ) -> Result<(), String> {
        let crate::Sounds { clips, plays, stop } = commands;
        let audio = host.audio();
        start_default_device(audio);
        self.load_clips(audio, clips)?;
        let plays = self.prepare_plays(plays)?;
        if stop {
            self.stop_voices(audio);
        }
        if accepts_playback(audio.status()) {
            self.play(audio, plays)?;
        }
        Ok(())
    }

    fn load_clips(
        &mut self,
        audio: &mut AudioService,
        clips: Vec<(i32, Vec<u8>)>,
    ) -> Result<(), String> {
        for (id, bytes) in clips {
            if let Entry::Vacant(entry) = self.clips.entry(id) {
                let clip = audio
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

    fn stop_voices(&mut self, audio: &mut AudioService) {
        for voice in self.voices.drain(..) {
            audio.stop(&voice);
        }
    }

    fn play(
        &mut self,
        audio: &mut AudioService,
        plays: Vec<(ClipHandle, f32)>,
    ) -> Result<(), String> {
        for (clip, gain) in plays {
            match audio.play(&clip, gain) {
                Ok(voice) => self.voices.push(voice),
                Err(AudioServiceError::Unavailable(_)) => return Ok(()),
                Err(error) => return Err(format!("could not play audio clip: {error}")),
            }
        }
        Ok(())
    }
}

fn start_default_device(audio: &mut AudioService) {
    if audio.status() == AudioStatus::Unavailable(AudioUnavailable::NotStarted)
        && let Err(reason) = audio.start_device(AudioService::open_default_device)
    {
        eprintln!("desktop: {reason}: {:?}", audio.device_error());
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
    Ok(percent as f32 / 100.0)
}

#[cfg(test)]
mod tests {
    use super::gain_from_percent;

    #[test]
    fn gain_percentage_maps_to_normalized_audio_gain() {
        assert_eq!(gain_from_percent(0).unwrap(), 0.0);
        assert_eq!(gain_from_percent(100).unwrap(), 1.0);
        assert!(gain_from_percent(-1).is_err());
        assert!(gain_from_percent(101).is_err());
    }
}

// Replay sound against the simulation clock, without opening a device or
// queueing every action of a long recording into a single viewer frame.
pub(crate) struct Offline {
    mixer: worldrunner::simulation::audio::AudioMixer,
    clips: HashMap<i32, ClipHandle>,
}
impl Offline {
    pub(crate) fn new() -> Result<Self, String> {
        let mixer =
            worldrunner::simulation::audio::AudioMixer::new(24000).map_err(|e| e.to_string())?;
        Ok(Self {
            mixer,
            clips: HashMap::new(),
        })
    }
    pub(crate) fn dispatch(&mut self, commands: crate::Sounds) -> Result<(), String> {
        for (id, bytes) in commands.clips {
            if let Entry::Vacant(slot) = self.clips.entry(id) {
                slot.insert(self.mixer.load_wav(&bytes).map_err(|e| e.to_string())?);
            }
        }
        if commands.stop {
            self.mixer.clear_voices();
        }
        for (id, gain) in commands.plays {
            let clip = self
                .clips
                .get(&id)
                .ok_or_else(|| format!("unknown audio clip id {id}"))?;
            self.mixer
                .play(clip, gain_from_percent(gain)?)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    pub(crate) fn advance(&mut self, output: Option<&mut Vec<i16>>) {
        let mut block = [[0.0; 2]; 24000 / 60];
        self.mixer.render(&mut block);
        while self.mixer.take_finished().is_some() {}
        if let Some(out) = output {
            out.extend(block.iter().map(|frame| (frame[0] * 32767.).round() as i16));
        }
    }
}

#[test]
fn replay_reclaims_finished_voices_and_records_one_tick_per_block() {
    let mut mixer = Offline::new().unwrap();
    let mut pcm = Vec::new();
    mixer
        .dispatch(crate::Sounds {
            clips: vec![(4, crate::wav(&[4096; 100]))],
            ..Default::default()
        })
        .unwrap();
    for _ in 0..80 {
        mixer
            .dispatch(crate::Sounds {
                plays: vec![(4, 50)],
                ..Default::default()
            })
            .unwrap();
        mixer.advance(Some(&mut pcm));
    }
    assert_eq!(pcm.len(), 80 * 400);
    assert!(pcm[0] > 0 && pcm[300] == 0);
}
