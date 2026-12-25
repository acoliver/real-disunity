//! Bit-exact renders of the mixer's current behaviour. Pitch, start offsets, spatial voices
//! and streams extend the mixer; every render here must keep its digest unchanged.
//!
//! Every scenario uses only IEEE addition, multiplication and division, so its bits are the
//! same on every platform. The linear-db envelope calls `powf`, whose last bit differs between
//! platform maths libraries, so it stays covered by the tolerance tests in `audio_buses.rs`.
use glam::Vec3;
use std::time::Duration;
use worldrunner_world_simulation::audio::{
    Attenuation, AudioMixer, BusConfig, ClipHandle, DuckingDetector, DuckingRule, EnvelopeMode,
    ExistingVoices, Listener, Panning, PlaybackOptions, Positional,
};

/// A 32-bit float WAV of `frames` stereo frames from a fixed integer sequence, so every
/// sample is a different exactly representable value.
fn clip(mixer: &mut AudioMixer, rate: u32, frames: u32, seed: u32) -> ClipHandle {
    let mut data = Vec::new();
    for i in 0..frames * 2 {
        let step = (i.wrapping_mul(7919).wrapping_add(seed)) % 2001;
        let value = (f64::from(step) - 1000.0) / 1024.0;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "multiples of 1/1024 below 1 are exact in f32"
        )]
        let sample = value as f32;
        data.extend(sample.to_le_bytes());
    }
    let size = u32::try_from(data.len()).unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x03\0\x02\0");
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 8).to_le_bytes());
    wav.extend([8, 0, 32, 0]);
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.extend(data);
    mixer.load_wav(&wav).unwrap()
}

/// FNV-1a over the bits of every rendered sample, in order.
fn digest(frames: &[[f32; 2]]) -> u64 {
    frames
        .iter()
        .flatten()
        .flat_map(|sample| sample.to_bits().to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

fn render(mixer: &mut AudioMixer, frames: usize) -> Vec<[f32; 2]> {
    let mut out = vec![[0.0; 2]; frames];
    mixer.render(&mut out);
    out
}

fn assert_golden(name: &str, frames: &[[f32; 2]], expected: u64) {
    let actual = digest(frames);
    assert_eq!(
        actual, expected,
        "{name}: digest {actual:#018x}, expected {expected:#018x}"
    );
}

fn mono_clip(mixer: &mut AudioMixer, rate: u32, frames: u32, seed: u32) -> ClipHandle {
    let mut data = Vec::new();
    for i in 0..frames {
        let step = (i.wrapping_mul(7919).wrapping_add(seed)) % 1001;
        let value = (f64::from(step) - 500.0) / 2048.0;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "multiples of 1/2048 below 1 are exact in f32"
        )]
        let sample = value as f32;
        data.extend(sample.to_le_bytes());
    }
    let size = u32::try_from(data.len()).unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x03\0\x01\0");
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 4).to_le_bytes());
    wav.extend([4, 0, 32, 0]);
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.extend(data);
    mixer.load_wav(&wav).unwrap()
}

#[test]
fn positional_ramp() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let mono = mono_clip(&mut mixer, 48_000, 3_000, 41);
    let stereo = clip(&mut mixer, 48_000, 3_000, 43);
    let listener = Listener::new(Vec3::ZERO, Vec3::Y, Vec3::Z).unwrap();
    mixer.set_listener(listener);
    let attenuation = Attenuation::inverse_distance(0.8, 1.0, 20.0, 1.0).unwrap();
    let mono_voice = mixer
        .play_with_options(
            &mono,
            PlaybackOptions {
                gain: 0.7,
                positional: Some(Positional {
                    position: Vec3::new(2.0, 3.0, 0.0),
                    attenuation,
                    panning: Panning::ConstantPower,
                }),
                ..PlaybackOptions::new(1.0)
            },
        )
        .unwrap();
    mixer
        .play_with_options(
            &stereo,
            PlaybackOptions {
                gain: 0.6,
                positional: Some(Positional {
                    position: Vec3::new(-3.0, 4.0, 1.0),
                    attenuation,
                    panning: Panning::Centre,
                }),
                ..PlaybackOptions::new(1.0)
            },
        )
        .unwrap();
    let mut out = render(&mut mixer, 300);
    mixer.set_listener(Listener::new(Vec3::new(0.5, 0.0, 0.0), Vec3::Y, Vec3::Z).unwrap());
    out.extend(render(&mut mixer, 400));
    mixer
        .set_voice_position(&mono_voice, Vec3::new(-4.0, 2.0, 0.0))
        .unwrap();
    out.extend(render(&mut mixer, 1_348));
    assert_golden("positional_ramp", &out, 0x8258_294d_d0df_6b5b);
}

#[test]
fn upsampled_stereo_tone() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, 44_100, 1_500, 3);
    mixer.play(&tone, 0.8).unwrap();
    let out = render(&mut mixer, 1_700);
    assert_golden("upsampled_stereo_tone", &out, 0xc3b7_c96a_fbcc_5e3d);
}

#[test]
fn downsampled_stereo_tone() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, 96_000, 3_000, 11);
    mixer.play(&tone, 1.0).unwrap();
    let out = render(&mut mixer, 1_600);
    assert_golden("downsampled_stereo_tone", &out, 0x2ff8_c4fb_9509_7d59);
}

#[test]
fn overlapping_voices_clip_after_summing() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let first = clip(&mut mixer, 48_000, 900, 5);
    let second = clip(&mut mixer, 32_000, 700, 17);
    mixer.play(&first, 0.7).unwrap();
    mixer.play(&second, 0.9).unwrap();
    mixer.play(&first, 0.6).unwrap();
    let mut out = render(&mut mixer, 400);
    mixer.set_master_gain(0.75).unwrap();
    out.extend(render(&mut mixer, 400));
    mixer.set_mute(true);
    out.extend(render(&mut mixer, 100));
    mixer.set_mute(false);
    out.extend(render(&mut mixer, 300));
    assert!(
        out.iter()
            .flatten()
            .any(|sample| sample.abs().to_bits() == 1.0_f32.to_bits())
    );
    assert_golden(
        "overlapping_voices_clip_after_summing",
        &out,
        0x420c_0aea_1153_23d4,
    );
}

#[test]
fn suspended_voices_resume_without_moving_cursors() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, 44_100, 800, 23);
    mixer.play(&tone, 1.0).unwrap();
    mixer
        .play_with_options(
            &tone,
            PlaybackOptions {
                pause_eligible: false,
                ..PlaybackOptions::new(0.5)
            },
        )
        .unwrap();
    let mut out = render(&mut mixer, 200);
    mixer.pause(0b10, ExistingVoices::Suspend);
    out.extend(render(&mut mixer, 200));
    mixer.resume(0b10);
    out.extend(render(&mut mixer, 600));
    assert_golden(
        "suspended_voices_resume_without_moving_cursors",
        &out,
        0x9803_dbce_0f02_097c,
    );
}

fn ducked(detector: DuckingDetector) -> Vec<[f32; 2]> {
    let mut mixer = AudioMixer::new(8_000).unwrap();
    for (name, tier) in [("music", 1), ("voice", 2)] {
        let config = BusConfig {
            gain: 1.0,
            muted: false,
            tier,
        };
        mixer.configure_bus(name, config).unwrap();
    }
    mixer
        .replace_ducking_rules(vec![DuckingRule {
            source_buses: vec!["voice".into()],
            target_buses: vec!["music".into()],
            gain: 0.25,
            attack: Duration::from_millis(50),
            hold: Duration::from_millis(25),
            release: Duration::from_millis(75),
            envelope: EnvelopeMode::LinearGain,
            detector,
        }])
        .unwrap();
    let music = clip(&mut mixer, 8_000, 4_000, 29);
    let voice = clip(&mut mixer, 6_000, 900, 31);
    mixer.play_on_bus(&music, 0.8, "music").unwrap();
    let mut out = render(&mut mixer, 500);
    mixer.play_on_bus(&voice, 0.6, "voice").unwrap();
    out.extend(render(&mut mixer, 3_000));
    out
}

#[test]
fn ducking_by_activity() {
    let out = ducked(DuckingDetector::Activity);
    assert_golden("ducking_by_activity", &out, 0x0337_764b_1377_5f89);
}

#[test]
fn ducking_by_peak() {
    let out = ducked(DuckingDetector::Peak);
    assert_golden("ducking_by_peak", &out, 0xe8d7_f139_a28f_01ed);
}
