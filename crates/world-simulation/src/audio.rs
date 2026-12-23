//! Bounded short-clip state and deterministic device-independent stereo mixing.
mod buses;
mod envelope;
pub mod headless;
mod mixer;
mod positional;
mod wav;
pub use buses::{
    BusConfig, DuckingDetector, DuckingRule, EnvelopeMode, MAX_AUDIO_BUSES, MAX_BUS_NAME_BYTES,
    MAX_DUCKING_RULES, MAX_DUCKING_TIME,
};
use glam::Vec3;
pub use mixer::{AudioMixer, VoicePhase};
pub use positional::{Attenuation, Listener, MAX_POSITION, Panning, Positional, RAMP_FRAMES};
use std::{num::NonZeroU32, sync::Arc};
pub use wav::Clip;

pub const MAX_WAV_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_CLIPS: usize = 64;
pub const MAX_DECODED_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_VOICES: usize = 32;
pub const MAX_SAMPLE_RATE: u32 = 384_000;

#[derive(Clone, Debug)]
struct Owner(Arc<()>);
impl PartialEq for Owner {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Owner {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipHandle {
    owner: Owner,
    index: usize,
    generation: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceHandle {
    owner: Owner,
    generation: u64,
}

/// Whether a pause call also suspends currently eligible voices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExistingVoices {
    Continue,
    Suspend,
}

/// Playback rate multiplier in 1/65536 units. `ONE` plays at the clip's own rate.
///
/// The mixer advances a voice by `clip_rate * units >> 16` phase units per output frame,
/// so pitched playback uses integer phase arithmetic and renders the same bits everywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pitch(NonZeroU32);
impl Pitch {
    pub const ONE: Self = Self(NonZeroU32::MIN.saturating_add((1 << 16) - 1));
    /// Rounds `ratio * 65536` to the nearest unit, ties away from zero.
    pub fn from_ratio(ratio: f32) -> Result<Self, AudioError> {
        if !ratio.is_finite() || !(1.0 / 16.0..=16.0).contains(&ratio) {
            return Err(AudioError::InvalidPitch);
        }
        // The checked range keeps the biased exponent in 123..=131, so the shift is 3..=11.
        let bits = ratio.to_bits();
        let shift = 134 - (bits >> 23);
        let mantissa = (bits & 0x007f_ffff) | 0x0080_0000;
        let units = (mantissa + (1 << (shift - 1))) >> shift;
        NonZeroU32::new(units)
            .map(Self)
            .ok_or(AudioError::InvalidPitch)
    }
    pub const fn units(self) -> u32 {
        self.0.get()
    }
}

/// Admission and routing for one voice, independent of bus gain and clocks.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackOptions {
    pub gain: f32,
    pub bus: Option<String>,
    pub pause_eligible: bool,
    pub pitch: Pitch,
    /// First source frame to play; must lie before the clip's end.
    pub start_frame: u64,
    /// Repeats the whole clip without a gap until the voice is stopped.
    pub looping: bool,
    /// Listener-relative gains for this voice; `None` plays it as an ordinary voice.
    pub positional: Option<Positional>,
}
impl PlaybackOptions {
    /// Ordinary playback is unrouted, pause-eligible, unpitched, starts at the beginning
    /// and plays once.
    pub fn new(gain: f32) -> Self {
        Self {
            gain,
            bus: None,
            pause_eligible: true,
            pitch: Pitch::ONE,
            start_frame: 0,
            looping: false,
            positional: None,
        }
    }
}

/// Typed controls; clip loading accepts a bounded borrowed byte slice separately.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioCommand {
    Play {
        clip: ClipHandle,
        gain: f32,
    },
    PlayOnBus {
        clip: ClipHandle,
        gain: f32,
        bus: String,
    },
    PlayWithOptions {
        clip: ClipHandle,
        options: PlaybackOptions,
    },
    PauseMask,
    Pause {
        bits: u32,
        existing: ExistingVoices,
    },
    Resume {
        bits: u32,
    },
    ConfigureBus {
        name: String,
        config: BusConfig,
    },
    DuckingRules(Vec<DuckingRule>),
    Stop(VoiceHandle),
    MasterGain(f32),
    Mute(bool),
    SetListener(Listener),
    SetVoicePosition {
        voice: VoiceHandle,
        position: Vec3,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioReply {
    Playing(VoiceHandle),
    Stopped(bool),
    PauseMask(u32),
    Applied,
    Positioned(bool),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AudioError {
    #[error("unknown audio bus: {0}")]
    UnknownBus(String),
    #[error("audio bus name must contain 1..=128 bytes: {0}")]
    InvalidBusName(String),
    #[error("audio bus limit reached (64)")]
    BusLimit,
    #[error("ducking rule limit reached (64)")]
    DuckingRuleLimit,
    #[error(
        "invalid ducking rule: need nonempty bus sets, gain in 0..=1 (positive for linear-db), and times at most 3600 seconds"
    )]
    InvalidDuckingRule,
    #[error("unsupported ducking envelope mode: {0}")]
    UnsupportedEnvelope(String),
    #[error("WAV input exceeds the 8 MiB short-clip limit")]
    ClipTooLarge,
    #[error("malformed or truncated RIFF/WAVE file")]
    MalformedWav,
    #[error("unsupported WAV encoding: need PCM 8/16/24 or float32, mono/stereo")]
    UnsupportedFormat,
    #[error("sample rate must be in 1..=384000 Hz")]
    InvalidSampleRate,
    #[error("WAV contains a nonfinite sample")]
    InvalidSample,
    #[error("clip count or decoded-memory limit reached")]
    ClipLimit,
    #[error("PCM clip has no samples")]
    EmptyClip,
    #[error("clip still has active voices")]
    ClipInUse,
    #[error("clip handle belongs to another mixer or an unloaded clip")]
    UnknownClip,
    #[error("simultaneous voice/completion limit reached (32)")]
    VoiceLimit,
    #[error("gain must be finite and in 0..=16")]
    InvalidGain,
    #[error("output reconfiguration requires empty voice/completion slots")]
    OutputBusy,
    #[error("pause-eligible playback is paused")]
    Paused,
    #[error("audio voice identity space is exhausted")]
    IdentityExhausted,
    #[error("pitch must be finite and in 1/16..=16 and advance the clip every output frame")]
    InvalidPitch,
    #[error("start frame must lie before the end of the clip")]
    StartBeyondEnd,
    #[error("render step must be nonzero and no longer than one second")]
    InvalidStep,
    #[error("renderer and mixer output rates differ")]
    RateMismatch,
    #[error("listener needs finite vectors within MAX_POSITION, with forward and up not parallel")]
    InvalidListener,
    #[error(
        "attenuation needs finite gains in 0..=16 and finite positive unit size and max distance"
    )]
    InvalidAttenuation,
    #[error("audio source position must be finite and within MAX_POSITION")]
    InvalidPosition,
    #[error("positional playback needs a listener")]
    NoListener,
    #[error("voice was not started as a positional voice")]
    NotPositional,
    #[error("captured audio exceeds the 32-bit RIFF size")]
    CaptureTooLarge,
    #[error(transparent)]
    Time(#[from] crate::TimeError),
}

fn validate_gain(gain: f32) -> Result<(), AudioError> {
    if !gain.is_finite() || !(0.0..=16.0).contains(&gain) {
        return Err(AudioError::InvalidGain);
    }
    Ok(())
}
fn validate_rate(rate: u32) -> Result<(), AudioError> {
    if !(1..=MAX_SAMPLE_RATE).contains(&rate) {
        return Err(AudioError::InvalidSampleRate);
    }
    Ok(())
}

fn small_float(value: u32) -> f32 {
    let [high_a, high_b, low_a, low_b] = value.to_be_bytes();
    f32::from(u16::from_be_bytes([high_a, high_b])) * 65536.0
        + f32::from(u16::from_be_bytes([low_a, low_b]))
}
