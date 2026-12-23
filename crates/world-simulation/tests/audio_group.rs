use worldrunner_world_simulation::audio::{
    AudioError, AudioMixer, ClipHandle, MAX_VOICES, PlaybackOptions,
};

fn constant(mixer: &mut AudioMixer, value: i16, frames: usize) -> ClipHandle {
    mixer.load_pcm(8, &vec![[value, value]; frames]).unwrap()
}

#[test]
fn grouped_voices_sound_from_the_same_frame_and_return_handles_in_order() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let half = constant(&mut mixer, 16_384, 3);
    let eighth = constant(&mut mixer, 4_096, 3);
    let voices = mixer
        .play_together(vec![
            (half, PlaybackOptions::new(1.0)),
            (eighth, PlaybackOptions::new(1.0)),
        ])
        .unwrap();
    let mut out = [[0.0; 2]];
    mixer.render(&mut out);
    assert_eq!(out, [[0.625; 2]]);
    assert!(mixer.stop(&voices[0]));
    mixer.render(&mut out);
    assert_eq!(out, [[0.125; 2]]);
}

#[test]
fn a_refused_entry_starts_nothing_and_leaves_earlier_voices_playing() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let half = constant(&mut mixer, 16_384, 4);
    let eighth = constant(&mut mixer, 4_096, 4);
    mixer.play(&eighth, 1.0).unwrap();
    let good = || (half.clone(), PlaybackOptions::new(1.0));
    let refusals = [
        (
            PlaybackOptions {
                bus: Some("missing".into()),
                ..PlaybackOptions::new(1.0)
            },
            AudioError::UnknownBus("missing".into()),
        ),
        (
            PlaybackOptions {
                start_frame: 4,
                ..PlaybackOptions::new(1.0)
            },
            AudioError::StartBeyondEnd,
        ),
    ];
    for (options, error) in refusals {
        assert_eq!(
            mixer.play_together(vec![good(), (half.clone(), options)]),
            Err(error)
        );
        let mut out = [[0.0; 2]];
        mixer.render(&mut out);
        assert_eq!(out, [[0.125; 2]]);
    }
}

#[test]
fn a_group_that_passes_the_voice_limit_part_way_uses_no_slots() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let clip = constant(&mut mixer, 256, 4);
    for _ in 0..MAX_VOICES - 1 {
        mixer.play(&clip, 1.0).unwrap();
    }
    let entry = || (clip.clone(), PlaybackOptions::new(1.0));
    assert_eq!(
        mixer.play_together(vec![entry(), entry()]),
        Err(AudioError::VoiceLimit)
    );
    assert!(mixer.play_together(vec![entry()]).is_ok());
}
