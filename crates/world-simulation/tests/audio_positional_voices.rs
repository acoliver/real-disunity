use glam::Vec3;
use worldrunner_world_simulation::audio::{
    Attenuation, AudioCommand, AudioError, AudioMixer, AudioReply, BusConfig, DuckingDetector,
    DuckingRule, ExistingVoices, Listener, MAX_POSITION, Panning, PlaybackOptions, Positional,
    RAMP_FRAMES,
};

fn listener(x: f32) -> Listener {
    Listener::new(Vec3::new(x, 0.0, 0.0), Vec3::Y, Vec3::Z).unwrap()
}

fn wav(rate: u32, frames: &[[f32; 2]]) -> Vec<u8> {
    let data: Vec<u8> = frames
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let size = u32::try_from(data.len()).unwrap();
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x03\0\x02\0");
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 8).to_le_bytes());
    bytes.extend([8, 0, 32, 0]);
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    bytes.extend(data);
    bytes
}

fn clip(
    mixer: &mut AudioMixer,
    frames: &[[f32; 2]],
) -> worldrunner_world_simulation::audio::ClipHandle {
    mixer.load_wav(&wav(48_000, frames)).unwrap()
}

fn positional(position: Vec3, panning: Panning) -> Positional {
    Positional {
        position,
        attenuation: Attenuation::FLAT,
        panning,
    }
}

fn options(source: Positional) -> PlaybackOptions {
    PlaybackOptions {
        positional: Some(source),
        ..PlaybackOptions::new(1.0)
    }
}

fn render(mixer: &mut AudioMixer, count: usize) -> Vec<[f32; 2]> {
    let mut frames = vec![[0.0; 2]; count];
    mixer.render(&mut frames);
    frames
}

fn bits(frames: &[[f32; 2]]) -> Vec<[u32; 2]> {
    frames.iter().map(|frame| frame.map(f32::to_bits)).collect()
}

#[test]
fn positional_admission_refuses_in_order() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, &[[0.25, 0.5]; 4]);
    let bad = positional(Vec3::splat(MAX_POSITION * 2.0), Panning::Centre);
    let past_end = PlaybackOptions {
        start_frame: 4,
        ..options(bad)
    };
    assert_eq!(
        mixer.play_with_options(&tone, past_end),
        Err(AudioError::StartBeyondEnd)
    );
    assert_eq!(
        mixer.play_with_options(&tone, options(positional(Vec3::ZERO, Panning::Centre))),
        Err(AudioError::NoListener)
    );
    assert_eq!(
        mixer.play_with_options(
            &tone,
            options(positional(Vec3::splat(f32::NAN), Panning::Centre))
        ),
        Err(AudioError::NoListener)
    );
    mixer.set_listener(listener(0.0));
    assert_eq!(
        mixer.play_with_options(
            &tone,
            options(positional(Vec3::splat(f32::NAN), Panning::Centre)),
        ),
        Err(AudioError::InvalidPosition)
    );
    assert_eq!(mixer.occupied_voices(), 0);
    assert_eq!(
        mixer.play_with_options(&tone, options(bad)),
        Err(AudioError::InvalidPosition)
    );
    for _ in 0..32 {
        mixer.play(&tone, 1.0).unwrap();
    }
    let mut full = AudioMixer::new(48_000).unwrap();
    let full_clip = clip(&mut full, &[[0.25, 0.5]; 4]);
    for _ in 0..32 {
        full.play(&full_clip, 1.0).unwrap();
    }
    assert_eq!(
        full.play_with_options(&full_clip, options(positional(Vec3::ZERO, Panning::Centre))),
        Err(AudioError::NoListener)
    );
    full.set_listener(listener(0.0));
    assert_eq!(
        full.play_with_options(&full_clip, options(bad)),
        Err(AudioError::InvalidPosition)
    );
    full.pause(1, ExistingVoices::Continue);
    assert_eq!(
        full.play_with_options(&full_clip, options(bad)),
        Err(AudioError::InvalidPosition)
    );
    assert_eq!(mixer.occupied_voices(), 32);
    assert_eq!(full.occupied_voices(), 32);
}

#[test]
fn a_positional_voice_starts_at_its_target_gain() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, &[[0.25, 0.5]; 2]);
    let pose = listener(0.0);
    mixer.set_listener(pose);
    let source = positional(Vec3::X * 3.0, Panning::ConstantPower);
    let gain = pose.gains(&source).unwrap();
    mixer.play_with_options(&tone, options(source)).unwrap();
    let out = render(&mut mixer, 1)[0];
    let mono = (0.25 + 0.5) * 0.5;
    assert_eq!(
        out.map(f32::to_bits),
        [(mono * gain[0]).to_bits(), (mono * gain[1]).to_bits()]
    );
}

#[test]
fn an_unmoved_listener_restarts_nothing() {
    let frames = [[0.25, -0.25]; 400];
    let mut once = AudioMixer::new(48_000).unwrap();
    let one_clip = clip(&mut once, &frames);
    let pose = listener(0.0);
    once.set_listener(pose);
    once.play_with_options(
        &one_clip,
        options(positional(Vec3::X, Panning::ConstantPower)),
    )
    .unwrap();
    once.set_listener(listener(3.0));
    let expected = render(&mut once, 300);
    let mut repeated = AudioMixer::new(48_000).unwrap();
    let repeated_clip = clip(&mut repeated, &frames);
    repeated.set_listener(listener(0.0));
    repeated
        .play_with_options(
            &repeated_clip,
            options(positional(Vec3::X, Panning::ConstantPower)),
        )
        .unwrap();
    let mut actual = Vec::new();
    for _ in 0..3 {
        repeated.set_listener(listener(3.0));
        actual.extend(render(&mut repeated, 100));
    }
    assert_eq!(bits(&actual), bits(&expected));
}

#[test]
fn a_move_ramps_over_ramp_frames_and_lands_on_the_target() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, &[[0.5, 0.5]; 400]);
    let source = positional(Vec3::ZERO, Panning::ConstantPower);
    mixer.set_listener(listener(-2.0));
    mixer.play_with_options(&tone, options(source)).unwrap();
    let old = listener(-2.0).gains(&source).unwrap();
    let target = listener(2.0).gains(&source).unwrap();
    mixer.set_listener(listener(2.0));
    let out = render(&mut mixer, 300);
    for k in 1..=usize::from(RAMP_FRAMES) {
        let t = f32::from(u16::try_from(k).unwrap()) / f32::from(RAMP_FRAMES);
        let expected = std::array::from_fn::<_, 2, _>(|c| {
            let d = target[c] - old[c];
            let p = d * t;
            0.5 * (old[c] + p)
        });
        assert_eq!(out[k - 1].map(f32::to_bits), expected.map(f32::to_bits));
    }
    assert!(
        out[usize::from(RAMP_FRAMES)..]
            .iter()
            .all(|v| v.map(f32::to_bits) == target.map(|g| (0.5 * g).to_bits()))
    );
}

#[test]
fn a_retarget_mid_ramp_starts_from_the_current_value() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, &[[0.5, 0.5]; 300]);
    let source = positional(Vec3::ZERO, Panning::ConstantPower);
    mixer.set_listener(listener(-2.0));
    mixer.play_with_options(&tone, options(source)).unwrap();
    let from = listener(-2.0).gains(&source).unwrap();
    mixer.set_listener(listener(2.0));
    let first = render(&mut mixer, 100);
    let t = 100.0 / f32::from(RAMP_FRAMES);
    let heard = std::array::from_fn::<_, 2, _>(|c| {
        let d = listener(2.0).gains(&source).unwrap()[c] - from[c];
        let p = d * t;
        from[c] + p
    });
    mixer.set_listener(listener(-2.0));
    let target = listener(-2.0).gains(&source).unwrap();
    let next = render(&mut mixer, 1)[0];
    let expected = std::array::from_fn::<_, 2, _>(|c| {
        let d = target[c] - heard[c];
        let p = d * (1.0 / 256.0);
        0.5 * (heard[c] + p)
    });
    assert_eq!(next.map(f32::to_bits), expected.map(f32::to_bits));
    assert_eq!(first.len(), 100);
}

#[test]
fn a_suspended_voice_holds_its_ramp() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, &[[0.5, 0.5]; 300]);
    let source = positional(Vec3::ZERO, Panning::ConstantPower);
    let from = listener(-2.0).gains(&source).unwrap();
    let target = listener(2.0).gains(&source).unwrap();
    mixer.set_listener(listener(-2.0));
    mixer.play_with_options(&tone, options(source)).unwrap();
    mixer.set_listener(listener(2.0));
    render(&mut mixer, 100);
    let t = 100.0 / f32::from(RAMP_FRAMES);
    let held = std::array::from_fn::<_, 2, _>(|c| {
        let d = target[c] - from[c];
        let p = d * t;
        from[c] + p
    });
    mixer.pause(1, ExistingVoices::Suspend);
    assert_eq!(bits(&render(&mut mixer, 10)), bits(&[[0.0, 0.0]; 10]));
    mixer.set_listener(listener(-2.0));
    mixer.resume(1);
    let next = render(&mut mixer, 1)[0];
    let expected = std::array::from_fn::<_, 2, _>(|c| {
        let d = from[c] - held[c];
        let p = d * (1.0 / 256.0);
        0.5 * (held[c] + p)
    });
    assert_eq!(next.map(f32::to_bits), expected.map(f32::to_bits));
}

#[test]
fn set_voice_position_reports_each_case() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, &[[0.25, 0.5]; 1]);
    mixer.set_listener(listener(0.0));
    let voice = mixer
        .play_with_options(&tone, options(positional(Vec3::ZERO, Panning::Centre)))
        .unwrap();
    assert_eq!(mixer.set_voice_position(&voice, Vec3::X), Ok(true));
    render(&mut mixer, 1);
    assert_eq!(mixer.set_voice_position(&voice, Vec3::ZERO), Ok(false));
    let stopped = mixer
        .play_with_options(&tone, options(positional(Vec3::ZERO, Panning::Centre)))
        .unwrap();
    mixer.stop(&stopped);
    assert_eq!(mixer.set_voice_position(&stopped, Vec3::ZERO), Ok(false));
    assert_eq!(
        mixer.set_voice_position(&stopped, Vec3::splat(f32::NAN)),
        Err(AudioError::InvalidPosition)
    );
    let cleared = mixer
        .play_with_options(&tone, options(positional(Vec3::ZERO, Panning::Centre)))
        .unwrap();
    mixer.clear_voices();
    assert_eq!(mixer.set_voice_position(&cleared, Vec3::ZERO), Ok(false));
    let mut other = AudioMixer::new(48_000).unwrap();
    let other_clip = clip(&mut other, &[[0.25, 0.5]; 1]);
    other.set_listener(listener(0.0));
    let foreign = other
        .play_with_options(
            &other_clip,
            options(positional(Vec3::ZERO, Panning::Centre)),
        )
        .unwrap();
    assert_eq!(mixer.set_voice_position(&foreign, Vec3::ZERO), Ok(false));
    mixer.set_listener(listener(0.0));
    let plain = mixer.play(&tone, 1.0).unwrap();
    assert_eq!(
        mixer.set_voice_position(&plain, Vec3::ZERO),
        Err(AudioError::NotPositional)
    );
    mixer.clear_voices();
    let pos = mixer
        .play_with_options(&tone, options(positional(Vec3::ZERO, Panning::Centre)))
        .unwrap();
    assert_eq!(
        mixer.set_voice_position(&pos, Vec3::splat(f32::NAN)),
        Err(AudioError::InvalidPosition)
    );
    assert_eq!(
        mixer.set_voice_position(&pos, Vec3::splat(MAX_POSITION * 2.0)),
        Err(AudioError::InvalidPosition)
    );
    let before = render(&mut mixer, 1)[0];
    let mut control = AudioMixer::new(48_000).unwrap();
    let control_clip = clip(&mut control, &[[0.25, 0.5]; 1]);
    control.set_listener(listener(0.0));
    control
        .play_with_options(
            &control_clip,
            options(positional(Vec3::ZERO, Panning::Centre)),
        )
        .unwrap();
    assert_eq!(
        before.map(f32::to_bits),
        render(&mut control, 1)[0].map(f32::to_bits)
    );
}

#[test]
fn the_listener_survives_clear_and_rate_change() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let pose = listener(3.0);
    mixer.set_listener(pose);
    mixer.clear_voices();
    assert_eq!(mixer.listener(), Some(pose));
    mixer.set_output_rate(44_100).unwrap();
    assert_eq!(mixer.listener(), Some(pose));
}

#[test]
fn centre_keeps_a_stereo_image() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, &[[0.25, -0.5]; 1]);
    mixer.set_listener(listener(0.0));
    let source = positional(Vec3::ZERO, Panning::Centre);
    let gain = listener(0.0).gains(&source).unwrap()[0];
    mixer.play_with_options(&tone, options(source)).unwrap();
    assert_eq!(
        render(&mut mixer, 1)[0].map(f32::to_bits),
        [(0.25 * gain).to_bits(), (-0.5 * gain).to_bits()]
    );
}

#[test]
fn peak_detection_sees_the_attenuated_sample() {
    let run = |position: Vec3| {
        let mut mixer = AudioMixer::new(48_000).unwrap();
        mixer
            .configure_bus(
                "music",
                BusConfig {
                    gain: 1.0,
                    muted: false,
                    tier: 1,
                },
            )
            .unwrap();
        mixer
            .configure_bus(
                "voice",
                BusConfig {
                    gain: 1.0,
                    muted: false,
                    tier: 2,
                },
            )
            .unwrap();
        mixer
            .replace_ducking_rules(vec![DuckingRule {
                source_buses: vec!["voice".into()],
                target_buses: vec!["music".into()],
                gain: 0.0,
                attack: std::time::Duration::ZERO,
                hold: std::time::Duration::ZERO,
                release: std::time::Duration::ZERO,
                envelope: worldrunner_world_simulation::audio::EnvelopeMode::LinearGain,
                detector: DuckingDetector::Peak,
            }])
            .unwrap();
        let tone = clip(&mut mixer, &[[0.5, 0.5]; 4]);
        mixer.set_listener(listener(0.0));
        mixer.play_on_bus(&tone, 1.0, "music").unwrap();
        mixer
            .play_with_options(
                &tone,
                PlaybackOptions {
                    bus: Some("voice".into()),
                    ..options(Positional {
                        position,
                        attenuation: Attenuation::inverse_distance(1.0, 1.0, 2.0, 1.0).unwrap(),
                        panning: Panning::Centre,
                    })
                },
            )
            .unwrap();
        render(&mut mixer, 2)[1]
    };
    assert_eq!(run(Vec3::X * 3.0).map(f32::to_bits), [0.5_f32.to_bits(); 2]);
    let near = run(Vec3::X);
    assert!(
        near.iter().all(|channel| *channel > 0.5 && *channel < 0.75),
        "{near:?}"
    );
}

#[test]
fn commands_reply_applied_and_positioned() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let tone = clip(&mut mixer, &[[0.25, 0.5]; 1]);
    assert_eq!(
        mixer.command(AudioCommand::SetListener(listener(0.0))),
        Ok(AudioReply::Applied)
    );
    let voice = mixer
        .play_with_options(&tone, options(positional(Vec3::ZERO, Panning::Centre)))
        .unwrap();
    assert_eq!(
        mixer.command(AudioCommand::SetVoicePosition {
            voice: voice.clone(),
            position: Vec3::X
        }),
        Ok(AudioReply::Positioned(true))
    );
    mixer.stop(&voice);
    assert_eq!(
        mixer.command(AudioCommand::SetVoicePosition {
            voice,
            position: Vec3::ZERO
        }),
        Ok(AudioReply::Positioned(false))
    );
    let plain = mixer.play(&tone, 1.0).unwrap();
    assert_eq!(
        mixer.command(AudioCommand::SetVoicePosition {
            voice: plain,
            position: Vec3::ZERO
        }),
        Err(AudioError::NotPositional)
    );
}

#[test]
fn a_positional_voice_completes_at_voice_frames() {
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let mut control = AudioMixer::new(48_000).unwrap();
    let frames = [[0.25, 0.5]; 300];
    let tone = clip(&mut mixer, &frames);
    let control_tone = clip(&mut control, &frames);
    let pitch = worldrunner_world_simulation::audio::Pitch::from_ratio(1.5).unwrap();
    let source = positional(Vec3::ZERO, Panning::ConstantPower);
    mixer.set_listener(listener(-1.0));
    let voice = mixer
        .play_with_options(
            &tone,
            PlaybackOptions {
                pitch,
                start_frame: 100,
                ..options(source)
            },
        )
        .unwrap();
    let control_voice = control
        .play_with_options(
            &control_tone,
            PlaybackOptions {
                pitch,
                start_frame: 100,
                ..PlaybackOptions::new(1.0)
            },
        )
        .unwrap();
    let voice_frames = mixer.voice_frames(&tone, pitch, 100).unwrap();
    mixer.set_listener(listener(1.0));
    let first_count = usize::try_from(voice_frames - 1).unwrap();
    render(&mut mixer, first_count);
    render(&mut control, first_count);
    assert_eq!(mixer.take_finished(), None);
    assert_eq!(control.take_finished(), None);
    mixer.set_listener(listener(-1.0));
    render(&mut mixer, 1);
    render(&mut control, 1);
    assert_eq!(mixer.take_finished(), Some(voice));
    assert_eq!(control.take_finished(), Some(control_voice));
}
