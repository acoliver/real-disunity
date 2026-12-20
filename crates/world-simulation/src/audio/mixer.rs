#[cfg(test)]
mod pause_tests;

use super::buses::Routing;
use super::{
    AudioCommand, AudioError, AudioReply, BusConfig, Clip, ClipHandle, DuckingRule, ExistingVoices,
    MAX_CLIPS, MAX_DECODED_BYTES, MAX_VOICES, Owner, Pitch, PlaybackOptions, VoiceHandle,
    small_float, validate_gain, validate_rate,
};
use std::{collections::VecDeque, sync::Arc};

struct Voice {
    handle: VoiceHandle,
    clip: Clip,
    position: u64,
    step: u64,
    gain: f32,
    bus: Option<usize>,
    pause_eligible: bool,
    suspended: bool,
}

/// Linear interpolation with a held final sample, integer rational phase and
/// hard clipping after summing all voices. Mute advances time normally.
/// Render writes caller storage without allocating. Completions occupy voice
/// capacity until drained, so neither render nor an unattended consumer can grow it.
pub struct AudioMixer {
    owner: Owner,
    rate: u32,
    clips: Vec<Clip>,
    decoded_bytes: usize,
    voices: Vec<Voice>,
    finished: VecDeque<VoiceHandle>,
    generation: u64,
    master: f32,
    muted: bool,
    pause_mask: u32,
    routing: Routing,
}
impl AudioMixer {
    pub fn new(output_rate: u32) -> Result<Self, AudioError> {
        validate_rate(output_rate)?;
        Ok(Self {
            owner: Owner(Arc::new(())),
            rate: output_rate,
            clips: Vec::new(),
            decoded_bytes: 0,
            voices: Vec::with_capacity(MAX_VOICES),
            finished: VecDeque::with_capacity(MAX_VOICES),
            generation: 0,
            master: 1.0,
            muted: false,
            pause_mask: 0,
            routing: Routing::default(),
        })
    }
    pub fn output_rate(&self) -> u32 {
        self.rate
    }
    pub fn active_voices(&self) -> usize {
        self.voices.len()
    }
    pub fn pause_mask(&self) -> u32 {
        self.pause_mask
    }
    /// ORs reasons and optionally suspends existing eligible voices. A zero-bit
    /// call still sweeps when another reason is held; Continue never unsuspends.
    pub fn pause(&mut self, bits: u32, existing: ExistingVoices) {
        self.pause_mask |= bits;
        if self.pause_mask != 0 && existing == ExistingVoices::Suspend {
            for voice in &mut self.voices {
                if voice.pause_eligible {
                    voice.suspended = true;
                }
            }
        }
    }
    /// Only final aggregate clearance releases suspension, without moving cursors.
    pub fn resume(&mut self, bits: u32) {
        let previous = self.pause_mask;
        self.pause_mask &= !bits;
        if previous != 0 && self.pause_mask == 0 {
            for voice in &mut self.voices {
                voice.suspended = false;
            }
        }
    }
    /// Output reconfiguration is only valid before admitting voices.
    /// Independent pause reasons survive reconfiguration.
    pub fn set_output_rate(&mut self, rate: u32) -> Result<(), AudioError> {
        validate_rate(rate)?;
        if self.occupied_voices() != 0 {
            return Err(AudioError::OutputBusy);
        }
        self.rate = rate;
        self.routing.reset(self.rate);
        Ok(())
    }
    pub fn occupied_voices(&self) -> usize {
        self.voices.len() + self.finished.len()
    }
    pub fn load_wav(&mut self, bytes: &[u8]) -> Result<ClipHandle, AudioError> {
        if self.clips.len() == MAX_CLIPS {
            return Err(AudioError::ClipLimit);
        }
        let clip = Clip::from_wav(bytes)?;
        let size = std::mem::size_of_val(clip.samples());
        if self.decoded_bytes + size > MAX_DECODED_BYTES {
            return Err(AudioError::ClipLimit);
        }
        let handle = ClipHandle {
            owner: self.owner.clone(),
            index: self.clips.len(),
        };
        self.clips.push(clip);
        self.decoded_bytes += size;
        Ok(handle)
    }
    pub fn play(&mut self, clip: &ClipHandle, gain: f32) -> Result<VoiceHandle, AudioError> {
        self.play_with_options(clip, PlaybackOptions::new(gain))
    }
    pub fn play_on_bus(
        &mut self,
        clip: &ClipHandle,
        gain: f32,
        bus: &str,
    ) -> Result<VoiceHandle, AudioError> {
        self.play_with_options(
            clip,
            PlaybackOptions {
                bus: Some(bus.into()),
                ..PlaybackOptions::new(gain)
            },
        )
    }
    /// Resolves the bus, then validates gain, owner, pitch, start frame, capacity and pause
    /// admission in that order. Refused starts allocate neither an identity nor a slot.
    pub fn play_with_options(
        &mut self,
        clip: &ClipHandle,
        mut options: PlaybackOptions,
    ) -> Result<VoiceHandle, AudioError> {
        let bus = options
            .bus
            .take()
            .map(|name| self.routing.index(&name))
            .transpose()?;
        self.admit_voice(clip, &options, bus)
    }
    /// Output frames a voice started now with these settings renders before it completes,
    /// at the current output rate.
    pub fn voice_frames(
        &self,
        clip: &ClipHandle,
        pitch: Pitch,
        start_frame: u64,
    ) -> Result<u64, AudioError> {
        if clip.owner != self.owner {
            return Err(AudioError::UnknownClip);
        }
        let step = Self::voice_step(&self.clips[clip.index], pitch, start_frame)?;
        let remaining =
            (self.clips[clip.index].samples().len() as u64 - start_frame) * u64::from(self.rate);
        Ok(remaining.div_ceil(step))
    }
    /// The phase step of a voice, refusing a pitch that would never advance the clip and a
    /// start at or past its end.
    fn voice_step(clip: &Clip, pitch: Pitch, start_frame: u64) -> Result<u64, AudioError> {
        let step = (u64::from(clip.sample_rate()) * u64::from(pitch.units())) >> 16;
        if step == 0 {
            return Err(AudioError::InvalidPitch);
        }
        if start_frame >= clip.samples().len() as u64 {
            return Err(AudioError::StartBeyondEnd);
        }
        Ok(step)
    }
    pub fn configure_bus(&mut self, name: &str, config: BusConfig) -> Result<(), AudioError> {
        self.routing.configure(name, config)
    }
    pub fn replace_ducking_rules(&mut self, rules: Vec<DuckingRule>) -> Result<(), AudioError> {
        self.routing.replace(rules, self.rate)
    }
    fn admit_voice(
        &mut self,
        clip: &ClipHandle,
        options: &PlaybackOptions,
        bus: Option<usize>,
    ) -> Result<VoiceHandle, AudioError> {
        let PlaybackOptions {
            gain,
            pause_eligible,
            pitch,
            start_frame,
            ..
        } = *options;
        validate_gain(gain)?;
        if clip.owner != self.owner {
            return Err(AudioError::UnknownClip);
        }
        let step = Self::voice_step(&self.clips[clip.index], pitch, start_frame)?;
        if self.occupied_voices() == MAX_VOICES {
            return Err(AudioError::VoiceLimit);
        }
        if pause_eligible && self.pause_mask != 0 {
            return Err(AudioError::Paused);
        }
        self.generation = self
            .generation
            .checked_add(1)
            .expect("audio voice identity exhausted");
        let handle = VoiceHandle {
            owner: self.owner.clone(),
            generation: self.generation,
        };
        self.voices.push(Voice {
            handle: handle.clone(),
            clip: self.clips[clip.index].clone(),
            position: start_frame * u64::from(self.rate),
            step,
            gain,
            bus,
            pause_eligible,
            suspended: false,
        });
        Ok(handle)
    }
    /// Explicit stop produces no natural-completion event.
    pub fn stop(&mut self, handle: &VoiceHandle) -> bool {
        let Some(index) = self.voices.iter().position(|voice| &voice.handle == handle) else {
            return false;
        };
        self.voices.remove(index);
        true
    }
    pub fn set_master_gain(&mut self, gain: f32) -> Result<(), AudioError> {
        validate_gain(gain)?;
        self.master = gain;
        Ok(())
    }
    pub fn set_mute(&mut self, muted: bool) {
        self.muted = muted;
    }
    pub fn command(&mut self, command: AudioCommand) -> Result<AudioReply, AudioError> {
        Ok(match command {
            AudioCommand::Play { clip, gain } => AudioReply::Playing(self.play(&clip, gain)?),
            AudioCommand::PlayOnBus { clip, gain, bus } => {
                AudioReply::Playing(self.play_on_bus(&clip, gain, &bus)?)
            }
            AudioCommand::PlayWithOptions { clip, options } => {
                AudioReply::Playing(self.play_with_options(&clip, options)?)
            }
            AudioCommand::PauseMask => AudioReply::PauseMask(self.pause_mask()),
            AudioCommand::Pause { bits, existing } => {
                self.pause(bits, existing);
                AudioReply::Applied
            }
            AudioCommand::Resume { bits } => {
                self.resume(bits);
                AudioReply::Applied
            }
            AudioCommand::ConfigureBus { name, config } => {
                self.configure_bus(&name, config)?;
                AudioReply::Applied
            }
            AudioCommand::DuckingRules(rules) => {
                self.replace_ducking_rules(rules)?;
                AudioReply::Applied
            }
            AudioCommand::Stop(voice) => AudioReply::Stopped(self.stop(&voice)),
            AudioCommand::MasterGain(gain) => {
                self.set_master_gain(gain)?;
                AudioReply::Applied
            }
            AudioCommand::Mute(muted) => {
                self.set_mute(muted);
                AudioReply::Applied
            }
        })
    }
    pub fn take_finished(&mut self) -> Option<VoiceHandle> {
        self.finished.pop_front()
    }
    /// Clears voices, endings and ducking envelopes, preserving pause reasons.
    pub fn clear_voices(&mut self) {
        self.voices.clear();
        self.finished.clear();
        self.routing.reset(self.rate);
    }
    pub fn render(&mut self, output: &mut [[f32; 2]]) {
        for frame in output {
            *frame = [0.0; 2];
            self.mix_frame(frame);
            for sample in frame {
                *sample = if self.muted {
                    0.0
                } else {
                    (*sample * self.master).clamp(-1.0, 1.0)
                };
            }
            let mut index = 0;
            while index < self.voices.len() {
                let voice = &self.voices[index];
                if !voice.suspended
                    && voice.position >= voice.clip.samples().len() as u64 * u64::from(self.rate)
                {
                    self.finished.push_back(self.voices.remove(index).handle);
                } else {
                    index += 1;
                }
            }
        }
    }
    fn mix_frame(&mut self, frame: &mut [f32; 2]) {
        let mut samples = [[0.0; 2]; MAX_VOICES];
        self.routing.begin_frame();
        for (voice, sample) in self.voices.iter_mut().zip(&mut samples) {
            if voice.suspended {
                continue;
            }
            *sample = voice_sample(voice, self.rate);
            if let Some(bus) = voice.bus {
                self.routing.observe(bus, *sample);
            }
        }
        self.routing.advance();
        for (voice, sample) in self.voices.iter().zip(samples) {
            for channel in 0..2 {
                frame[channel] += if let Some(bus) = voice.bus {
                    sample[channel] * self.routing.gain(bus)
                } else {
                    sample[channel]
                };
            }
        }
    }
}
fn voice_sample(voice: &mut Voice, rate: u32) -> [f32; 2] {
    let index = usize::try_from(voice.position / u64::from(rate)).expect("bounded clip position");
    let samples = voice.clip.samples();
    let next = (index + 1).min(samples.len() - 1);
    let fraction =
        small_float(u32::try_from(voice.position % u64::from(rate)).expect("rate remainder"))
            / small_float(rate);
    let frame = std::array::from_fn(|channel| {
        (samples[index][channel] + (samples[next][channel] - samples[index][channel]) * fraction)
            * voice.gain
    });
    voice.position += voice.step;
    frame
}
