use super::*;

fn wav_clip(mixer: &mut AudioMixer, samples: &[f32], rate: u32) -> ClipHandle {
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
    mixer.load_wav(&wav).unwrap()
}

fn render(mixer: &mut AudioMixer, count: usize) -> Vec<[f32; 2]> {
    let mut out = vec![[0.0; 2]; count];
    mixer.render(&mut out);
    out
}

#[test]
fn pausing_one_voice_leaves_another_playing_and_keeps_the_cursor() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let sound = wav_clip(&mut mixer, &[0.125, 0.25, 0.375, 0.5, 0.625, 0.75], 8);
    let held = mixer.play(&sound, 1.0).unwrap();
    let free = mixer.play(&sound, 0.5).unwrap();
    assert_eq!(render(&mut mixer, 1), [[0.1875; 2]]);
    assert!(mixer.pause_voice(&held));
    assert!(mixer.pause_voice(&held));
    assert_eq!(render(&mut mixer, 2), [[0.125; 2], [0.1875; 2]]);
    assert_eq!(mixer.take_finished(), None);
    assert_eq!(mixer.active_voices(), 2);
    assert!(mixer.resume_voice(&held));
    assert_eq!(render(&mut mixer, 1), [[0.5; 2]]);
    assert_eq!(mixer.take_finished(), None);
    render(&mut mixer, 8);
    assert_eq!(mixer.take_finished(), Some(free));
    assert_eq!(mixer.take_finished(), Some(held));
    assert_eq!(mixer.take_finished(), None);
}

#[test]
fn per_voice_pause_ignores_global_resume_and_global_pause_blocks_resume() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let sound = wav_clip(&mut mixer, &[0.125, 0.25, 0.375, 0.5], 8);
    let voice = mixer.play(&sound, 1.0).unwrap();
    assert_eq!(render(&mut mixer, 1), [[0.125; 2]]);
    assert!(mixer.pause_voice(&voice));
    mixer.pause(1, ExistingVoices::Suspend);
    assert_eq!(render(&mut mixer, 2), vec![[0.0; 2]; 2]);
    mixer.resume(1);
    assert_eq!(render(&mut mixer, 2), vec![[0.0; 2]; 2]);
    assert!(mixer.resume_voice(&voice));
    assert_eq!(render(&mut mixer, 1), [[0.25; 2]]);

    let other = mixer.play(&sound, 1.0).unwrap();
    mixer.pause(2, ExistingVoices::Suspend);
    assert!(mixer.pause_voice(&other));
    assert!(mixer.resume_voice(&other));
    assert_eq!(render(&mut mixer, 1), [[0.0; 2]]);
    mixer.resume(2);
    assert_eq!(render(&mut mixer, 1), [[0.5; 2]]);
    render(&mut mixer, 6);
    assert_eq!(mixer.take_finished(), Some(voice));
    assert_eq!(mixer.take_finished(), Some(other));
}

#[test]
fn batch_pause_applies_to_all_handles_at_once() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let sound = wav_clip(&mut mixer, &[0.125, 0.25, 0.375, 0.5], 8);
    let first = mixer.play(&sound, 1.0).unwrap();
    let second = mixer.play(&sound, 1.0).unwrap();
    assert_eq!(render(&mut mixer, 1), [[0.25; 2]]);
    let stale = VoiceHandle {
        owner: mixer.owner.clone(),
        generation: 99,
    };
    assert_eq!(
        mixer.set_voices_paused(&[first.clone(), second.clone(), stale.clone()], true),
        2
    );
    assert_eq!(
        mixer.set_voices_paused(&[first.clone(), second.clone()], true),
        0
    );
    assert_eq!(render(&mut mixer, 2), vec![[0.0; 2]; 2]);
    assert_eq!(mixer.active_voices(), 2);
    assert_eq!(
        mixer.set_voices_paused(&[first.clone(), second.clone()], false),
        2
    );
    assert_eq!(render(&mut mixer, 1), [[0.5; 2]]);
    assert!(!mixer.pause_voice(&stale));
    assert!(!mixer.resume_voice(&stale));
}

#[test]
fn paused_voice_still_blocks_unload_and_does_not_finish() {
    let mut mixer = AudioMixer::new(8).unwrap();
    let sound = wav_clip(&mut mixer, &[0.125, 0.25, 0.375, 0.5], 8);
    let voice = mixer.play(&sound, 1.0).unwrap();
    assert!(mixer.pause_voice(&voice));
    render(&mut mixer, 8);
    assert_eq!(mixer.take_finished(), None);
    assert_eq!(mixer.unload(&sound), Err(AudioError::ClipInUse));
    assert!(mixer.stop(&voice));
    assert!(!mixer.pause_voice(&voice));
    assert_eq!(mixer.unload(&sound).unwrap(), 32);
}
