//! Device lifetime and host-facing audio. Device startup is explicit and opt-in.
mod device;
#[cfg(test)]
mod pause_tests;
#[cfg(test)]
mod position_tests;
mod ring;
#[cfg(test)]
pub(super) mod test_support;
#[cfg(test)]
mod tests;
pub(super) mod tracks;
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
    AudioMixer, MAX_VOICES, VoicePhase,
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
/// A voice's phase at the start of a block.
struct VoiceSpan {
    handle: VoiceHandle,
    phase: VoicePhase,
    finished: bool,
}

/// One block of rendered output, on the same frame count the device consumes.
struct BlockRecord {
    start: u64,
    end: u64,
    voices: Vec<VoiceSpan>,
}
impl BlockRecord {
    fn position(&self, voice: &VoiceHandle, consumed: u64) -> Option<u64> {
        let span = self.voices.iter().find(|span| &span.handle == voice)?;
        let played = consumed.min(self.end) - self.start;
        Some(span.phase.after(played))
    }
}

/// Where a voice stopped, kept after it ends or the device is lost.
struct RetainedPosition {
    handle: VoiceHandle,
    position: u64,
    rate: u32,
}

struct State {
    mixer: AudioMixer,
    pending: VecDeque<(VoiceHandle, u64)>,
    blocks: VecDeque<BlockRecord>,
    retained: VecDeque<RetainedPosition>,
}
impl State {
    fn new() -> Self {
        Self {
            mixer: AudioMixer::new(48000).expect("valid output rate"),
            pending: VecDeque::with_capacity(MAX_VOICES),
            blocks: VecDeque::with_capacity(ring::POSITION_RECORDS),
            retained: VecDeque::with_capacity(MAX_VOICES),
        }
    }
    /// Renders one block that starts at output frame `start` and records where
    /// each voice stood, so its position can follow the frames that are played.
    fn render(&mut self, start: u64, output: &mut [[f32; 2]]) {
        let mut voices: Vec<_> = self
            .mixer
            .voice_phases()
            .map(|(handle, phase)| VoiceSpan {
                handle: handle.clone(),
                phase,
                finished: false,
            })
            .collect();
        self.mixer.render(output);
        let end = start + output.len() as u64;
        while let Some(handle) = self.mixer.take_finished() {
            for span in &mut voices {
                span.finished |= span.handle == handle;
            }
            self.pending.push_back((handle, end));
        }
        // A full ring holds POSITION_RECORDS blocks, so a displaced one was played.
        if self.blocks.len() == ring::POSITION_RECORDS
            && let Some(played) = self.blocks.pop_front()
        {
            for span in played.voices.into_iter().filter(|span| span.finished) {
                self.retain(span.handle, span.phase.end);
            }
        }
        self.blocks.push_back(BlockRecord { start, end, voices });
    }
    fn retain(&mut self, handle: VoiceHandle, position: u64) {
        if self.retained.len() == MAX_VOICES {
            self.retained.pop_front();
        }
        self.retained.push_back(RetainedPosition {
            handle,
            position,
            rate: self.mixer.output_rate(),
        });
    }
    /// Position in source frames once the device has played `consumed` frames.
    fn played_position(&self, voice: &VoiceHandle, consumed: u64) -> Option<u64> {
        let recorded = self
            .blocks
            .iter()
            .rev()
            .filter(|block| block.start <= consumed)
            .find_map(|block| block.position(voice, consumed));
        if let Some(position) = recorded {
            return Some(position / u64::from(self.mixer.output_rate()));
        }
        self.retained
            .iter()
            .find(|entry| &entry.handle == voice)
            .map(|entry| entry.position / u64::from(entry.rate))
    }
    /// Whether a voice is live or its ending is undelivered.
    fn holds(&self, voice: &VoiceHandle) -> bool {
        self.mixer.voice_phases().any(|(live, _)| live == voice)
            || self.pending.iter().any(|(ended, _)| ended == voice)
    }
    /// Stops a live voice, or withdraws its undelivered ending.
    fn stop(&mut self, voice: &VoiceHandle) -> bool {
        if let Some(index) = self.pending.iter().position(|(handle, _)| handle == voice) {
            self.pending.remove(index);
            return true;
        }
        self.mixer.stop(voice)
    }
    /// Keeps every recorded voice's played position when the device is lost.
    fn retain_played(&mut self, consumed: u64) {
        let mut played: Vec<(VoiceHandle, u64)> = Vec::new();
        for block in self.blocks.iter().rev().filter(|b| b.start <= consumed) {
            for span in &block.voices {
                if played.iter().any(|(handle, _)| handle == &span.handle) {
                    continue;
                }
                if let Some(position) = block.position(&span.handle, consumed) {
                    played.push((span.handle.clone(), position));
                }
            }
        }
        // Oldest first, so that a full list drops ended voices before live ones.
        for (handle, position) in played.into_iter().rev() {
            self.retain(handle, position);
        }
        self.blocks.clear();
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
    rendered_frames: u64,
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
            rendered_frames: 0,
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
    /// Like `load_pcm`, without copying the samples.
    pub fn load_shared_pcm(
        &mut self,
        rate: u32,
        samples: Arc<[[i16; 2]]>,
    ) -> Result<ClipHandle, AudioServiceError> {
        if self.status == AudioStatus::Closed {
            return Err(AudioServiceError::Unavailable(self.status));
        }
        Ok(self.lock().mixer.load_shared_pcm(rate, samples)?)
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
        self.lock().stop(voice)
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
    /// Pauses one voice. Returns false when the handle is no longer playing.
    pub fn pause_voice(&mut self, voice: &VoiceHandle) -> bool {
        self.lock().mixer.pause_voice(voice)
    }
    /// Resumes one voice, leaving global suspension untouched. Returns false
    /// when the handle is no longer playing.
    pub fn resume_voice(&mut self, voice: &VoiceHandle) -> bool {
        self.lock().mixer.resume_voice(voice)
    }
    /// Pauses or resumes several voices in one lock. Returns how many voices
    /// changed state.
    pub fn set_voices_paused(&mut self, handles: &[VoiceHandle], paused: bool) -> usize {
        self.lock().mixer.set_voices_paused(handles, paused)
    }
    /// How far the device has played a voice, in whole source frames at the clip
    /// rate. It never goes backwards, except that a looping voice returns to zero
    /// each time the clip starts again. It is `None` until the voice's first block
    /// starts to play. After a natural end it stays at the clip's end, and after
    /// device loss at the last played frame, until 32 later voices displace it.
    /// A stopped voice reports `None` once its recorded blocks are replaced.
    /// With the null device, rendered frames count as played.
    pub fn played_position(&self, voice: &VoiceHandle) -> Option<u64> {
        let state = self.lock();
        state.played_position(voice, self.played_frames())
    }
    fn played_frames(&self) -> u64 {
        self.ring
            .as_ref()
            .map_or(self.rendered_frames, |ring| ring.consumed())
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
        self.rendered_frames = 0;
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
            state.render(self.rendered_frames, &mut output[..count]);
            self.rendered_frames += count as u64;
            if let Some(capture) = &mut self.capture {
                capture.accept(&output[..count]);
            }
            frames -= count as u128;
        }
    }
    pub(super) fn take_event(&mut self) -> Option<RetainedEvent> {
        if self.status() != self.status {
            let played = self.played_frames();
            self.lock().retain_played(played);
            self.stop_device();
            self.set_status(AudioStatus::Unavailable(AudioUnavailable::DeviceLost));
        }
        if self.status_pending {
            self.status_pending = false;
            return Some(RetainedEvent::AudioStatusChanged {
                status: self.status,
            });
        }
        let played = self.played_frames();
        let mut state = self.lock();
        if state.pending.front().is_none_or(|(_, end)| *end > played) {
            return None;
        }
        state
            .pending
            .pop_front()
            .map(|(voice, _)| RetainedEvent::AudioFinished { voice })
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
        state.blocks.clear();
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
