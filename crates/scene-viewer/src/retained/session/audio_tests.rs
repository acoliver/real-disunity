use super::*;
use crate::{AudioCapture, AudioStatus, AudioUnavailable, RetainedEventHost};
use std::{cell::RefCell, rc::Rc, time::Duration};

#[derive(Default)]
struct Driver {
    events: Rc<RefCell<Vec<RetainedEvent>>>,
}
impl RetainedDriver for Driver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        Ok(())
    }
    fn event(
        &mut self,
        host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        let expected = if matches!(event, RetainedEvent::Shutdown) {
            AudioStatus::Closed
        } else {
            AudioStatus::Unavailable(AudioUnavailable::NullDevice)
        };
        assert_eq!(host.audio().status(), expected);
        self.events.borrow_mut().push(event.clone());
        Ok(())
    }
}
use crate::retained::audio::test_support::clip;
#[test]
fn null_audio_completion_uses_session_time_and_shared_hook() {
    let mut host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    host.audio.null_device();
    assert_eq!(
        host.audio().status(),
        AudioStatus::Unavailable(AudioUnavailable::NullDevice)
    );
    let clip = host.audio().load_wav(&clip()).unwrap();
    let voice = host.audio().play(&clip, 1.0).unwrap();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut session = Session::new(host, &mut driver);
    session.host_ready().unwrap();
    events.borrow_mut().clear();
    session.host.audio.advance(Duration::from_millis(999));
    session.host_ready().unwrap();
    assert!(events.borrow().is_empty());
    session.host.audio.advance(Duration::from_millis(1));
    session.host_ready().unwrap();
    assert_eq!(*events.borrow(), [RetainedEvent::AudioFinished { voice }]);
    session.host_ready().unwrap();
    assert_eq!(events.borrow().len(), 1);
    session.shutdown().unwrap();
    assert!(session.host.audio().play(&clip, 1.0).is_err());
}

#[test]
fn null_capture_hashes_what_a_tick_renderer_renders() {
    use worldrunner_world_simulation::TimeSpan;
    use worldrunner_world_simulation::audio::{
        AudioMixer,
        headless::{HashSink, TickRenderer},
    };

    let wav = clip();
    let mut host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    host.audio.null_device();
    let clip = host.audio.load_wav(&wav).unwrap();
    host.audio.play(&clip, 1.0).unwrap();
    host.audio
        .set_capture(AudioCapture::Hash(HashSink::default()))
        .unwrap();
    let mut driver = Driver::default();
    let mut session = Session::new(host, &mut driver);
    for _ in 0..60 {
        session.host.audio.advance(Duration::from_millis(20));
    }
    let AudioCapture::Hash(captured) = session.host.audio.take_capture().unwrap() else {
        panic!("hash capture expected");
    };

    let mut mixer = AudioMixer::new(48_000).unwrap();
    let clip = mixer.load_wav(&wav).unwrap();
    mixer.play(&clip, 1.0).unwrap();
    let mut renderer = TickRenderer::new(48_000, TimeSpan::FIXED).unwrap();
    let mut expected = HashSink::default();
    for _ in 0..60 {
        renderer.render_step(&mut mixer, &mut expected).unwrap();
    }
    assert_eq!(captured.frames(), expected.frames());
    assert_eq!(captured.finish(), expected.finish());
    session.shutdown().unwrap();
}

#[test]
fn sixty_hertz_steps_render_800_frames_each() {
    use worldrunner_world_simulation::audio::headless::BufferSink;

    let mut host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    host.audio.null_device();
    host.audio
        .set_capture(AudioCapture::Buffer(BufferSink::new(48_000).unwrap()))
        .unwrap();
    let mut driver = Driver::default();
    let mut session = Session::new(host, &mut driver);
    for _ in 0..60 {
        session.host.audio.advance(Duration::from_nanos(16_666_667));
    }
    let AudioCapture::Buffer(captured) = session.host.audio.take_capture().unwrap() else {
        panic!("buffer capture expected");
    };
    assert_eq!(captured.frames().len(), 48_000);
    session.shutdown().unwrap();
}

#[test]
fn capture_is_refused_off_the_null_device() {
    use worldrunner_world_simulation::audio::headless::HashSink;

    let mut audio = crate::retained::audio::AudioService::default();
    assert!(matches!(
        audio.set_capture(AudioCapture::Hash(HashSink::default())),
        Err(crate::AudioServiceError::Unavailable(
            AudioStatus::Unavailable(AudioUnavailable::NotStarted)
        ))
    ));
}

#[test]
fn start_device_refuses_a_capturing_null_device() {
    use worldrunner_world_simulation::audio::headless::HashSink;

    let mut audio = crate::retained::audio::AudioService::default();
    audio.null_device();
    audio
        .set_capture(AudioCapture::Hash(HashSink::default()))
        .unwrap();
    assert!(matches!(
        audio.start_device(|_| unreachable!("null device refuses before opening")),
        Err(crate::AudioServiceError::Unavailable(
            AudioStatus::Unavailable(AudioUnavailable::NullDevice)
        ))
    ));
    assert!(matches!(audio.take_capture(), Some(AudioCapture::Hash(_))));
}

#[test]
fn capture_is_readable_after_shutdown() {
    use worldrunner_world_simulation::audio::headless::HashSink;

    let mut audio = crate::retained::audio::AudioService::default();
    audio.null_device();
    audio
        .set_capture(AudioCapture::Hash(HashSink::default()))
        .unwrap();
    assert!(matches!(
        audio
            .set_capture(AudioCapture::Buffer(
                worldrunner_world_simulation::audio::headless::BufferSink::new(48_000).unwrap()
            ))
            .unwrap(),
        Some(AudioCapture::Hash(_))
    ));
    audio.shutdown();
    assert!(matches!(
        audio.take_capture(),
        Some(AudioCapture::Buffer(_))
    ));
    assert!(audio.take_capture().is_none());
}

#[test]
fn completions_still_arrive_as_events() {
    use worldrunner_world_simulation::audio::headless::HashSink;

    let mut host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    host.audio.null_device();
    host.audio
        .set_capture(AudioCapture::Hash(HashSink::default()))
        .unwrap();
    let clip = host.audio.load_wav(&clip()).unwrap();
    let voice = host.audio.play(&clip, 1.0).unwrap();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut session = Session::new(host, &mut driver);
    session.host_ready().unwrap();
    events.borrow_mut().clear();
    session.host.audio.advance(Duration::from_millis(999));
    session.host_ready().unwrap();
    assert!(events.borrow().is_empty());
    session.host.audio.advance(Duration::from_millis(1));
    session.host_ready().unwrap();
    assert_eq!(*events.borrow(), [RetainedEvent::AudioFinished { voice }]);
    session.host_ready().unwrap();
    assert_eq!(events.borrow().len(), 1);
    session.shutdown().unwrap();
}

#[test]
fn pass_throughs_reach_the_mixer() {
    use glam::Vec3;
    use worldrunner_world_simulation::audio::{
        Attenuation, AudioMixer, Listener, Panning, Pitch, PlaybackOptions, Positional,
    };

    let wav = clip();
    let mut mixer = AudioMixer::new(48_000).unwrap();
    let mixer_clip = mixer.load_wav(&wav).unwrap();
    let mut host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    host.audio.null_device();
    let clip = host.audio.load_wav(&wav).unwrap();
    let listener = Listener::new(Vec3::ZERO, Vec3::Y, Vec3::Z).unwrap();
    mixer.set_listener(listener);
    host.audio.set_listener(listener).unwrap();
    let voice = host
        .audio
        .play_with_options(
            &clip,
            PlaybackOptions {
                positional: Some(Positional {
                    position: Vec3::Y,
                    attenuation: Attenuation::FLAT,
                    panning: Panning::Centre,
                }),
                ..PlaybackOptions::new(1.0)
            },
        )
        .unwrap();
    let mixer_voice = mixer
        .play_with_options(
            &mixer_clip,
            PlaybackOptions {
                positional: Some(Positional {
                    position: Vec3::Y,
                    attenuation: Attenuation::FLAT,
                    panning: Panning::Centre,
                }),
                ..PlaybackOptions::new(1.0)
            },
        )
        .unwrap();
    assert_eq!(
        host.audio.set_voice_position(&voice, Vec3::Y).unwrap(),
        mixer.set_voice_position(&mixer_voice, Vec3::Y).unwrap()
    );
    assert_eq!(
        host.audio.voice_frames(&clip, Pitch::ONE, 0).unwrap(),
        mixer.voice_frames(&mixer_clip, Pitch::ONE, 0).unwrap()
    );
    assert!(host.audio.stop(&voice));
    mixer.stop(&mixer_voice);
    assert_eq!(
        host.audio.set_voice_position(&voice, Vec3::Y).unwrap(),
        mixer.set_voice_position(&mixer_voice, Vec3::Y).unwrap()
    );
}
