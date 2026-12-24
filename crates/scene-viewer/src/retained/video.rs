//! Plays a decoded video with its sound, taking the picture's position from the sound.
use super::{
    AudioError, AudioService, AudioServiceError,
    audio::tracks::{PcmTrack, TrackLoop, TrackSet},
};
use std::{num::NonZeroU32, time::Duration};
use worldrunner_texture::video::{
    FrameRate, PictureFrame, VideoCore, VideoDecoder, VideoError, VideoInfo,
};

#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error)]
pub enum VideoPlaybackError {
    #[error(transparent)]
    Video(#[from] VideoError),
    #[error(transparent)]
    Audio(#[from] AudioServiceError),
    #[error("a clip track cannot repeat on its own length, because it sets the picture's position")]
    ClipRepeatsAlone,
}

#[derive(Debug)]
pub enum VideoState {
    Ready,
    Playing,
    Paused,
    /// The picture ended. A looping video never reports this.
    Finished,
    Stopped,
    Failed(VideoPlaybackError),
}

#[derive(Clone, Debug, Default)]
pub struct VideoSound {
    /// Sets the picture's position while it plays.
    pub clip: Option<PcmTrack>,
    /// Music and speech, which start with the picture but do not set its position.
    pub extra: Vec<PcmTrack>,
}

/// The picture's position, and the session time at which it was right.
#[derive(Clone, Copy, Default)]
struct Clock {
    position: Duration,
    at: Duration,
}
impl Clock {
    fn run(&mut self, now: Duration) {
        self.position += now.saturating_sub(self.at);
        self.at = now;
    }
    fn follow(&mut self, position: Duration, now: Duration) {
        self.position = self.position.max(position);
        self.at = now;
    }
}

#[derive(Clone, Copy)]
enum Phase {
    /// Nothing starts until the core has a picture to show with it.
    Waiting { first: bool },
    /// `clip` is the clip track's rate while that track sets the position.
    Showing { clip: Option<FrameRate> },
}

/// One video and its tracks. Pass the same `AudioService` to every call.
///
/// While the clip track plays, the picture follows the frames the device has played.
/// Without one, or once it ends or loses its device, the picture follows `now`.
/// Dropping the player stops its voices and unloads its clips.
pub struct VideoPlayback {
    core: VideoCore,
    sound: VideoSound,
    clip_rate: Option<FrameRate>,
    looping: bool,
    state: VideoState,
    /// `None` without a run, and for a run that has no usable audio service.
    tracks: Option<TrackSet>,
    phase: Phase,
    clock: Clock,
}

impl VideoPlayback {
    pub fn new(
        decoder: Box<dyn VideoDecoder>,
        sound: VideoSound,
        looping: bool,
    ) -> Result<Self, VideoPlaybackError> {
        let clip_rate = match &sound.clip {
            Some(clip) if clip.repeat == TrackLoop::Own => {
                return Err(VideoPlaybackError::ClipRepeatsAlone);
            }
            Some(clip) => Some(FrameRate {
                numerator: NonZeroU32::new(clip.sample_rate)
                    .ok_or(AudioServiceError::Audio(AudioError::InvalidSampleRate))?,
                denominator: NonZeroU32::MIN,
            }),
            None => None,
        };
        Ok(Self {
            core: VideoCore::new(decoder),
            sound,
            clip_rate,
            looping,
            state: VideoState::Ready,
            tracks: None,
            phase: Phase::Waiting { first: true },
            clock: Clock::default(),
        })
    }

    pub const fn info(&self) -> VideoInfo {
        self.core.info()
    }

    pub const fn state(&self) -> &VideoState {
        &self.state
    }

    /// The picture last shown. It stays after a stop, an ending or a failure.
    pub fn current_frame(&self) -> Option<&PictureFrame> {
        self.core.current_frame()
    }

    /// Changes with each new picture. See `VideoCore::revision`.
    pub const fn revision(&self) -> u64 {
        self.core.revision()
    }

    /// Resumes a paused video, and starts any other from the beginning unless it is
    /// already playing. Sound starts with the first picture, in a later `update`.
    pub fn play(&mut self, now: Duration, audio: &mut AudioService) -> &VideoState {
        match self.state {
            VideoState::Playing => {}
            VideoState::Paused => {
                self.clock.at = now;
                if let Some(tracks) = &self.tracks {
                    tracks.set_paused(false, audio);
                }
                self.state = VideoState::Playing;
            }
            _ => {
                self.stop();
                match self.begin(audio) {
                    Ok(()) => self.state = VideoState::Playing,
                    Err(error) => self.fail(error),
                }
            }
        }
        &self.state
    }

    /// Holds the picture and this video's voices. Sound already queued in the device
    /// still plays, and the picture catches up with it on resume.
    ///
    /// Only a playing video can be paused. Once the picture has finished, tracks that
    /// outlast it play to their end unless `stop` or a global pause cuts them.
    pub fn pause(&mut self, now: Duration, audio: &AudioService) {
        if !matches!(self.state, VideoState::Playing) {
            return;
        }
        self.move_clock(now, audio);
        if let Some(tracks) = &self.tracks {
            tracks.set_paused(true, audio);
        }
        self.state = VideoState::Paused;
    }

    /// Stops every track and unloads it. The next `play` starts from the beginning.
    pub fn stop(&mut self) {
        self.tracks = None;
        self.core.stop();
        self.phase = Phase::Waiting { first: true };
        self.state = VideoState::Stopped;
    }

    /// Shows the picture due now, without blocking.
    pub fn update(&mut self, now: Duration, audio: &mut AudioService) -> &VideoState {
        if matches!(self.state, VideoState::Playing)
            && let Err(error) = self.advance(now, audio)
        {
            self.fail(error);
        }
        &self.state
    }

    fn begin(&mut self, audio: &mut AudioService) -> Result<(), VideoPlaybackError> {
        let sound = &self.sound;
        self.tracks = match TrackSet::load(audio, sound.clip.iter().chain(&sound.extra)) {
            Ok(tracks) => Some(tracks),
            Err(AudioServiceError::Unavailable(_)) => None,
            Err(error) => return Err(error.into()),
        };
        self.core.start()?;
        Ok(())
    }

    fn fail(&mut self, error: VideoPlaybackError) {
        self.stop();
        self.state = VideoState::Failed(error);
    }

    fn advance(
        &mut self,
        now: Duration,
        audio: &mut AudioService,
    ) -> Result<(), VideoPlaybackError> {
        if let Phase::Waiting { first } = self.phase {
            if !self.core.receive()? || !self.start_tracks(first, audio)? {
                return Ok(());
            }
            self.clock = Clock {
                position: Duration::ZERO,
                at: now,
            };
            self.phase = Phase::Showing {
                clip: self.driving_rate(first),
            };
        }
        self.move_clock(now, audio);
        if self.core.update(self.clock.position)?.is_some() {
            self.end_run(audio)?;
        }
        Ok(())
    }

    /// Returns false while a global pause refuses new voices, so that the picture waits
    /// for its sound.
    fn start_tracks(
        &mut self,
        first: bool,
        audio: &mut AudioService,
    ) -> Result<bool, VideoPlaybackError> {
        let Some(tracks) = &mut self.tracks else {
            return Ok(true);
        };
        match tracks.start(first, audio) {
            Ok(()) => Ok(true),
            Err(AudioServiceError::Audio(AudioError::Paused)) => Ok(false),
            Err(AudioServiceError::Unavailable(_)) => {
                self.tracks = None;
                Ok(true)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The clip track's rate if it plays in this run.
    fn driving_rate(&self, first: bool) -> Option<FrameRate> {
        let clip = self.sound.clip.as_ref()?;
        let plays = self.tracks.is_some() && (first || clip.repeat == TrackLoop::WithPicture);
        self.clip_rate.filter(|_| plays)
    }

    fn move_clock(&mut self, now: Duration, audio: &AudioService) {
        let Phase::Showing { clip } = &mut self.phase else {
            return;
        };
        let Some((rate, tracks)) = clip.zip(self.tracks.as_ref()) else {
            self.clock.run(now);
            return;
        };
        let heard = tracks.first_heard(audio);
        let position = heard.frames.and_then(|frames| rate.time_of(frames));
        self.clock.follow(position.unwrap_or_default(), now);
        if heard.over {
            *clip = None;
        }
    }

    fn end_run(&mut self, audio: &AudioService) -> Result<(), VideoPlaybackError> {
        let ending = if self.looping {
            TrackLoop::WithPicture
        } else {
            TrackLoop::Own
        };
        if let Some(tracks) = &mut self.tracks {
            tracks.stop(ending, audio);
        }
        if self.looping {
            self.core.stop();
            self.core.start()?;
            self.phase = Phase::Waiting { first: false };
        } else {
            self.state = VideoState::Finished;
        }
        Ok(())
    }
}
