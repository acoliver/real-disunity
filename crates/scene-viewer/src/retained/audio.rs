//! Device lifetime and host-facing audio. Device startup is explicit and opt-in.
mod device;
#[cfg(test)]
mod pause_tests;
mod ring;
#[cfg(test)]
pub(super) mod test_support;
#[cfg(test)]
mod tests;
mod worker;
use super::{RetainedEvent, RetainedEventHost, RetainedHost};
use glam::Vec3;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    thread::JoinHandle,
    time::Duration,
};
pub use worldrunner_world_simulation::audio::{
    AudioCommand, AudioError, AudioReply, BusConfig, ClipHandle, DuckingDetector, DuckingRule,
    EnvelopeMode, ExistingVoices, Listener, Pitch, PlaybackOptions, VoiceHandle,
};
use worldrunner_world_simulation::audio::{
    AudioMixer, MAX_VOICES,
    headless::{AudioSink, BufferSink, HashSink},
};

#[derive(Clone, Debug)]
pub enum AudioCapture {
    Hash(Box<HashSink>),
    Buffer(BufferSink),
}
impl AudioSink for AudioCapture {
    fn accept(&mut self, frames: &[[f32; 2]]) {
        match self {
            Self::Hash(sink) => sink.accept(frames),
            Self::Buffer(sink) => sink.accept(frames),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioUnavailable {
    NotStarted,
    NullDevice,
    NoDevice,
    OpenFailed,
    UnsupportedConfig,
    DeviceLost,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioStatus {
    Ready { sample_rate: u32 },
    Unavailable(AudioUnavailable),
    Closed,
}
#[derive(Debug, thiserror::Error)]
pub enum AudioServiceError {
    #[error(transparent)]
    Audio(#[from] AudioError),
    #[error("audio device is not available: {0:?}")]
    Unavailable(AudioStatus),
    #[error("audio device startup is only permitted before admitting voices")]
    Busy,
}
struct State {
    mixer: AudioMixer,
    pending: VecDeque<(VoiceHandle, u64)>,
}
impl State {
    fn new() -> Self {
        Self {
            mixer: AudioMixer::new(48000).expect("valid output rate"),
            pending: VecDeque::with_capacity(MAX_VOICES),
        }
    }
}
/// Host calls may lock the mixer. The device callback never accesses this lock;
/// a worker renders into a fixed atomic stereo ring and the callback only reads it.
pub struct AudioService {
    state: Arc<Mutex<State>>,
    status: AudioStatus,
    status_pending: bool,
    detail: Option<String>,
    ring: Option<Arc<ring::Ring>>,
    stream: Option<cpal::Stream>,
    worker: Option<JoinHandle<()>>,
    fractional_frames: u128,
    capture: Option<AudioCapture>,
}
impl Default for AudioService {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State::new())),
            status: AudioStatus::Unavailable(AudioUnavailable::NotStarted),
            status_pending: false,
            detail: None,
            ring: None,
            stream: None,
            worker: None,
            fractional_frames: 0,
            capture: None,
        }
    }
}
impl AudioService {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("audio mixer poisoned")
    }
    pub fn status(&self) -> AudioStatus {
        if self
            .ring
            .as_ref()
            .is_some_and(|ring| ring.lost.load(std::sync::atomic::Ordering::Acquire))
        {
            AudioStatus::Unavailable(AudioUnavailable::DeviceLost)
        } else {
            self.status
        }
    }
    pub fn device_error(&self) -> Option<&str> {
        self.detail.as_deref()
    }
    pub fn load_wav(&mut self, bytes: &[u8]) -> Result<ClipHandle, AudioServiceError> {
        if self.status == AudioStatus::Closed {
            return Err(AudioServiceError::Unavailable(self.status));
        }
        Ok(self.lock().mixer.load_wav(bytes)?)
    }
    /// Loads interleaved stereo i16 samples at `rate`, with no WAV wrapper.
    /// Uses the same status check as `load_wav`.
    pub fn load_pcm(
        &mut self,
        rate: u32,
        samples: &[[i16; 2]],
    ) -> Result<ClipHandle, AudioServiceError> {
        if self.status == AudioStatus::Closed {
            return Err(AudioServiceError::Unavailable(self.status));
        }
        Ok(self.lock().mixer.load_pcm(rate, samples)?)
    }
    /// Unloads a clip, returning its decoded byte count. Uses the same status
    /// check as `load_wav`. Unloading a clip with active voices returns
    /// `ClipInUse` and changes nothing.
    pub fn unload(&mut self, handle: &ClipHandle) -> Result<usize, AudioServiceError> {
        if self.status == AudioStatus::Closed {
            return Err(AudioServiceError::Unavailable(self.status));
        }
        Ok(self.lock().mixer.unload(handle)?)
    }
    /// Null-device playback is explicit simulated playback, never a Ready device.
    pub fn play(&mut self, clip: &ClipHandle, gain: f32) -> Result<VoiceHandle, AudioServiceError> {
        self.play_with_options(clip, PlaybackOptions::new(gain))
    }
    pub fn play_on_bus(
        &mut self,
        clip: &ClipHandle,
        gain: f32,
        bus: &str,
    ) -> Result<VoiceHandle, AudioServiceError> {
        self.play_with_options(
            clip,
            PlaybackOptions {
                bus: Some(bus.into()),
                ..PlaybackOptions::new(gain)
            },
        )
    }
    pub fn play_with_options(
        &mut self,
        clip: &ClipHandle,
        options: PlaybackOptions,
    ) -> Result<VoiceHandle, AudioServiceError> {
        if !matches!(
            self.status(),
            AudioStatus::Ready { .. } | AudioStatus::Unavailable(AudioUnavailable::NullDevice)
        ) {
            return Err(AudioServiceError::Unavailable(self.status()));
        }
        let mut state = self.state.lock().expect("audio mixer poisoned");
        if state.mixer.occupied_voices() + state.pending.len() == MAX_VOICES {
            return Err(AudioError::VoiceLimit.into());
        }
        Ok(state.mixer.play_with_options(clip, options)?)
    }
    /// Starts every entry on the same output frame, or none if any is refused.
    /// Uses the same status check as `play`; undelivered completions count
    /// towards the voice limit.
    pub fn play_together(
        &mut self,
        entries: Vec<(ClipHandle, PlaybackOptions)>,
    ) -> Result<Vec<VoiceHandle>, AudioServiceError> {
        if !matches!(
            self.status(),
            AudioStatus::Ready { .. } | AudioStatus::Unavailable(AudioUnavailable::NullDevice)
        ) {
            return Err(AudioServiceError::Unavailable(self.status()));
        }
        let mut state = self.lock();
        if state.mixer.occupied_voices() + state.pending.len() + entries.len() > MAX_VOICES {
            return Err(AudioError::VoiceLimit.into());
        }
        Ok(state.mixer.play_together(entries)?)
    }
    pub fn pause_mask(&self) -> Result<u32, AudioServiceError> {
        self.require_open()?;
        Ok(self
            .state
            .lock()
            .expect("audio mixer poisoned")
            .mixer
            .pause_mask())
    }
    /// Controls affect subsequent mixing; queued device samples are not withdrawn.
    pub fn pause(&mut self, bits: u32, existing: ExistingVoices) -> Result<(), AudioServiceError> {
        self.command(AudioCommand::Pause { bits, existing })?;
        Ok(())
    }
    pub fn resume(&mut self, bits: u32) -> Result<(), AudioServiceError> {
        self.command(AudioCommand::Resume { bits })?;
        Ok(())
    }
    pub fn configure_bus(
        &mut self,
        name: &str,
        config: BusConfig,
    ) -> Result<(), AudioServiceError> {
        self.require_open()?;
        Ok(self
            .state
            .lock()
            .expect("audio mixer poisoned")
            .mixer
            .configure_bus(name, config)?)
    }
    pub fn replace_ducking_rules(
        &mut self,
        rules: Vec<DuckingRule>,
    ) -> Result<(), AudioServiceError> {
        self.require_open()?;
        Ok(self
            .state
            .lock()
            .expect("audio mixer poisoned")
            .mixer
            .replace_ducking_rules(rules)?)
    }
    /// Already queued device samples drain within the 2048-frame handoff bound.
    pub fn stop(&mut self, voice: &VoiceHandle) -> bool {
        let mut state = self.state.lock().expect("audio mixer poisoned");
        if let Some(index) = state.pending.iter().position(|(handle, _)| handle == voice) {
            state.pending.remove(index);
            return true;
        }
        state.mixer.stop(voice)
    }
    pub fn set_master_gain(&mut self, gain: f32) -> Result<(), AudioServiceError> {
        self.require_open()?;
        Ok(self
            .state
            .lock()
            .expect("audio mixer poisoned")
            .mixer
            .set_master_gain(gain)?)
    }
    pub fn set_mute(&mut self, muted: bool) -> Result<(), AudioServiceError> {
        self.require_open()?;
        self.state
            .lock()
            .expect("audio mixer poisoned")
            .mixer
            .set_mute(muted);
        Ok(())
    }
    /// Installs a capture for the null device, returning the previous one.
    pub fn set_capture(
        &mut self,
        capture: AudioCapture,
    ) -> Result<Option<AudioCapture>, AudioServiceError> {
        let status = self.status();
        if status != AudioStatus::Unavailable(AudioUnavailable::NullDevice) {
            return Err(AudioServiceError::Unavailable(status));
        }
        Ok(self.capture.replace(capture))
    }
    /// Removes and returns the capture in every service status.
    pub fn take_capture(&mut self) -> Option<AudioCapture> {
        self.capture.take()
    }
    pub fn set_listener(&mut self, listener: Listener) -> Result<(), AudioServiceError> {
        self.require_open()?;
        self.lock().mixer.set_listener(listener);
        Ok(())
    }
    pub fn set_voice_position(
        &mut self,
        voice: &VoiceHandle,
        position: Vec3,
    ) -> Result<bool, AudioServiceError> {
        self.require_open()?;
        Ok(self.lock().mixer.set_voice_position(voice, position)?)
    }
    pub fn voice_frames(
        &self,
        clip: &ClipHandle,
        pitch: Pitch,
        start_frame: u64,
    ) -> Result<u64, AudioServiceError> {
        self.require_open()?;
        Ok(self.lock().mixer.voice_frames(clip, pitch, start_frame)?)
    }
    pub fn command(&mut self, command: AudioCommand) -> Result<AudioReply, AudioServiceError> {
        Ok(match command {
            AudioCommand::Play { clip, gain } => AudioReply::Playing(self.play(&clip, gain)?),
            AudioCommand::PlayOnBus { clip, gain, bus } => {
                AudioReply::Playing(self.play_on_bus(&clip, gain, &bus)?)
            }
            AudioCommand::PlayWithOptions { clip, options } => {
                AudioReply::Playing(self.play_with_options(&clip, options)?)
            }
            AudioCommand::Stop(voice) => AudioReply::Stopped(self.stop(&voice)),
            control => {
                self.require_open()?;
                self.state
                    .lock()
                    .expect("audio mixer poisoned")
                    .mixer
                    .command(control)?
            }
        })
    }
    fn require_open(&self) -> Result<(), AudioServiceError> {
        if self.status == AudioStatus::Closed {
            return Err(AudioServiceError::Unavailable(self.status));
        }
        Ok(())
    }
    pub(super) fn null_device(&mut self) {
        self.stop_device();
        self.state
            .lock()
            .expect("audio mixer poisoned")
            .mixer
            .set_output_rate(48000)
            .expect("empty null mixer");
        self.set_status(AudioStatus::Unavailable(AudioUnavailable::NullDevice));
    }
    fn set_status(&mut self, status: AudioStatus) {
        self.status = status;
        self.status_pending = true;
    }
    pub(super) fn advance(&mut self, elapsed: Duration) {
        if self.status != AudioStatus::Unavailable(AudioUnavailable::NullDevice) {
            return;
        }
        let mut state = self.state.lock().expect("audio mixer poisoned");
        let scaled =
            elapsed.as_nanos() * u128::from(state.mixer.output_rate()) + self.fractional_frames;
        let mut frames = scaled / 1_000_000_000;
        self.fractional_frames = scaled % 1_000_000_000;
        let mut output = [[0.0; 2]; ring::BLOCK];
        while frames != 0 {
            let count = usize::try_from(frames.min(ring::BLOCK as u128)).expect("bounded block");
            state.mixer.render(&mut output[..count]);
            if let Some(capture) = &mut self.capture {
                capture.accept(&output[..count]);
            }
            frames -= count as u128;
        }
    }
    pub(super) fn take_event(&mut self) -> Option<RetainedEvent> {
        if self.status() != self.status {
            self.stop_device();
            self.set_status(AudioStatus::Unavailable(AudioUnavailable::DeviceLost));
        }
        if self.status_pending {
            self.status_pending = false;
            return Some(RetainedEvent::AudioStatusChanged {
                status: self.status,
            });
        }
        let mut state = self.state.lock().expect("audio mixer poisoned");
        let voice = if let Some(ring) = &self.ring {
            if state
                .pending
                .front()
                .is_some_and(|(_, end)| *end <= ring.consumed())
            {
                state.pending.pop_front().map(|(voice, _)| voice)
            } else {
                None
            }
        } else {
            state.mixer.take_finished()
        };
        voice.map(|voice| RetainedEvent::AudioFinished { voice })
    }
    pub(super) fn next_wakeup(&self) -> Option<std::time::Instant> {
        if self.status_pending {
            return Some(std::time::Instant::now());
        }
        self.ring
            .as_ref()
            .map(|_| std::time::Instant::now() + Duration::from_millis(5))
    }
    pub(super) fn shutdown(&mut self) {
        self.stop_device();
        self.status = AudioStatus::Closed;
        self.status_pending = false;
    }
    fn stop_device(&mut self) {
        if let Some(ring) = &self.ring {
            ring.running
                .store(false, std::sync::atomic::Ordering::Release);
        }
        self.stream.take();
        if let Some(worker) = self.worker.take() {
            worker.join().expect("audio mixer worker panicked");
        }
        self.ring = None;
        let mut state = self.state.lock().expect("audio mixer poisoned");
        state.mixer.clear_voices();
        state.pending.clear();
    }
}
impl Drop for AudioService {
    fn drop(&mut self) {
        self.shutdown();
    }
}
impl RetainedHost {
    pub fn audio(&mut self) -> &mut AudioService {
        &mut self.audio
    }
}
impl RetainedEventHost<'_> {
    pub fn audio(&mut self) -> &mut AudioService {
        self.host.audio()
    }
}
