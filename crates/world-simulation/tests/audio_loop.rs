use worldrunner_world_simulation::audio::{
    AudioError, AudioMixer, ClipHandle, Pitch, PlaybackOptions,
};

const EIGHTH: i16 = 4_096;
const QUARTER: i16 = 8_192;
const HALF: i16 = 16_384;
const THREE_QUARTERS: i16 = 24_576;

fn clip(mixer: &mut AudioMixer, rate: u32, samples: &[i16]) -> ClipHandle {
    let frames: Vec<_> = samples.iter().map(|&sample| [sample; 2]).collect();
    mixer.load_pcm(rate, &frames).unwrap()
}

fn looping() -> PlaybackOptions {
    PlaybackOptions {
        looping: true,
        ..PlaybackOptions::new(1.0)
    }
}

fn render(mixer: &mut AudioMixer, count: usize) -> Vec<f32> {
    let mut frames = vec![[0.0; 2]; count];
    mixer.render(&mut frames);
    frames.iter().map(|frame| frame[0]).collect()
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

#[test]
fn a_looping_voice_repeats_without_a_gap_or_an_ending() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let ramp = clip(&mut mixer, 8, &[QUARTER, HALF, THREE_QUARTERS]);
    let voice = mixer.play_with_options(&ramp, looping()).unwrap();
    assert_eq!(
        bits(&render(&mut mixer, 7)),
        bits(&[0.25, 0.5, 0.75, 0.25, 0.5, 0.75, 0.25])
    );
    assert_eq!(mixer.take_finished(), None);
    assert!(mixer.stop(&voice));
    assert_eq!(mixer.take_finished(), None);
    assert_eq!(bits(&render(&mut mixer, 1)), bits(&[0.0]));
}

#[test]
fn a_loop_blends_the_last_sample_into_the_first() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let pair = clip(&mut mixer, 4, &[QUARTER, THREE_QUARTERS]);
    mixer.play_with_options(&pair, looping()).unwrap();
    assert_eq!(
        bits(&render(&mut mixer, 5)),
        bits(&[0.25, 0.5, 0.75, 0.5, 0.25])
    );
}

#[test]
fn a_start_frame_applies_to_the_first_pass_only() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let ramp = clip(&mut mixer, 8, &[QUARTER, HALF, THREE_QUARTERS]);
    let options = PlaybackOptions {
        start_frame: 2,
        ..looping()
    };
    mixer.play_with_options(&ramp, options).unwrap();
    assert_eq!(
        bits(&render(&mut mixer, 5)),
        bits(&[0.75, 0.25, 0.5, 0.75, 0.25])
    );
}

#[test]
fn a_resampled_loop_matches_the_clip_written_out_repeatedly() {
    let samples = [3_000, -9_000, 21_000, 6_000, -27_000];
    let options = |looping| PlaybackOptions {
        pitch: Pitch::from_ratio(1.4).unwrap(),
        looping,
        ..PlaybackOptions::new(1.0)
    };
    let mut looped = AudioMixer::new(48_000).unwrap();
    let once = clip(&mut looped, 22_050, &samples);
    looped.play_with_options(&once, options(true)).unwrap();
    let mut written = AudioMixer::new(48_000).unwrap();
    let repeated = clip(&mut written, 22_050, &samples.repeat(20));
    written
        .play_with_options(&repeated, options(false))
        .unwrap();
    assert_eq!(
        bits(&render(&mut looped, 140)),
        bits(&render(&mut written, 140))
    );
}

#[test]
fn a_step_longer_than_the_clip_still_wraps() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let ramp = clip(&mut mixer, 8, &[QUARTER, HALF, THREE_QUARTERS]);
    let options = PlaybackOptions {
        pitch: Pitch::from_ratio(8.0).unwrap(),
        ..looping()
    };
    mixer.play_with_options(&ramp, options).unwrap();
    assert_eq!(bits(&render(&mut mixer, 4)), bits(&[0.25, 0.75, 0.5, 0.25]));
}

#[test]
fn a_looping_voice_repeats_under_one_that_plays_once() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let long = clip(&mut mixer, 8, &[EIGHTH; 5]);
    let short = clip(&mut mixer, 8, &[QUARTER, HALF]);
    let voices = mixer
        .play_together(vec![(long, PlaybackOptions::new(1.0)), (short, looping())])
        .unwrap();
    assert_eq!(
        bits(&render(&mut mixer, 7)),
        bits(&[0.375, 0.625, 0.375, 0.625, 0.375, 0.5, 0.25])
    );
    assert_eq!(mixer.take_finished(), Some(voices[0].clone()));
    assert_eq!(mixer.take_finished(), None);
    assert_eq!(mixer.active_voices(), 1);
}

#[test]
fn a_paused_loop_keeps_its_place_and_its_clip() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let ramp = clip(&mut mixer, 8, &[QUARTER, HALF, THREE_QUARTERS]);
    let voice = mixer.play_with_options(&ramp, looping()).unwrap();
    render(&mut mixer, 4);
    assert!(mixer.pause_voice(&voice));
    assert_eq!(bits(&render(&mut mixer, 2)), bits(&[0.0, 0.0]));
    assert!(mixer.resume_voice(&voice));
    assert_eq!(bits(&render(&mut mixer, 2)), bits(&[0.5, 0.75]));
    assert_eq!(mixer.unload(&ramp), Err(AudioError::ClipInUse));
    assert!(mixer.stop(&voice));
    assert_eq!(mixer.unload(&ramp), Ok(12));
}
