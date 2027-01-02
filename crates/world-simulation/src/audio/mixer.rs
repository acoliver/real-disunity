#[cfg(test)]
mod pause_tests;
#[cfg(test)]
mod voice_pause_tests;

use super::buses::Routing;
use super::positional::{PositionalState, check_position};
use super::wav::Source;
use super::{
    AudioCommand, AudioError, AudioReply, BusConfig, Clip, ClipHandle, DuckingRule, ExistingVoices,
    Listener, MAX_CLIPS, MAX_DECODED_BYTES, MAX_VOICES, Owner, Pitch, PlaybackOptions, Positional,
    VoiceHandle, small_float, validate_gain, validate_rate,
};
use glam::Vec3;
use std::{collections::VecDeque, sync::Arc};

struct LoadedClip {
    generation: u64,
    clip: Source,
}

/// Where a live voice stands, in source frames times the output rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoicePhase {
    pub position: u64,
    /// Added per output frame; zero while the voice is paused or suspended.
    pub step: u64,
    /// The clip's length in the same units.
    pub end: u64,
    /// Whether the voice starts the clip again at `end`.
    pub looping: bool,
}
impl VoicePhase {
    /// Phase after `frames` more output frames: held at the end, or wrapped for a loop.
    pub fn after(&self, frames: u64) -> u64 {
        let position = self.position + self.step * frames;
        if self.looping {
            position % self.end
        } else {
            position.min(self.end)
        }
    }
}

struct Voice {
    handle: VoiceHandle,
    clip_index: usize,
    clip: Source,
    position: u64,
    step: u64,
    gain: f32,
    bus: Option<usize>,
    pause_eligible: bool,
    suspended: bool,
    paused: bool,
    looping: bool,
    positional: Option<PositionalState>,
}
impl Voice {
    /// The clip's length in phase units.
    fn end(&self, rate: u32) -> u64 {
        self.clip.frame_count() as u64 * u64::from(rate)
    }
}

/// Linear interpolation with a held final sample (a looping voice blends into its
/// first sample instead), integer rational phase and hard clipping after summing
/// all voices. Mute advances time normally.
/// Render writes caller storage without allocating. Completions occupy voice
/// capacity until drained, so neither render nor an unattended consumer can grow it.
pub struct AudioMixer {
    owner: Owner,
    rate: u32,
    clips: Vec<Option<LoadedClip>>,
    clip_generation: u64,
    decoded_bytes: usize,
    voices: Vec<Voice>,
    finished: VecDeque<VoiceHandle>,
    generation: u64,
    master: f32,
    muted: bool,
    pause_mask: u32,
    routing: Routing,
    listener: Option<Listener>,
}
impl AudioMixer {
    pub fn new(output_rate: u32) -> Result<Self, AudioError> {
        validate_rate(output_rate)?;
        Ok(Self {
            owner: Owner(Arc::new(())),
            rate: output_rate,
            clips: Vec::new(),
            clip_generation: 0,
            decoded_bytes: 0,
            voices: Vec::with_capacity(MAX_VOICES),
            finished: VecDeque::with_capacity(MAX_VOICES),
            generation: 0,
            master: 1.0,
            muted: false,
            pause_mask: 0,
            routing: Routing::default(),
            listener: None,
        })
    }
    pub fn output_rate(&self) -> u32 {
        self.rate
    }
    pub fn active_voices(&self) -> usize {
        self.voices.len()
    }
    /// Live voices and their phases, in admission order.
    pub fn voice_phases(&self) -> impl Iterator<Item = (&VoiceHandle, VoicePhase)> {
        self.voices.iter().map(|voice| {
            let silent = voice.paused || voice.suspended;
            let phase = VoicePhase {
                position: voice.position,
                step: if silent { 0 } else { voice.step },
                end: voice.end(self.rate),
                looping: voice.looping,
            };
            (&voice.handle, phase)
        })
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
        self.routing.reset(rate)?;
        self.rate = rate;
        Ok(())
    }
    pub fn occupied_voices(&self) -> usize {
        self.voices.len() + self.finished.len()
    }
    pub fn load_wav(&mut self, bytes: &[u8]) -> Result<ClipHandle, AudioError> {
        self.admit_clip(Clip::from_wav(bytes)?.into())
    }
    /// Loads interleaved stereo i16 samples at `rate`, with no WAV wrapper. The
    /// samples stay 16-bit until mixing and count as four bytes per frame towards
    /// the decoded-memory total, so a track of 5,128,708 frames costs 20,514,832 bytes.
    pub fn load_pcm(&mut self, rate: u32, samples: &[[i16; 2]]) -> Result<ClipHandle, AudioError> {
        self.load_shared_pcm(rate, samples.into())
    }
    /// Like `load_pcm`, without copying the samples.
    pub fn load_shared_pcm(
        &mut self,
        rate: u32,
        samples: Arc<[[i16; 2]]>,
    ) -> Result<ClipHandle, AudioError> {
        self.admit_clip(Source::from_pcm(rate, samples)?)
    }
    fn admit_clip(&mut self, clip: Source) -> Result<ClipHandle, AudioError> {
        let size = clip.byte_len();
        if self.decoded_bytes + size > MAX_DECODED_BYTES {
            return Err(AudioError::ClipLimit);
        }
        let index = match self.clips.iter().position(Option::is_none) {
            Some(index) => index,
            None if self.clips.len() < MAX_CLIPS => {
                self.clips.push(None);
                self.clips.len() - 1
            }
            None => return Err(AudioError::ClipLimit),
        };
        let handle = ClipHandle {
            owner: self.owner.clone(),
            index,
            generation: self.clip_generation,
        };
        self.clips[index] = Some(LoadedClip {
            generation: self.clip_generation,
            clip,
        });
        self.clip_generation += 1;
        self.decoded_bytes += size;
        Ok(handle)
    }
    /// Removes a clip, returning its decoded byte count and freeing its slot for
    /// reuse. A handle to an unloaded clip is refused, including after its slot
    /// is reused. Unloading a clip that still has active voices, suspended or
    /// not, returns `ClipInUse` and changes nothing.
    pub fn unload(&mut self, handle: &ClipHandle) -> Result<usize, AudioError> {
        let size = self.clip_for(handle)?.byte_len();
        if self
            .voices
            .iter()
            .any(|voice| voice.clip_index == handle.index)
        {
            return Err(AudioError::ClipInUse);
        }
        self.clips[handle.index] = None;
        self.decoded_bytes -= size;
        Ok(size)
    }
    fn clip_for(&self, handle: &ClipHandle) -> Result<&Source, AudioError> {
        if handle.owner != self.owner {
            return Err(AudioError::UnknownClip);
        }
        self.clips
            .get(handle.index)
            .and_then(Option::as_ref)
            .filter(|loaded| loaded.generation == handle.generation)
            .map(|loaded| &loaded.clip)
            .ok_or(AudioError::UnknownClip)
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
    /// Resolves the bus, then validates gain, owner, pitch, start frame, listener and source
    /// position, capacity and pause admission in that order. Refused starts allocate neither an identity nor a slot.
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
    /// Starts every entry on the same output frame, returning handles in entry order.
    /// If any entry is refused, none starts and no identity or slot is used.
    pub fn play_together(
        &mut self,
        entries: Vec<(ClipHandle, PlaybackOptions)>,
    ) -> Result<Vec<VoiceHandle>, AudioError> {
        let voices = self.voices.len();
        let generation = self.generation;
        let started: Result<Vec<_>, _> = entries
            .into_iter()
            .map(|(clip, options)| self.play_with_options(&clip, options))
            .collect();
        if started.is_err() {
            self.voices.truncate(voices);
            self.generation = generation;
        }
        started
    }
    /// Output frames a voice started now with these settings renders before it completes,
    /// at the current output rate: `Clip::duration` times the rate, rounded up. Frames are
    /// counted while the voice is not suspended; positional gains do not change the count.
    /// A looping voice never completes; for one, this is the length of its first pass.
    pub fn voice_frames(
        &self,
        clip: &ClipHandle,
        pitch: Pitch,
        start_frame: u64,
    ) -> Result<u64, AudioError> {
        let clip = self.clip_for(clip)?;
        let step = clip.step(pitch, start_frame)?;
        let remaining = (clip.frame_count() as u64 - start_frame) * u64::from(self.rate);
        Ok(remaining.div_ceil(step))
    }
    pub fn configure_bus(&mut self, name: &str, config: BusConfig) -> Result<(), AudioError> {
        self.routing.configure(name, config)
    }
    pub fn replace_ducking_rules(&mut self, rules: Vec<DuckingRule>) -> Result<(), AudioError> {
        self.routing.replace(rules, self.rate)
    }
    fn positional_gains(&self, source: Option<Positional>) -> Result<Option<[f32; 2]>, AudioError> {
        source
            .map(|source| {
                let listener = self.listener.ok_or(AudioError::NoListener)?;
                listener.gains(&source)
            })
            .transpose()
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
            looping,
            positional,
            ..
        } = *options;
        validate_gain(gain)?;
        let clip_index = clip.index;
        let resolved = self.clip_for(clip)?;
        let step = resolved.step(pitch, start_frame)?;
        let clip = resolved.clone();
        let gains = self.positional_gains(positional)?;
        if self.occupied_voices() == MAX_VOICES {
            return Err(AudioError::VoiceLimit);
        }
        if pause_eligible && self.pause_mask != 0 {
            return Err(AudioError::Paused);
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(AudioError::IdentityExhausted)?;
        self.generation = generation;
        let handle = VoiceHandle {
            owner: self.owner.clone(),
            generation: self.generation,
        };
        self.voices.push(Voice {
            handle: handle.clone(),
            clip_index,
            clip,
            position: start_frame * u64::from(self.rate),
            step,
            gain,
            bus,
            pause_eligible,
            suspended: false,
            paused: false,
            looping,
            positional: positional
                .zip(gains)
                .map(|(source, gains)| PositionalState::new(source, gains)),
        });
        Ok(handle)
    }
    /// Pauses one voice. Returns false when the handle is no longer playing.
    pub fn pause_voice(&mut self, handle: &VoiceHandle) -> bool {
        self.set_voice_paused(handle, true)
    }
    /// Resumes one voice, leaving global suspension untouched. Returns false
    /// when the handle is no longer playing.
    pub fn resume_voice(&mut self, handle: &VoiceHandle) -> bool {
        self.set_voice_paused(handle, false)
    }
    fn set_voice_paused(&mut self, handle: &VoiceHandle, paused: bool) -> bool {
        let Some(voice) = self.voices.iter_mut().find(|voice| &voice.handle == handle) else {
            return false;
        };
        voice.paused = paused;
        true
    }
    /// Pauses or resumes several voices in one call. Returns how many voices
    /// changed state; unknown and finished handles do not count.
    pub fn set_voices_paused(&mut self, handles: &[VoiceHandle], paused: bool) -> usize {
        let mut count = 0;
        for voice in &mut self.voices {
            if paused == voice.paused {
                continue;
            }
            if handles.iter().any(|handle| &voice.handle == handle) {
                voice.paused = paused;
                count += 1;
            }
        }
        count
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
            AudioCommand::SetListener(listener) => {
                self.set_listener(listener);
                AudioReply::Applied
            }
            AudioCommand::SetVoicePosition { voice, position } => {
                AudioReply::Positioned(self.set_voice_position(&voice, position)?)
            }
        })
    }
    /// Stores the listener and retargets every positional voice.
    pub fn set_listener(&mut self, listener: Listener) {
        self.listener = Some(listener);
        for voice in &mut self.voices {
            if let Some(state) = &mut voice.positional {
                state.retarget(listener.checked_gains(state.source()));
            }
        }
    }
    pub fn listener(&self) -> Option<Listener> {
        self.listener
    }

    pub fn set_voice_position(
        &mut self,
        handle: &VoiceHandle,
        position: Vec3,
    ) -> Result<bool, AudioError> {
        check_position(position)?;
        let Some(voice) = self.voices.iter_mut().find(|voice| &voice.handle == handle) else {
            return Ok(false);
        };
        let Some(state) = &mut voice.positional else {
            return Err(AudioError::NotPositional);
        };
        let listener = self.listener.ok_or(AudioError::NoListener)?;
        state.set_position(position);
        state.retarget(listener.checked_gains(state.source()));
        Ok(true)
    }

    pub fn take_finished(&mut self) -> Option<VoiceHandle> {
        self.finished.pop_front()
    }
    /// Clears voices, endings and ducking envelopes, preserving pause reasons.
    pub fn clear_voices(&mut self) {
        self.voices.clear();
        self.finished.clear();
        self.routing.reset_envelopes();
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
                if !voice.suspended && !voice.paused && voice.position >= voice.end(self.rate) {
                    self.finished.push_back(self.voices.remove(index).handle);
                } else {
                    index += 1;
                }
            }
        }
    }
    fn mix_frame(&mut self, frame: &mut [f32; 2]) {
        if self.routing.has_rules() {
            self.mix_frame_with_rules(frame);
        } else {
            for voice in &mut self.voices {
                let sample = voice_sample(voice, self.rate).unwrap_or_default();
                let gain = voice.bus.map(|bus| self.routing.gain(bus));
                accumulate_sample(frame, sample, gain);
            }
        }
    }
    fn mix_frame_with_rules(&mut self, frame: &mut [f32; 2]) {
        let mut samples = [[0.0; 2]; MAX_VOICES];
        self.routing.begin_frame();
        for (voice, sample) in self.voices.iter_mut().zip(&mut samples) {
            let Some(mixed) = voice_sample(voice, self.rate) else {
                continue;
            };
            *sample = mixed;
            if let Some(bus) = voice.bus {
                self.routing.observe(bus, *sample);
            }
        }
        self.routing.advance();
        for (voice, sample) in self.voices.iter().zip(samples) {
            let gain = voice.bus.map(|bus| self.routing.gain(bus));
            accumulate_sample(frame, sample, gain);
        }
    }
}
fn accumulate_sample(frame: &mut [f32; 2], sample: [f32; 2], gain: Option<f32>) {
    for channel in 0..2 {
        frame[channel] += match gain {
            Some(gain) => sample[channel] * gain,
            None => sample[channel],
        };
    }
}
fn voice_sample(voice: &mut Voice, rate: u32) -> Option<[f32; 2]> {
    if voice.suspended || voice.paused {
        return None;
    }
    let index = usize::try_from(voice.position / u64::from(rate)).ok()?;
    let last = voice.clip.frame_count() - 1;
    let next = if index < last {
        index + 1
    } else if voice.looping {
        0
    } else {
        last
    };
    let fraction =
        small_float(u32::try_from(voice.position % u64::from(rate)).ok()?) / small_float(rate);
    let frame = std::array::from_fn(|channel| {
        let current = voice.clip.sample(index, channel);
        (current + (voice.clip.sample(next, channel) - current) * fraction) * voice.gain
    });
    voice.position += voice.step;
    if voice.looping {
        voice.position %= voice.end(rate);
    }
    Some(match &mut voice.positional {
        Some(positional) => positional.apply(frame),
        None => frame,
    })
}
