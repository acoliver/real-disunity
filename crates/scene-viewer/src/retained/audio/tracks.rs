//! Clips and voices that belong to one video and are released together.
use super::{AudioService, AudioServiceError, ClipHandle, PlaybackOptions, State, VoiceHandle};
use std::io::Write;
use std::sync::{Arc, Mutex};

/// What a track does when a looping picture starts again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackLoop {
    /// Plays once, uncut by the picture's loops.
    Once,
    /// Repeats on its own length until the video ends.
    Own,
    /// Starts again with the picture.
    WithPicture,
}

/// One stereo 16-bit track.
#[derive(Clone, Debug)]
pub struct PcmTrack {
    pub sample_rate: u32,
    /// Shared with the mixer while the track is loaded.
    pub samples: Arc<[[i16; 2]]>,
    pub gain: f32,
    pub bus: Option<String>,
    pub repeat: TrackLoop,
}

struct Track {
    clip: ClipHandle,
    frames: u64,
    options: PlaybackOptions,
    repeat: TrackLoop,
    voice: Option<VoiceHandle>,
}

/// How far the device has played a track.
pub(in crate::retained) struct Heard {
    /// Source frames, or `None` before the first one is played.
    pub frames: Option<u64>,
    /// The track ended or its device was lost, so `frames` will not change again.
    pub over: bool,
}

/// Dropping the set stops its voices and unloads its clips. It holds the mixer state
/// because a drop has no `AudioService` to call.
pub(in crate::retained) struct TrackSet {
    state: Arc<Mutex<State>>,
    tracks: Vec<Track>,
}

impl TrackSet {
    pub fn load<'a>(
        audio: &mut AudioService,
        tracks: impl IntoIterator<Item = &'a PcmTrack>,
    ) -> Result<Self, AudioServiceError> {
        let mut set = Self {
            state: Arc::clone(&audio.state),
            tracks: Vec::new(),
        };
        for track in tracks {
            let clip = audio.load_shared_pcm(track.sample_rate, Arc::clone(&track.samples))?;
            set.tracks.push(Track {
                clip,
                frames: track.samples.len() as u64,
                options: PlaybackOptions {
                    bus: track.bus.clone(),
                    looping: track.repeat == TrackLoop::Own,
                    ..PlaybackOptions::new(track.gain)
                },
                repeat: track.repeat,
                voice: None,
            });
        }
        Ok(set)
    }

    /// Starts every track on the first run and the `WithPicture` tracks on later ones,
    /// all on the same output frame or none.
    pub fn start(
        &mut self,
        first: bool,
        audio: &mut AudioService,
    ) -> Result<(), AudioServiceError> {
        let mut due: Vec<_> = self
            .tracks
            .iter_mut()
            .filter(|track| first || track.repeat == TrackLoop::WithPicture)
            .collect();
        if due.is_empty() {
            return Ok(());
        }
        let entries = due
            .iter()
            .map(|track| (track.clip.clone(), track.options.clone()))
            .collect();
        let voices = audio.play_together(entries)?;
        for (track, voice) in due.iter_mut().zip(voices) {
            track.voice = Some(voice);
        }
        Ok(())
    }

    pub fn stop(&mut self, repeat: TrackLoop, audio: &AudioService) {
        let mut state = audio.lock();
        for track in &mut self.tracks {
            if track.repeat == repeat
                && let Some(voice) = track.voice.take()
            {
                state.stop(&voice);
            }
        }
    }

    pub fn set_paused(&self, paused: bool, audio: &AudioService) {
        let voices: Vec<_> = self
            .tracks
            .iter()
            .filter_map(|track| track.voice.clone())
            .collect();
        audio.lock().mixer.set_voices_paused(&voices, paused);
    }

    /// How far the first track has been heard. A set with no voice there is over.
    pub fn first_heard(&self, audio: &AudioService) -> Heard {
        let Some((track, voice)) = self
            .tracks
            .first()
            .and_then(|track| Some((track, track.voice.as_ref()?)))
        else {
            return Heard {
                frames: None,
                over: true,
            };
        };
        let frames = audio.played_position(voice);
        // An undelivered ending is still held, since the device may not have reached it.
        let over =
            frames.is_some_and(|played| played >= track.frames) || !audio.lock().holds(voice);
        Heard { frames, over }
    }

    #[cfg(test)]
    pub fn handles(&self) -> Vec<(ClipHandle, Option<VoiceHandle>)> {
        self.tracks
            .iter()
            .map(|track| (track.clip.clone(), track.voice.clone()))
            .collect()
    }
}

impl Drop for TrackSet {
    fn drop(&mut self) {
        // A second panic while unwinding would abort and hide the one that poisoned the lock.
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let mut unloaded = Ok(0);
        for track in self.tracks.drain(..) {
            if let Some(voice) = track.voice {
                state.stop(&voice);
            }
            unloaded = unloaded.and(state.mixer.unload(&track.clip));
        }
        // The mixer thread must not wait for stderr.
        drop(state);
        if let Err(error) = unloaded {
            // An I/O failure must not panic in Drop.
            let _ = writeln!(std::io::stderr(), "video track stayed loaded: {error}");
        }
    }
}
