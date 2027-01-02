use super::{ring::BLOCK, worker, *};
use std::sync::atomic::Ordering;

const RATE: u32 = 48000;

fn pcm(samples: usize) -> Vec<[i16; 2]> {
    (0..samples)
        .map(|i| [i16::try_from(i % 1000).unwrap_or(0), 0])
        .collect()
}

fn rig(samples: usize) -> (AudioService, ClipHandle) {
    let mut audio = AudioService::default();
    audio.status = AudioStatus::Ready { sample_rate: RATE };
    let clip = audio.load_pcm(RATE, &pcm(samples)).unwrap();
    (audio, clip)
}

fn device(audio: &mut AudioService) -> std::sync::Arc<ring::Ring> {
    let ring = ring::Ring::new();
    audio.ring = Some(ring.clone());
    ring
}

fn produce(audio: &mut AudioService, ring: &std::sync::Arc<ring::Ring>, blocks: usize) {
    let mut output = [[0.0; 2]; BLOCK];
    for _ in 0..blocks {
        let mut state = audio.state.lock().unwrap();
        worker::render_block(&mut state, ring, &mut output);
    }
}

fn consume(ring: &std::sync::Arc<ring::Ring>, frames: usize) {
    let mut output = vec![0_f32; frames * 2];
    ring.fill(&mut output, 2);
}

fn options(pitch: Pitch, start_frame: u64) -> PlaybackOptions {
    PlaybackOptions {
        pitch,
        start_frame,
        ..PlaybackOptions::new(1.0)
    }
}

#[test]
fn position_follows_consumed_frames_not_rendered_frames() {
    let (mut audio, clip) = rig(4800);
    let ring = device(&mut audio);
    let voice = audio.play(&clip, 1.0).unwrap();
    produce(&mut audio, &ring, 2);
    assert_eq!(audio.played_position(&voice), Some(0));
    consume(&ring, 1);
    assert_eq!(audio.played_position(&voice), Some(1));
    consume(&ring, 127);
    assert_eq!(audio.played_position(&voice), Some(128));
    produce(&mut audio, &ring, 2);
    consume(&ring, 300);
    assert_eq!(audio.played_position(&voice), Some(428));
    consume(&ring, 5);
    assert_eq!(audio.played_position(&voice), Some(433));
    produce(&mut audio, &ring, 1);
    assert_eq!(audio.played_position(&voice), Some(433));
}

#[test]
fn position_stays_continuous_across_pause_and_resume() {
    let (mut audio, clip) = rig(4800);
    let ring = device(&mut audio);
    let voice = audio.play(&clip, 1.0).unwrap();
    produce(&mut audio, &ring, 1);
    consume(&ring, 64);
    assert_eq!(audio.played_position(&voice), Some(64));
    assert!(audio.pause_voice(&voice));
    produce(&mut audio, &ring, 2);
    consume(&ring, 128);
    assert_eq!(audio.played_position(&voice), Some(128));
    consume(&ring, 128);
    assert_eq!(audio.played_position(&voice), Some(128));
    assert!(audio.resume_voice(&voice));
    produce(&mut audio, &ring, 1);
    consume(&ring, 32);
    assert_eq!(audio.played_position(&voice), Some(128));
    produce(&mut audio, &ring, 1);
    consume(&ring, 128);
    assert_eq!(audio.played_position(&voice), Some(224));
}

#[test]
fn pausing_one_voice_leaves_another_playing() {
    let (mut audio, clip) = rig(4800);
    let ring = device(&mut audio);
    let held = audio.play(&clip, 1.0).unwrap();
    let free = audio.play(&clip, 1.0).unwrap();
    produce(&mut audio, &ring, 1);
    assert_eq!(
        audio.set_voices_paused(std::slice::from_ref(&held), true),
        1
    );
    produce(&mut audio, &ring, 1);
    consume(&ring, 200);
    assert_eq!(audio.played_position(&held), Some(128));
    assert_eq!(audio.played_position(&free), Some(200));
    consume(&ring, 56);
    assert_eq!(audio.played_position(&held), Some(128));
    assert_eq!(audio.played_position(&free), Some(256));
}

#[test]
fn global_pause_does_not_restart_an_individually_paused_voice() {
    let (mut audio, clip) = rig(4800);
    let ring = device(&mut audio);
    let voice = audio.play(&clip, 1.0).unwrap();
    produce(&mut audio, &ring, 1);
    consume(&ring, 64);
    assert!(audio.pause_voice(&voice));
    audio.pause(1, ExistingVoices::Suspend).unwrap();
    produce(&mut audio, &ring, 1);
    consume(&ring, 128);
    assert_eq!(audio.played_position(&voice), Some(128));
    audio.resume(1).unwrap();
    produce(&mut audio, &ring, 1);
    consume(&ring, 128);
    assert_eq!(audio.played_position(&voice), Some(128));
    assert!(audio.resume_voice(&voice));
    produce(&mut audio, &ring, 1);
    consume(&ring, 128);
    assert_eq!(audio.played_position(&voice), Some(192));
}

#[test]
fn resume_under_a_global_pause_stays_silent_until_the_mask_clears() {
    let (mut audio, clip) = rig(4800);
    let ring = device(&mut audio);
    let voice = audio.play(&clip, 1.0).unwrap();
    produce(&mut audio, &ring, 1);
    consume(&ring, 32);
    audio.pause(1, ExistingVoices::Suspend).unwrap();
    assert!(audio.pause_voice(&voice));
    assert!(audio.resume_voice(&voice));
    produce(&mut audio, &ring, 1);
    consume(&ring, 128);
    assert_eq!(audio.played_position(&voice), Some(128));
    audio.resume(1).unwrap();
    produce(&mut audio, &ring, 1);
    consume(&ring, 48);
    assert_eq!(audio.played_position(&voice), Some(128));
    produce(&mut audio, &ring, 1);
    consume(&ring, 128);
    assert_eq!(audio.played_position(&voice), Some(208));
}

#[test]
fn pitch_and_start_frame_scale_the_position() {
    let (mut audio, clip) = rig(4800);
    let ring = device(&mut audio);
    let half = audio
        .play_with_options(&clip, options(Pitch::from_ratio(0.5).unwrap(), 0))
        .unwrap();
    let double = audio
        .play_with_options(&clip, options(Pitch::from_ratio(2.0).unwrap(), 0))
        .unwrap();
    let offset = audio
        .play_with_options(&clip, options(Pitch::ONE, 100))
        .unwrap();
    produce(&mut audio, &ring, 2);
    consume(&ring, 128);
    assert_eq!(audio.played_position(&half), Some(64));
    assert_eq!(audio.played_position(&double), Some(256));
    assert_eq!(audio.played_position(&offset), Some(228));
    consume(&ring, 64);
    assert_eq!(audio.played_position(&half), Some(96));
    assert_eq!(audio.played_position(&double), Some(384));
    assert_eq!(audio.played_position(&offset), Some(292));
}

#[test]
fn natural_end_reports_the_clip_length_and_a_finished_event() {
    let (mut audio, clip) = rig(64);
    let ring = device(&mut audio);
    let voice = audio.play(&clip, 1.0).unwrap();
    produce(&mut audio, &ring, 1);
    consume(&ring, 128);
    assert_eq!(
        audio.take_event(),
        Some(RetainedEvent::AudioFinished {
            voice: voice.clone()
        })
    );
    assert_eq!(audio.played_position(&voice), Some(64));
    consume(&ring, 64);
    assert_eq!(audio.played_position(&voice), Some(64));
    assert!(!audio.pause_voice(&voice));
}

#[test]
fn a_mixed_ending_waits_until_the_device_plays_it() {
    let (mut audio, clip) = rig(192);
    let ring = device(&mut audio);
    let voice = audio.play(&clip, 1.0).unwrap();
    produce(&mut audio, &ring, 3);
    consume(&ring, 100);
    assert_eq!(audio.played_position(&voice), Some(100));
    assert_eq!(audio.take_event(), None);
    consume(&ring, 60);
    assert_eq!(audio.played_position(&voice), Some(160));
    consume(&ring, 224);
    assert_eq!(audio.played_position(&voice), Some(192));
    for _ in 0..2 * ring::POSITION_RECORDS {
        produce(&mut audio, &ring, 1);
        consume(&ring, BLOCK);
    }
    assert_eq!(audio.played_position(&voice), Some(192));
}

#[test]
fn a_pitched_voice_ends_at_the_clip_length() {
    let (mut audio, clip) = rig(65);
    let ring = device(&mut audio);
    let voice = audio
        .play_with_options(&clip, options(Pitch::from_ratio(2.0).unwrap(), 0))
        .unwrap();
    produce(&mut audio, &ring, 1);
    consume(&ring, BLOCK);
    assert_eq!(audio.played_position(&voice), Some(65));
}

#[test]
fn device_loss_keeps_the_played_position_of_an_ending_not_yet_heard() {
    let (mut audio, clip) = rig(192);
    let ring = device(&mut audio);
    let voice = audio.play(&clip, 1.0).unwrap();
    produce(&mut audio, &ring, 3);
    consume(&ring, 100);
    ring.lost.store(true, Ordering::Release);
    assert!(matches!(
        audio.take_event(),
        Some(RetainedEvent::AudioStatusChanged { .. })
    ));
    assert_eq!(audio.take_event(), None);
    assert_eq!(audio.played_position(&voice), Some(100));
}

#[test]
fn null_device_reports_a_natural_end() {
    let mut audio = AudioService::default();
    audio.null_device();
    assert!(audio.take_event().is_some());
    let clip = audio.load_pcm(RATE, &pcm(48)).unwrap();
    let voice = audio.play(&clip, 1.0).unwrap();
    audio.advance(Duration::from_millis(2));
    assert_eq!(audio.played_position(&voice), Some(48));
    assert_eq!(
        audio.take_event(),
        Some(RetainedEvent::AudioFinished { voice })
    );
    assert_eq!(audio.take_event(), None);
}

#[test]
fn device_loss_keeps_the_last_consumed_position() {
    let (mut audio, clip) = rig(4800);
    let ring = device(&mut audio);
    let voice = audio.play(&clip, 1.0).unwrap();
    produce(&mut audio, &ring, 2);
    consume(&ring, 200);
    ring.lost.store(true, Ordering::Release);
    assert_eq!(
        audio.take_event(),
        Some(RetainedEvent::AudioStatusChanged {
            status: AudioStatus::Unavailable(AudioUnavailable::DeviceLost)
        })
    );
    assert_eq!(audio.state.lock().unwrap().mixer.occupied_voices(), 0);
    assert_eq!(audio.played_position(&voice), Some(200));
    consume(&ring, 128);
    assert_eq!(audio.played_position(&voice), Some(200));
}

#[test]
fn device_loss_keeps_live_voices_ahead_of_ended_ones() {
    let (mut audio, short) = rig(64);
    let long = audio.load_pcm(RATE, &pcm(4800)).unwrap();
    let ring = device(&mut audio);
    for _ in 0..20 {
        audio.play(&short, 1.0).unwrap();
    }
    produce(&mut audio, &ring, 1);
    consume(&ring, BLOCK);
    for _ in 0..20 {
        assert!(matches!(
            audio.take_event(),
            Some(RetainedEvent::AudioFinished { .. })
        ));
    }
    let live: Vec<_> = (0..20).map(|_| audio.play(&long, 1.0).unwrap()).collect();
    produce(&mut audio, &ring, 1);
    consume(&ring, 100);
    ring.lost.store(true, Ordering::Release);
    assert!(matches!(
        audio.take_event(),
        Some(RetainedEvent::AudioStatusChanged { .. })
    ));
    for voice in &live {
        assert_eq!(audio.played_position(voice), Some(100));
    }
}

#[test]
fn long_run_with_many_pauses_keeps_records_bounded() {
    let (mut audio, clip) = rig(4800);
    let ring = device(&mut audio);
    let voice = audio.play(&clip, 1.0).unwrap();
    let mut produced = 0u64;
    for round in 0..200 {
        if round % 3 == 0 {
            audio.pause_voice(&voice);
        } else {
            audio.resume_voice(&voice);
        }
        produce(&mut audio, &ring, 1);
        produced += BLOCK as u64;
        consume(&ring, BLOCK);
        let state = audio.state.lock().unwrap();
        assert!(state.blocks.len() <= ring::POSITION_RECORDS);
        assert!(state.retained.len() <= MAX_VOICES);
        drop(state);
    }
    assert_eq!(ring.consumed(), produced);
    let expected = 4800u64.min(produced);
    assert_eq!(audio.played_position(&voice), Some(expected));
}

#[test]
fn null_device_position_tracks_rendered_frames() {
    let mut audio = AudioService::default();
    audio.null_device();
    let clip = audio.load_pcm(RATE, &pcm(4800)).unwrap();
    let voice = audio.play(&clip, 1.0).unwrap();
    assert_eq!(audio.played_position(&voice), None);
    audio.advance(Duration::from_millis(1));
    assert_eq!(audio.played_position(&voice), Some(48));
    assert!(audio.pause_voice(&voice));
    audio.advance(Duration::from_millis(1));
    assert_eq!(audio.played_position(&voice), Some(48));
    assert!(audio.resume_voice(&voice));
    audio.advance(Duration::from_millis(1));
    assert_eq!(audio.played_position(&voice), Some(96));
}

#[test]
fn a_looping_voice_wraps_its_position_and_never_finishes() {
    let (mut audio, clip) = rig(192);
    let ring = device(&mut audio);
    let looping = PlaybackOptions {
        looping: true,
        ..PlaybackOptions::new(1.0)
    };
    let voice = audio.play_with_options(&clip, looping).unwrap();
    produce(&mut audio, &ring, 4);
    consume(&ring, 191);
    assert_eq!(audio.played_position(&voice), Some(191));
    consume(&ring, 1);
    assert_eq!(audio.played_position(&voice), Some(0));
    consume(&ring, 220);
    assert_eq!(audio.played_position(&voice), Some(28));
    assert_eq!(audio.take_event(), None);
    ring.lost.store(true, Ordering::Release);
    assert!(matches!(
        audio.take_event(),
        Some(RetainedEvent::AudioStatusChanged { .. })
    ));
    assert_eq!(audio.played_position(&voice), Some(28));
}
