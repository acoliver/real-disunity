use glam::Vec3;
use worldrunner_world_simulation::audio::{
    Attenuation, AudioError, AudioMixer, BusConfig, ClipHandle, Listener, Panning, Pitch,
    PlaybackOptions, Positional,
};

const LONGEST_FRAMES: usize = 3401 * 1508;
const LONGEST_BYTES: usize = LONGEST_FRAMES * 4;

fn pcm_mixer(rate: u32) -> AudioMixer {
    AudioMixer::new(rate).unwrap()
}

fn load_pcm(mixer: &mut AudioMixer, rate: u32, samples: &[[i16; 2]]) -> ClipHandle {
    mixer.load_pcm(rate, samples).unwrap()
}

fn wav16_stereo(rate: u32, samples: &[[i16; 2]]) -> Vec<u8> {
    let mut data = Vec::with_capacity(samples.len() * 4);
    for frame in samples {
        data.extend_from_slice(&frame[0].to_le_bytes());
        data.extend_from_slice(&frame[1].to_le_bytes());
    }
    let size = u32::try_from(data.len()).unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 4).to_le_bytes());
    wav.extend([4, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.extend(data);
    wav
}

fn render_to_completion(mixer: &mut AudioMixer) -> Vec<[f32; 2]> {
    let mut frames = Vec::new();
    loop {
        let mut out = [[0.0; 2]];
        mixer.render(&mut out);
        frames.push(out[0]);
        if mixer.take_finished().is_some() {
            return frames;
        }
    }
}

fn bits(frames: &[[f32; 2]]) -> Vec<[u32; 2]> {
    frames
        .iter()
        .map(|frame| [frame[0].to_bits(), frame[1].to_bits()])
        .collect()
}

#[test]
fn pcm_clip_renders_the_same_bits_as_the_equivalent_pcm16_wav() {
    let samples: Vec<[i16; 2]> = (0..40_i32)
        .map(|i| {
            let value = i16::try_from(i * 997 - 20_000).unwrap();
            [value, -value]
        })
        .collect();
    let mut pcm = pcm_mixer(48_000);
    let pcm_handle = load_pcm(&mut pcm, 44_100, &samples);
    pcm.play(&pcm_handle, 0.9).unwrap();
    let pcm_frames = render_to_completion(&mut pcm);

    let mut wav_mixer = pcm_mixer(48_000);
    let wav_handle = wav_mixer.load_wav(&wav16_stereo(44_100, &samples)).unwrap();
    wav_mixer.play(&wav_handle, 0.9).unwrap();
    let wav_frames = render_to_completion(&mut wav_mixer);

    assert_eq!(bits(&pcm_frames), bits(&wav_frames));
}

#[test]
fn pcm_clip_resamples_between_rates_with_linear_interpolation() {
    let mut mixer = pcm_mixer(8);
    let handle = load_pcm(
        &mut mixer,
        4,
        &[[0, 0], [16384, -16384], [0, 0], [-16384, 16384]],
    );
    mixer.play(&handle, 1.0).unwrap();
    let mut out = [[0.0; 2]; 7];
    mixer.render(&mut out);
    assert_eq!(
        out.map(|frame| [frame[0].to_bits(), frame[1].to_bits()]),
        [
            [0.0_f32, 0.0],
            [0.25, -0.25],
            [0.5, -0.5],
            [0.25, -0.25],
            [0.0, 0.0],
            [-0.25, 0.25],
            [-0.5, 0.5],
        ]
        .map(|frame| [frame[0].to_bits(), frame[1].to_bits()])
    );
}

#[test]
fn pcm_pitch_start_frame_and_voice_frames_match_rendering() {
    let ramp = [[0, 0], [8192, 8192], [16384, 16384], [24576, 24576]];
    let mut mixer = pcm_mixer(8);
    let handle = load_pcm(&mut mixer, 8, &ramp);
    let halved = Pitch::from_ratio(0.5).unwrap();
    assert_eq!(mixer.voice_frames(&handle, halved, 0).unwrap(), 8);
    mixer
        .play_with_options(
            &handle,
            PlaybackOptions {
                pitch: halved,
                ..PlaybackOptions::new(1.0)
            },
        )
        .unwrap();
    let frames = render_to_completion(&mut mixer);
    assert_eq!(
        frames
            .iter()
            .map(|frame| frame[0].to_bits())
            .collect::<Vec<_>>(),
        [0.0_f32, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.75]
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>()
    );
    assert_eq!(mixer.voice_frames(&handle, Pitch::ONE, 2).unwrap(), 2);
    mixer
        .play_with_options(
            &handle,
            PlaybackOptions {
                start_frame: 2,
                ..PlaybackOptions::new(1.0)
            },
        )
        .unwrap();
    let tail = render_to_completion(&mut mixer);
    assert_eq!(
        tail.iter()
            .map(|frame| frame[0].to_bits())
            .collect::<Vec<_>>(),
        [0.5_f32, 0.75]
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        mixer.play_with_options(
            &handle,
            PlaybackOptions {
                start_frame: 4,
                ..PlaybackOptions::new(1.0)
            },
        ),
        Err(AudioError::StartBeyondEnd)
    );
}

#[test]
fn pcm_clip_routes_through_buses() {
    let mut mixer = pcm_mixer(8);
    mixer
        .configure_bus(
            "music",
            BusConfig {
                gain: 0.5,
                muted: false,
                tier: 0,
            },
        )
        .unwrap();
    let handle = load_pcm(&mut mixer, 8, &[[16384, 16384]]);
    mixer.play_on_bus(&handle, 1.0, "music").unwrap();
    let mut out = [[0.0; 2]];
    mixer.render(&mut out);
    assert_eq!(out, [[0.25; 2]]);
}

#[test]
fn pcm_clip_plays_positionally() {
    let mut mixer = pcm_mixer(8);
    mixer.set_listener(Listener::new(Vec3::ZERO, Vec3::Y, Vec3::Z).unwrap());
    let handle = load_pcm(&mut mixer, 8, &[[16384, 8192]]);
    mixer
        .play_with_options(
            &handle,
            PlaybackOptions {
                positional: Some(Positional {
                    position: Vec3::new(1.0, 0.0, 0.0),
                    attenuation: Attenuation::FLAT,
                    panning: Panning::Centre,
                }),
                ..PlaybackOptions::new(1.0)
            },
        )
        .unwrap();
    let mut out = [[0.0; 2]];
    mixer.render(&mut out);
    assert_eq!(out, [[0.5, 0.25]]);
}

#[test]
fn longest_track_is_admitted_and_counts_its_bytes_against_the_total() {
    let mut mixer = pcm_mixer(48_000);
    let track = vec![[1000_i16, -1000]; LONGEST_FRAMES];
    let first = load_pcm(&mut mixer, 22_050, &track);
    assert_eq!(
        mixer.voice_frames(&first, Pitch::ONE, 0).unwrap(),
        11_164_535
    );
    let second = load_pcm(&mut mixer, 22_050, &track);
    let third = load_pcm(&mut mixer, 22_050, &track);
    assert_eq!(mixer.load_pcm(22_050, &track), Err(AudioError::ClipLimit));
    assert_eq!(mixer.unload(&first).unwrap(), LONGEST_BYTES);
    assert!(mixer.load_pcm(22_050, &track).is_ok());
    assert_eq!(mixer.unload(&second).unwrap(), LONGEST_BYTES);
    assert_eq!(mixer.unload(&third).unwrap(), LONGEST_BYTES);
}

#[test]
fn longest_track_loads_and_unloads_repeatedly_without_memory_refusal() {
    let mut mixer = pcm_mixer(48_000);
    let track = vec![[2000_i16, -2000]; LONGEST_FRAMES];
    for _ in 0..3 {
        let handle = load_pcm(&mut mixer, 22_050, &track);
        let voice = mixer.play(&handle, 1.0).unwrap();
        let mut out = [[0.0; 2]; 4];
        mixer.render(&mut out);
        assert_eq!(mixer.take_finished(), None);
        assert_eq!(mixer.unload(&handle), Err(AudioError::ClipInUse));
        assert_eq!(mixer.active_voices(), 1);
        assert!(mixer.stop(&voice));
        assert_eq!(mixer.unload(&handle).unwrap(), LONGEST_BYTES);
    }
}

#[test]
fn unload_frees_the_slot_and_a_stale_handle_is_refused_after_reuse() {
    let mut mixer = pcm_mixer(8);
    let first = load_pcm(&mut mixer, 8, &[[16384, 16384]]);
    assert_eq!(mixer.unload(&first).unwrap(), 4);
    assert_eq!(mixer.play(&first, 1.0), Err(AudioError::UnknownClip));
    assert_eq!(mixer.unload(&first), Err(AudioError::UnknownClip));
    let second = load_pcm(&mut mixer, 8, &[[8192, 8192]]);
    assert_eq!(mixer.play(&first, 1.0), Err(AudioError::UnknownClip));
    assert_eq!(mixer.unload(&first), Err(AudioError::UnknownClip));
    mixer.play(&second, 1.0).unwrap();
    let mut out = [[0.0; 2]];
    mixer.render(&mut out);
    assert_eq!(out, [[0.25; 2]]);
}

#[test]
fn unload_refuses_a_clip_with_active_voices_and_changes_nothing() {
    let mut mixer = pcm_mixer(8);
    let handle = load_pcm(&mut mixer, 8, &[[16384, 16384], [16384, 16384]]);
    let voice = mixer.play(&handle, 1.0).unwrap();
    assert_eq!(mixer.unload(&handle), Err(AudioError::ClipInUse));
    let mut out = [[0.0; 2]];
    mixer.render(&mut out);
    assert_eq!(out, [[0.5; 2]]);
    assert!(mixer.stop(&voice));
    assert_eq!(mixer.unload(&handle).unwrap(), 8);
}

#[test]
fn unload_refuses_a_clip_with_a_suspended_voice() {
    use worldrunner_world_simulation::audio::ExistingVoices;
    let mut mixer = pcm_mixer(8);
    let handle = load_pcm(&mut mixer, 8, &[[16384, 16384], [16384, 16384]]);
    let voice = mixer.play(&handle, 1.0).unwrap();
    mixer.pause(1, ExistingVoices::Suspend);
    assert_eq!(mixer.unload(&handle), Err(AudioError::ClipInUse));
    mixer.resume(1);
    assert!(mixer.stop(&voice));
    assert_eq!(mixer.unload(&handle).unwrap(), 8);
}

#[test]
fn pcm_load_rejects_bad_rates_empty_clips_and_the_clip_count_limit() {
    let mut mixer = pcm_mixer(8);
    assert_eq!(
        mixer.load_pcm(0, &[[0, 0]]),
        Err(AudioError::InvalidSampleRate)
    );
    assert_eq!(
        mixer.load_pcm(384_001, &[[0, 0]]),
        Err(AudioError::InvalidSampleRate)
    );
    assert_eq!(mixer.load_pcm(8, &[]), Err(AudioError::EmptyClip));
    for _ in 0..worldrunner_world_simulation::audio::MAX_CLIPS {
        load_pcm(&mut mixer, 8, &[[0, 0]]);
    }
    assert_eq!(mixer.load_pcm(8, &[[0, 0]]), Err(AudioError::ClipLimit));
    let mut other = pcm_mixer(8);
    let foreign = load_pcm(&mut other, 8, &[[0, 0]]);
    assert_eq!(mixer.unload(&foreign), Err(AudioError::UnknownClip));
}
