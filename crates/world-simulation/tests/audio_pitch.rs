use worldrunner_world_simulation::TimeSpan;
use worldrunner_world_simulation::audio::{
    AudioError, AudioMixer, Clip, ClipHandle, MAX_VOICES, Pitch, PlaybackOptions,
};

fn clip(mixer: &mut AudioMixer, rate: u32, samples: &[f32]) -> ClipHandle {
    mixer.load_wav(&wav(rate, samples)).unwrap()
}

fn wav(rate: u32, samples: &[f32]) -> Vec<u8> {
    let data: Vec<_> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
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
    wav
}

fn options(pitch: Pitch, start_frame: u64) -> PlaybackOptions {
    PlaybackOptions {
        pitch,
        start_frame,
        ..PlaybackOptions::new(1.0)
    }
}

/// Renders one frame at a time until the voice completes, returning the left channel and
/// the number of frames rendered.
fn render_to_completion(mixer: &mut AudioMixer) -> (Vec<f32>, u64) {
    let mut left = Vec::new();
    let mut frames = 0;
    loop {
        let mut out = [[0.0; 2]];
        mixer.render(&mut out);
        left.push(out[0][0]);
        frames += 1;
        if mixer.take_finished().is_some() {
            return (left, frames);
        }
    }
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

const RAMP: [f32; 4] = [0.0, 0.25, 0.5, 0.75];

#[test]
fn pitch_units_round_and_reject_out_of_range_ratios() {
    assert_eq!(Pitch::ONE.units(), 65_536);
    assert_eq!(Pitch::from_ratio(1.0), Ok(Pitch::ONE));
    assert_eq!(Pitch::from_ratio(2.0).unwrap().units(), 131_072);
    assert_eq!(Pitch::from_ratio(1.0 / 16.0).unwrap().units(), 4_096);
    assert_eq!(Pitch::from_ratio(16.0).unwrap().units(), 1_048_576);
    assert_eq!(Pitch::from_ratio(1.4).unwrap().units(), 91_750);
    for ratio in [f32::NAN, f32::INFINITY, 0.0, -1.0, 0.0624, 16.01] {
        assert_eq!(
            Pitch::from_ratio(ratio),
            Err(AudioError::InvalidPitch),
            "{ratio}"
        );
    }
}

#[test]
fn doubled_pitch_skips_every_other_frame() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let ramp = clip(&mut mixer, 8, &RAMP);
    let pitch = Pitch::from_ratio(2.0).unwrap();
    mixer.play_with_options(&ramp, options(pitch, 0)).unwrap();
    let (left, frames) = render_to_completion(&mut mixer);
    assert_eq!(bits(&left), bits(&[0.0, 0.5]));
    assert_eq!(frames, 2);
}

#[test]
fn halved_pitch_interpolates_between_frames() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let ramp = clip(&mut mixer, 8, &RAMP);
    let pitch = Pitch::from_ratio(0.5).unwrap();
    mixer.play_with_options(&ramp, options(pitch, 0)).unwrap();
    let (left, frames) = render_to_completion(&mut mixer);
    assert_eq!(
        bits(&left),
        bits(&[0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.75])
    );
    assert_eq!(frames, 8);
}

#[test]
fn a_start_offset_renders_the_clip_tail_exactly() {
    let samples = [0.1, -0.3, 0.7, 0.2, -0.9, 0.4, 0.05];
    for (pitch, output_rate) in [(1.0, 48_000), (1.4, 48_000), (0.8, 44_100)] {
        let pitch = Pitch::from_ratio(pitch).unwrap();
        let mut offset = AudioMixer::new(output_rate).unwrap();
        let whole = clip(&mut offset, 22_050, &samples);
        offset.play_with_options(&whole, options(pitch, 3)).unwrap();
        let mut tail = AudioMixer::new(output_rate).unwrap();
        let rest = clip(&mut tail, 22_050, &samples[3..]);
        tail.play_with_options(&rest, options(pitch, 0)).unwrap();
        let (offset_left, offset_frames) = render_to_completion(&mut offset);
        let (tail_left, tail_frames) = render_to_completion(&mut tail);
        assert_eq!(bits(&offset_left), bits(&tail_left));
        assert_eq!(offset_frames, tail_frames);
    }
}

#[test]
fn voice_frames_predicts_completion() {
    let samples = [0.5; 11];
    for (clip_rate, output_rate, pitch, start) in [
        (4, 8, 1.0, 0),
        (22_050, 48_000, 1.0, 0),
        (48_000, 48_000, 1.4, 0),
        (48_000, 48_000, 0.8, 5),
        (44_100, 48_000, 1.4, 10),
        (96_000, 44_100, 1.0 / 16.0, 2),
    ] {
        let pitch = Pitch::from_ratio(pitch).unwrap();
        let mut mixer = AudioMixer::new(output_rate).unwrap();
        let handle = clip(&mut mixer, clip_rate, &samples);
        let predicted = mixer.voice_frames(&handle, pitch, start).unwrap();
        mixer
            .play_with_options(&handle, options(pitch, start))
            .unwrap();
        let (_, frames) = render_to_completion(&mut mixer);
        assert_eq!(frames, predicted, "{clip_rate} {output_rate} {start}");
    }
}

#[test]
fn refused_pitches_and_starts_follow_the_admission_order() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let slow = clip(&mut mixer, 8, &RAMP);
    let lowest = Pitch::from_ratio(1.0 / 16.0).unwrap();
    // 8 Hz at 1/16 would never advance the phase.
    assert_eq!(
        mixer.play_with_options(&slow, options(lowest, 0)),
        Err(AudioError::InvalidPitch)
    );
    assert_eq!(
        mixer.voice_frames(&slow, lowest, 0),
        Err(AudioError::InvalidPitch)
    );
    assert_eq!(
        mixer.play_with_options(&slow, options(Pitch::ONE, 4)),
        Err(AudioError::StartBeyondEnd)
    );
    let gain_first = PlaybackOptions {
        gain: f32::NAN,
        ..options(lowest, 4)
    };
    assert_eq!(
        mixer.play_with_options(&slow, gain_first),
        Err(AudioError::InvalidGain)
    );
    let mut other = AudioMixer::new(48_000).unwrap();
    let foreign = clip(&mut other, 8, &RAMP);
    assert_eq!(
        mixer.play_with_options(&foreign, options(lowest, 9)),
        Err(AudioError::UnknownClip)
    );
    assert_eq!(mixer.occupied_voices(), 0);
    for _ in 0..MAX_VOICES {
        mixer
            .play_with_options(&slow, options(Pitch::ONE, 3))
            .unwrap();
    }
    assert_eq!(
        mixer.play_with_options(&slow, options(Pitch::ONE, 4)),
        Err(AudioError::StartBeyondEnd)
    );
}

#[test]
fn clip_duration_is_exact_and_independent_of_the_output_rate() {
    let samples = [0.25; 7];
    let clip = Clip::from_wav(&wav(22_050, &samples)).unwrap();
    assert_eq!(
        clip.duration(Pitch::ONE, 2),
        Ok(TimeSpan::new(5, 22_050).unwrap())
    );
    // 22050 * 91750 >> 16 = 30869 source frames per second at pitch 1.4.
    let fast = Pitch::from_ratio(1.4).unwrap();
    assert_eq!(
        clip.duration(fast, 2),
        Ok(TimeSpan::new(5, 30_869).unwrap())
    );
    assert_eq!(
        clip.duration(Pitch::ONE, 7),
        Err(AudioError::StartBeyondEnd)
    );
    let slow = Clip::from_wav(&wav(8, &RAMP)).unwrap();
    let lowest = Pitch::from_ratio(1.0 / 16.0).unwrap();
    assert_eq!(slow.duration(lowest, 0), Err(AudioError::InvalidPitch));
}

#[test]
fn voice_frames_rounds_the_clip_duration_up_at_every_output_rate() {
    let samples = vec![0.5; 4_801];
    for clip_rate in [24_000, 44_100, 48_000] {
        let source = Clip::from_wav(&wav(clip_rate, &samples)).unwrap();
        for ratio in [0.8, 1.0, 1.4] {
            let pitch = Pitch::from_ratio(ratio).unwrap();
            for start in [0, 1_234] {
                let duration = source.duration(pitch, start).unwrap();
                for output_rate in [60, 22_050, 44_100, 48_000] {
                    let mut mixer = AudioMixer::new(output_rate).unwrap();
                    let handle = clip(&mut mixer, clip_rate, &samples);
                    let frames = mixer.voice_frames(&handle, pitch, start).unwrap();
                    let rate = u64::from(output_rate);
                    assert!(TimeSpan::new(frames, rate).unwrap() >= duration);
                    assert!(TimeSpan::new(frames - 1, rate).unwrap() < duration);
                }
            }
        }
    }
}

/// Frame counts and rates of Still Aboard's clips, plus short clips either side of one tick.
const GAME_CLIPS: [(u32, usize); 7] = [
    (48_000, 384_000),
    (48_000, 336_000),
    (24_000, 49_008),
    (24_000, 143_720),
    (24_000, 89_024),
    (48_000, 799),
    (48_000, 801),
];

#[test]
fn tick_counts_from_the_duration_match_the_mixer_at_48_khz_and_60_hz() {
    let tick = TimeSpan::new(1, 60).unwrap();
    for (clip_rate, frames) in GAME_CLIPS {
        let samples = vec![0.25; frames];
        let source = Clip::from_wav(&wav(clip_rate, &samples)).unwrap();
        let mut mixer = AudioMixer::new(48_000).unwrap();
        let handle = clip(&mut mixer, clip_rate, &samples);
        for ratio in [0.8, 1.0, 1.4] {
            let pitch = Pitch::from_ratio(ratio).unwrap();
            for start in [0, 48_000]
                .into_iter()
                .filter(|&start| start < frames as u64)
            {
                let ticks = source.duration(pitch, start).unwrap().ceil_steps(tick);
                let output = mixer.voice_frames(&handle, pitch, start).unwrap();
                assert_eq!(
                    ticks,
                    u128::from(output.div_ceil(800)),
                    "{clip_rate} {frames} {ratio} {start}"
                );
            }
        }
    }
    assert_eq!(TimeSpan::ONE.ceil_steps(tick), 60);
    assert_eq!(TimeSpan::new(61, 3_600).unwrap().ceil_steps(tick), 2);
    assert_eq!(TimeSpan::ZERO.ceil_steps(tick), 0);
}
