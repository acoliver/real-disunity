use worldrunner_world_simulation::TimeSpan;
use worldrunner_world_simulation::audio::headless::{
    AudioSink, BufferSink, HashSink, MAX_RENDER_STEP, RENDER_BLOCK, TickRenderer,
};
use worldrunner_world_simulation::audio::{AudioError, AudioMixer, ClipHandle};

fn clip(mixer: &mut AudioMixer, rate: u32, samples: &[f32]) -> ClipHandle {
    let data: Vec<_> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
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

fn frame_digest(frames: &[[f32; 2]]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    for frame in frames {
        hasher.update(&frame[0].to_bits().to_le_bytes());
        hasher.update(&frame[1].to_bits().to_le_bytes());
    }
    *hasher.finalize().as_bytes()
}

#[test]
fn tick_renderer_carries_fractional_frames_between_steps() {
    for (rate, step, total) in [
        (48_000, TimeSpan::new(1, 60).unwrap(), 48_000),
        (22_050, TimeSpan::new(1, 60).unwrap(), 22_050),
        (44_100, TimeSpan::new(1, 50).unwrap(), 52_920),
    ] {
        let mut renderer = TickRenderer::new(rate, step).unwrap();
        let mut mixer = AudioMixer::new(rate).unwrap();
        let mut sink = HashSink::default();
        let counts: Vec<_> = (0..60)
            .map(|_| renderer.render_step(&mut mixer, &mut sink).unwrap())
            .collect();
        assert_eq!(counts.iter().sum::<u64>(), total);
        if rate == 22_050 {
            assert!(counts.contains(&367));
            assert!(counts.contains(&368));
        }
        if rate == 44_100 {
            assert!(counts.iter().all(|count| *count == 882));
        }
    }
}

#[test]
fn tick_renderer_rejects_invalid_steps_and_rates() {
    assert_eq!(
        TickRenderer::new(48_000, TimeSpan::ZERO).unwrap_err(),
        AudioError::InvalidStep
    );
    assert_eq!(
        TickRenderer::new(48_000, TimeSpan::new(1001, 1000).unwrap()).unwrap_err(),
        AudioError::InvalidStep
    );
    for rate in [0, 384_001] {
        assert_eq!(
            TickRenderer::new(rate, TimeSpan::FIXED).unwrap_err(),
            AudioError::InvalidSampleRate
        );
        assert_eq!(
            BufferSink::new(rate).unwrap_err(),
            AudioError::InvalidSampleRate
        );
    }
    assert_eq!(MAX_RENDER_STEP, TimeSpan::ONE);
}

#[test]
fn rate_mismatch_does_not_render_or_advance_the_remainder() {
    let step = TimeSpan::new(1, 60).unwrap();
    let mut renderer = TickRenderer::new(48_000, step).unwrap();
    let mut mixer = AudioMixer::new(44_100).unwrap();
    let mut sink = HashSink::default();
    assert_eq!(
        renderer.render_step(&mut mixer, &mut sink),
        Err(AudioError::RateMismatch)
    );
    assert_eq!(sink.frames(), 0);
    assert_eq!(renderer.frames_for_next_step(), 800);
    mixer.set_output_rate(48_000).unwrap();
    assert_eq!(renderer.render_step(&mut mixer, &mut sink).unwrap(), 800);
}

#[test]
fn fixed_blocks_match_one_mixer_render_and_repeat_digests() {
    let rate = 48_000;
    let step = TimeSpan::new(1, 7).unwrap();
    let mut first = AudioMixer::new(rate).unwrap();
    let first_clip = clip(&mut first, rate, &[0.125, -0.25, 0.375, -0.5]);
    first.play(&first_clip, 0.75).unwrap();
    let mut second = AudioMixer::new(rate).unwrap();
    let second_clip = clip(&mut second, rate, &[0.125, -0.25, 0.375, -0.5]);
    second.play(&second_clip, 0.75).unwrap();
    let mut renderer = TickRenderer::new(rate, step).unwrap();
    let mut hash = HashSink::default();
    let count = renderer.render_step(&mut first, &mut hash).unwrap();
    assert_ne!(count % RENDER_BLOCK as u64, 0);
    let mut expected = vec![[0.0; 2]; usize::try_from(count).unwrap()];
    second.render(&mut expected);
    let mut buffer = BufferSink::new(rate).unwrap();
    buffer.accept(&expected);
    assert_eq!(buffer.frames().len(), expected.len());
    assert_eq!(hash.finish(), frame_digest(&expected));
    let mut repeated = TickRenderer::new(rate, step).unwrap();
    let mut third = AudioMixer::new(rate).unwrap();
    let third_clip = clip(&mut third, rate, &[0.125, -0.25, 0.375, -0.5]);
    third.play(&third_clip, 0.75).unwrap();
    let mut repeated_hash = HashSink::default();
    repeated
        .render_step(&mut third, &mut repeated_hash)
        .unwrap();
    assert_eq!(hash.finish(), repeated_hash.finish());
}

#[test]
fn hash_matches_wav_payload_and_buffer_round_trips_by_bits() {
    let values = [0.125, -0.25, 0.375, -0.5];
    let mut mixer = AudioMixer::new(8_000).unwrap();
    let sound = clip(&mut mixer, 8_000, &values);
    mixer.play(&sound, 1.0).unwrap();
    let mut renderer = TickRenderer::new(8_000, TimeSpan::new(1, 2000).unwrap()).unwrap();
    let mut buffer = BufferSink::new(8_000).unwrap();
    renderer.render_step(&mut mixer, &mut buffer).unwrap();
    let mut second_mixer = AudioMixer::new(8_000).unwrap();
    let second_sound = clip(&mut second_mixer, 8_000, &values);
    second_mixer.play(&second_sound, 1.0).unwrap();
    let mut second_renderer = TickRenderer::new(8_000, TimeSpan::new(1, 2000).unwrap()).unwrap();
    let mut hash = HashSink::default();
    second_renderer
        .render_step(&mut second_mixer, &mut hash)
        .unwrap();
    assert_eq!(
        hash.finish(),
        *blake3::hash(&buffer.to_wav().unwrap()[44..]).as_bytes()
    );
    let mut wav_mixer = AudioMixer::new(8_000).unwrap();
    let loaded = wav_mixer.load_wav(&buffer.to_wav().unwrap()).unwrap();
    let mut output = vec![[0.0; 2]; buffer.frames().len()];
    wav_mixer.play(&loaded, 1.0).unwrap();
    wav_mixer.render(&mut output);
    assert_eq!(
        output
            .iter()
            .map(|f| [f[0].to_bits(), f[1].to_bits()])
            .collect::<Vec<_>>(),
        buffer
            .frames()
            .iter()
            .map(|f| [f[0].to_bits(), f[1].to_bits()])
            .collect::<Vec<_>>()
    );
}
