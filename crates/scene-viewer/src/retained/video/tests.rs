use super::*;
use crate::retained::{ClipHandle, ExistingVoices, VoiceHandle, audio::test_support::FakeDevice};
use std::{sync::Arc, thread};
use worldrunner_texture::video::{Decoded, DecoderError, FramePixels};

const RATE: u32 = 48000;
/// Output frames in a tenth of a second, which is one decoder index.
const TENTH: usize = 4800;

/// Ten indices per second, with new pictures only at the listed indices.
struct Fake {
    pictures: Vec<u64>,
    end: u64,
    fail_at: Option<u64>,
}
impl Fake {
    fn every(end: u64) -> Self {
        Self {
            pictures: (0..end).collect(),
            end,
            fail_at: None,
        }
    }
}
impl VideoDecoder for Fake {
    fn info(&self) -> VideoInfo {
        VideoInfo {
            size: [1, 1],
            rate: FrameRate {
                numerator: NonZeroU32::new(10).unwrap(),
                denominator: NonZeroU32::MIN,
            },
            frame_count: None,
        }
    }
    fn frame(&mut self, index: u64) -> Result<Decoded, DecoderError> {
        if self.fail_at == Some(index) {
            return Err("broken sector".into());
        }
        if index >= self.end {
            return Ok(Decoded::End);
        }
        let later = self.pictures.iter().find(|&&picture| picture > index);
        let next = Some(later.copied().unwrap_or(self.end));
        if !self.pictures.contains(&index) {
            return Ok(Decoded::Unchanged { next });
        }
        let pixels = FramePixels::Rgba8(Arc::new(vec![0; 4]));
        Ok(Decoded::Frame { pixels, next })
    }
    fn rewind(&mut self) -> Result<(), DecoderError> {
        Ok(())
    }
}

fn at(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn track(frames: usize, repeat: TrackLoop) -> PcmTrack {
    PcmTrack {
        sample_rate: RATE,
        samples: vec![[100, -100]; frames].into(),
        gain: 1.0,
        bus: None,
        repeat,
    }
}

fn clip(frames: usize) -> VideoSound {
    VideoSound {
        clip: Some(track(frames, TrackLoop::WithPicture)),
        extra: Vec::new(),
    }
}

fn null_audio() -> AudioService {
    let mut audio = AudioService::default();
    audio.null_device();
    audio
}

fn playback(decoder: Fake, sound: VideoSound, looping: bool) -> VideoPlayback {
    VideoPlayback::new(Box::new(decoder), sound, looping).unwrap()
}

/// Repeats `update` at one time until the decode thread has caught up.
fn until(
    video: &mut VideoPlayback,
    audio: &mut AudioService,
    now: u64,
    done: impl Fn(&VideoPlayback) -> bool,
) {
    for _ in 0..5000 {
        video.update(at(now), audio);
        if done(video) {
            return;
        }
        thread::sleep(at(1));
    }
    panic!(
        "not reached at {now} ms, {:?}, tick {:?}",
        video.state,
        tick(video)
    );
}

fn tick(video: &VideoPlayback) -> Option<u64> {
    video.current_frame().map(|frame| frame.tick)
}

fn until_tick(video: &mut VideoPlayback, audio: &mut AudioService, now: u64, expected: u64) {
    until(video, audio, now, |video| tick(video) == Some(expected));
}

fn start(video: &mut VideoPlayback, audio: &mut AudioService, now: u64) {
    video.play(at(now), audio);
    until(video, audio, now, showing);
}

fn showing(video: &VideoPlayback) -> bool {
    matches!(video.phase, Phase::Showing { .. })
}

fn handles(video: &VideoPlayback) -> Vec<(ClipHandle, Option<VoiceHandle>)> {
    video.tracks.as_ref().unwrap().handles()
}

fn voice(video: &VideoPlayback, index: usize) -> VoiceHandle {
    handles(video)[index].1.clone().unwrap()
}

fn assert_released(audio: &mut AudioService, clips: Vec<(ClipHandle, Option<VoiceHandle>)>) {
    for (clip, voice) in clips {
        assert!(voice.is_none_or(|voice| !audio.stop(&voice)));
        assert!(matches!(
            audio.unload(&clip),
            Err(AudioServiceError::Audio(AudioError::UnknownClip))
        ));
    }
}

#[test]
fn sparse_pictures_follow_the_sound_and_not_the_session_clock() {
    let mut audio = null_audio();
    let decoder = Fake {
        pictures: vec![0, 3, 7],
        ..Fake::every(10)
    };
    let mut video = playback(decoder, clip(TENTH * 10), false);
    start(&mut video, &mut audio, 0);
    audio.advance(at(299));
    until_tick(&mut video, &mut audio, 9000, 0);
    assert!(video.clock.position < at(300));
    audio.advance(at(1));
    until_tick(&mut video, &mut audio, 9000, 3);
    audio.advance(at(400));
    until_tick(&mut video, &mut audio, 9000, 7);
}

#[test]
fn the_picture_carries_on_when_the_clip_track_ends_early() {
    let mut audio = null_audio();
    let mut video = playback(Fake::every(10), clip(TENTH * 5), false);
    start(&mut video, &mut audio, 0);
    audio.advance(at(600));
    until_tick(&mut video, &mut audio, 600, 5);
    assert_eq!(video.clock.position, at(500));
    until_tick(&mut video, &mut audio, 800, 7);
    until(&mut video, &mut audio, 1100, |video| {
        matches!(video.state, VideoState::Finished)
    });
    assert_eq!(tick(&video), Some(9));
}

#[test]
fn pause_and_resume_keep_sound_and_picture_together() {
    let mut audio = null_audio();
    let mut video = playback(Fake::every(10), clip(TENTH * 10), false);
    start(&mut video, &mut audio, 0);
    audio.advance(at(300));
    until_tick(&mut video, &mut audio, 300, 3);
    video.pause(at(300), &audio);
    audio.advance(at(400));
    video.update(at(700), &mut audio);
    assert!(matches!(video.state, VideoState::Paused));
    assert_eq!(audio.played_position(&voice(&video, 0)), Some(14400));
    video.play(at(5000), &mut audio);
    video.update(at(5000), &mut audio);
    assert_eq!((tick(&video), video.clock.position), (Some(3), at(300)));
    audio.advance(at(100));
    until_tick(&mut video, &mut audio, 5100, 4);
}

#[test]
fn pause_holds_a_picture_that_has_no_sound() {
    let mut audio = null_audio();
    let mut video = playback(Fake::every(10), VideoSound::default(), false);
    start(&mut video, &mut audio, 1000);
    until_tick(&mut video, &mut audio, 1200, 2);
    video.pause(at(1250), &audio);
    video.play(at(9000), &mut audio);
    video.update(at(9000), &mut audio);
    assert_eq!(video.clock.position, at(250));
    until_tick(&mut video, &mut audio, 9050, 3);
}

#[test]
fn a_loop_restarts_the_picture_and_its_clip_track_together() {
    let mut audio = null_audio();
    let mut video = playback(Fake::every(5), clip(TENTH * 8), true);
    start(&mut video, &mut audio, 0);
    let first = voice(&video, 0);
    audio.advance(at(500));
    until(&mut video, &mut audio, 500, |video| {
        showing(video) && handles(video)[0].1.as_ref() != Some(&first)
    });
    assert!(!audio.stop(&first));
    assert_eq!(
        (tick(&video), video.clock.position),
        (Some(0), Duration::ZERO)
    );
    audio.advance(at(200));
    until_tick(&mut video, &mut audio, 700, 2);
    assert_eq!(audio.played_position(&voice(&video, 0)), Some(9600));
}

#[test]
fn a_loop_leaves_tracks_with_their_own_length_alone() {
    let mut audio = null_audio();
    let sound = VideoSound {
        clip: None,
        extra: vec![
            track(TENTH * 5, TrackLoop::Own),
            track(TENTH * 8, TrackLoop::Once),
        ],
    };
    let mut video = playback(Fake::every(3), sound, true);
    start(&mut video, &mut audio, 0);
    let (music, speech) = (voice(&video, 0), voice(&video, 1));
    audio.advance(at(300));
    until(&mut video, &mut audio, 300, |video| {
        matches!(video.phase, Phase::Waiting { first: false })
    });
    until(&mut video, &mut audio, 300, showing);
    audio.advance(at(300));
    video.update(at(400), &mut audio);
    assert_eq!((voice(&video, 0), voice(&video, 1)), (music, speech));
    assert_eq!(audio.played_position(&voice(&video, 0)), Some(4800));
    assert_eq!(audio.played_position(&voice(&video, 1)), Some(28800));
    audio.advance(at(300));
    assert_eq!(audio.played_position(&voice(&video, 0)), Some(19200));
    assert_eq!(audio.played_position(&voice(&video, 1)), Some(38400));
    assert!(matches!(video.state, VideoState::Playing));
}

#[test]
fn a_decoder_error_fails_the_video_and_releases_every_track() {
    let mut audio = null_audio();
    let mut sound = clip(TENTH * 10);
    sound.extra.push(track(TENTH, TrackLoop::Own));
    let decoder = Fake {
        fail_at: Some(8),
        ..Fake::every(10)
    };
    let mut video = playback(decoder, sound, false);
    start(&mut video, &mut audio, 0);
    let clips = handles(&video);
    audio.advance(at(700));
    until(&mut video, &mut audio, 700, |video| {
        matches!(
            video.state,
            VideoState::Failed(VideoPlaybackError::Video(VideoError::Decoder(_)))
        )
    });
    assert!(video.current_frame().is_some());
    assert_released(&mut audio, clips);
}

#[test]
fn the_longest_clip_plays_again_and_again() {
    let mut audio = null_audio();
    let mut video = playback(Fake::every(10), clip(3401 * 1508), false);
    // Four copies exceed the mixer's 64 MiB, so a clip that stayed loaded would be refused.
    for _ in 0..4 {
        start(&mut video, &mut audio, 0);
        audio.advance(at(100));
        until_tick(&mut video, &mut audio, 0, 1);
        assert_eq!(audio.played_position(&voice(&video, 0)), Some(4800));
        video.stop();
        assert!(matches!(video.state, VideoState::Stopped));
    }
}

#[test]
fn a_playing_track_is_in_memory_once() {
    let mut audio = null_audio();
    let sound = clip(TENTH);
    let samples = Arc::clone(&sound.clip.as_ref().unwrap().samples);
    let mut video = playback(Fake::every(10), sound, false);
    start(&mut video, &mut audio, 0);
    // This test, the player, and the mixer's clip and voice. A copy would not be counted.
    assert_eq!(Arc::strong_count(&samples), 4);
}

#[test]
fn pausing_a_video_leaves_other_voices_playing() {
    let mut audio = null_audio();
    let other = audio.load_pcm(RATE, &vec![[1, 1]; TENTH * 10]).unwrap();
    let other = audio.play(&other, 1.0).unwrap();
    let mut video = playback(Fake::every(10), clip(TENTH * 10), false);
    start(&mut video, &mut audio, 0);
    video.pause(at(0), &audio);
    audio.advance(at(100));
    assert_eq!(audio.played_position(&other), Some(4800));
    assert_eq!(audio.played_position(&voice(&video, 0)), Some(0));
}

#[test]
fn a_global_resume_does_not_restart_a_paused_video() {
    let mut audio = null_audio();
    let mut video = playback(Fake::every(10), clip(TENTH * 10), false);
    start(&mut video, &mut audio, 0);
    audio.advance(at(100));
    video.pause(at(100), &audio);
    audio.pause(1, ExistingVoices::Suspend).unwrap();
    audio.resume(1).unwrap();
    audio.advance(at(100));
    assert_eq!(audio.played_position(&voice(&video, 0)), Some(4800));
    video.play(at(200), &mut audio);
    audio.advance(at(100));
    until_tick(&mut video, &mut audio, 300, 2);
}

#[test]
fn a_video_waits_for_a_global_pause_to_end_before_it_starts() {
    let mut audio = null_audio();
    audio.pause(1, ExistingVoices::Suspend).unwrap();
    let mut video = playback(Fake::every(10), clip(TENTH * 10), false);
    video.play(at(0), &mut audio);
    video.core.wait_for_next_frame().unwrap();
    video.update(at(100), &mut audio);
    assert!(video.tracks.is_some() && !showing(&video) && video.current_frame().is_none());
    audio.resume(1).unwrap();
    until_tick(&mut video, &mut audio, 200, 0);
    assert_eq!(video.clock.position, Duration::ZERO);
}

#[test]
fn losing_the_device_leaves_the_picture_running_from_the_last_sound() {
    let mut audio = AudioService::default();
    let device = FakeDevice::attach(&mut audio);
    let mut video = playback(Fake::every(10), clip(TENTH * 10), false);
    start(&mut video, &mut audio, 0);
    let mut heard = 0;
    for frames in [1, 700, 37, 9000, 62] {
        device.play(&audio, frames);
        heard += frames as u64;
        video.update(at(0), &mut audio);
        assert_eq!(audio.played_position(&voice(&video, 0)), Some(heard));
    }
    until_tick(&mut video, &mut audio, 0, 2);
    let last = video.clock.position;
    device.lose();
    while audio.take_event().is_some() {}
    video.update(at(1000), &mut audio);
    assert_eq!(video.clock.position, last);
    until_tick(&mut video, &mut audio, 1200, 4);
    assert_eq!(video.clock.position, last + at(200));
}

#[test]
fn a_video_without_an_audio_device_plays_on_the_session_clock() {
    let mut audio = AudioService::default();
    let mut video = playback(Fake::every(10), clip(TENTH * 10), false);
    start(&mut video, &mut audio, 500);
    assert!(video.tracks.is_none());
    until_tick(&mut video, &mut audio, 900, 4);
}

#[test]
fn dropping_a_playing_video_releases_every_track() {
    let mut audio = null_audio();
    let mut video = playback(Fake::every(10), clip(TENTH * 10), false);
    start(&mut video, &mut audio, 0);
    let clips = handles(&video);
    drop(video);
    assert_released(&mut audio, clips);
}

#[test]
fn a_clip_track_cannot_repeat_on_its_own_length() {
    let sound = VideoSound {
        clip: Some(track(TENTH, TrackLoop::Own)),
        extra: Vec::new(),
    };
    assert!(matches!(
        VideoPlayback::new(Box::new(Fake::every(1)), sound, true),
        Err(VideoPlaybackError::ClipRepeatsAlone)
    ));
}
