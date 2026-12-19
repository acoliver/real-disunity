//! The windowless renderer on the render thread.
//!
//! The renderer and its host live on the thread. Main sends each frame as a [`StagePacket`] and
//! gets back what it needs to finish the frame: the frame's output, the renderer's facts about it
//! and the [`RenderReturns`] main applies. Rare requests between frames borrow the host back
//! ([`Remote::lend`]) or run a call on the renderer ([`Remote::call`]); both first wait for the
//! frames already sent.

use super::{Queued, RenderThread};
use crate::ViewerError;
use crate::renderer::{FrameOutput, Renderer, WindowlessStart};
use crate::retained::render_host::{RenderHost, RenderReturns, StagePacket};
use crate::retained::session::FrameFacts;
use std::any::Any;

/// What the thread owns.
pub(crate) struct RenderState {
    renderer: Renderer,
    /// `None` while main has borrowed the host back.
    host: Option<RenderHost>,
}

type Done = Box<dyn Any + Send>;
type Job = Box<dyn FnOnce(&mut RenderState) -> Done + Send>;

/// One frame the thread finished, for main to finish in turn.
pub(crate) struct FrameDone {
    pub(crate) drawn: Result<Option<FrameOutput>, ViewerError>,
    pub(crate) facts: FrameFacts,
    pub(crate) returns: RenderReturns,
}

pub(crate) struct Remote {
    thread: RenderThread<Job, Done>,
    /// Whether main holds the host (lent back), so the next frame carries it to the thread.
    lent: bool,
}

impl Remote {
    /// Builds the renderer on a new render thread and moves `host` there.
    ///
    /// # Errors
    /// Fails when the renderer cannot be built or the thread cannot start.
    pub(crate) fn spawn(start: WindowlessStart, host: RenderHost) -> Result<Self, ViewerError> {
        let thread = RenderThread::spawn(
            move || {
                Ok(RenderState {
                    renderer: Renderer::build_windowless(start)?,
                    host: Some(host),
                })
            },
            |state: &mut RenderState, job: Job| job(state),
        )?;
        Ok(Self {
            thread,
            lent: false,
        })
    }

    /// Sends one frame. With the host lent, `home` gives it back to the thread with the frame.
    ///
    /// # Errors
    /// Fails when the thread has panicked or ended.
    pub(crate) fn send_frame(
        &mut self,
        home: &mut RenderHost,
        parked: impl FnOnce() -> RenderHost,
        packet: StagePacket,
        clock: crate::RenderClock,
    ) -> Result<(), ViewerError> {
        let returning = self.lent.then(|| std::mem::replace(home, parked()));
        self.lent = false;
        let job: Job = Box::new(move |state: &mut RenderState| {
            if let Some(host) = returning {
                state.host = Some(host);
            }
            let host = state
                .host
                .as_mut()
                .expect("the render thread holds the host");
            packet.apply(host);
            state.renderer.set_clock(clock);
            let drawn = state.renderer.render_frame(host);
            let facts = FrameFacts::of(&mut state.renderer, &drawn);
            let returns = host.take_returns();
            Box::new(FrameDone {
                drawn,
                facts,
                returns,
            }) as Done
        });
        self.send(job)
    }

    /// Frames the thread finished since the last call, in order, without waiting.
    ///
    /// # Errors
    /// Fails once the thread has panicked.
    pub(crate) fn finished(&mut self) -> Result<Vec<FrameDone>, ViewerError> {
        Ok(self
            .thread
            .results()?
            .into_iter()
            .map(|done| {
                *done
                    .downcast::<FrameDone>()
                    .expect("only frames run unawaited")
            })
            .collect())
    }

    /// Borrows the host back after every frame sent so far. Returns those frames for main to
    /// finish. The host goes back with the next frame.
    ///
    /// # Errors
    /// Fails when the thread has panicked.
    pub(crate) fn lend(&mut self, home: &mut RenderHost) -> Result<Vec<FrameDone>, ViewerError> {
        if self.lent {
            return Ok(Vec::new());
        }
        let (frames, host) = self
            .call_on_state(|state| state.host.take().expect("the render thread holds the host"))?;
        *home = host;
        self.lent = true;
        Ok(frames)
    }

    /// Runs `work` on the renderer after every frame sent so far, and waits for it. Returns those
    /// frames for main to finish, and what `work` returned.
    ///
    /// # Errors
    /// Fails when the thread has panicked.
    pub(crate) fn call<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut Renderer) -> T + Send + 'static,
    ) -> Result<(Vec<FrameDone>, T), ViewerError> {
        self.call_on_state(move |state| work(&mut state.renderer))
    }

    /// Applies `packet`, then runs `work` on the renderer and its host after every frame sent so
    /// far, and waits for it. Returns those frames, what `work` returned and the host's returns.
    ///
    /// # Errors
    /// Fails when the thread has panicked.
    pub(crate) fn call_with_host<T: Send + 'static>(
        &mut self,
        home: &mut RenderHost,
        parked: impl FnOnce() -> RenderHost,
        packet: StagePacket,
        work: impl FnOnce(&mut Renderer, &mut RenderHost) -> T + Send + 'static,
    ) -> Result<(Vec<FrameDone>, (T, RenderReturns)), ViewerError> {
        let returning = self.lent.then(|| std::mem::replace(home, parked()));
        self.lent = false;
        self.call_on_state(move |state| {
            if let Some(host) = returning {
                state.host = Some(host);
            }
            let host = state
                .host
                .as_mut()
                .expect("the render thread holds the host");
            packet.apply(host);
            let value = work(&mut state.renderer, host);
            (value, host.take_returns())
        })
    }

    /// Waits for everything sent so far, then ends the thread.
    ///
    /// # Errors
    /// Fails when the thread had panicked.
    pub(crate) fn shutdown(&mut self) -> Result<Vec<FrameDone>, ViewerError> {
        let frames = self.settle()?;
        self.thread.shutdown()?;
        Ok(frames)
    }

    /// Waits for every frame sent so far and returns them.
    ///
    /// # Errors
    /// Fails when the thread has panicked.
    pub(crate) fn settle(&mut self) -> Result<Vec<FrameDone>, ViewerError> {
        self.thread.drain()?;
        self.finished()
    }

    fn call_on_state<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut RenderState) -> T + Send + 'static,
    ) -> Result<(Vec<FrameDone>, T), ViewerError> {
        self.send(Box::new(move |state: &mut RenderState| {
            Box::new(work(state)) as Done
        }))?;
        self.thread.drain()?;
        let mut results = self.thread.results()?;
        let value = results
            .pop()
            .and_then(|done| done.downcast::<T>().ok())
            .expect("the call's result comes last");
        let frames = results
            .into_iter()
            .map(|done| {
                *done
                    .downcast::<FrameDone>()
                    .expect("earlier results are frames")
            })
            .collect();
        Ok((frames, *value))
    }

    /// One job may run and one wait; a further one waits for room.
    fn send(&mut self, job: Job) -> Result<(), ViewerError> {
        match self.thread.send(job)? {
            Queued::Sent => Ok(()),
            Queued::Full(job) => self.thread.send_waiting(job),
        }
    }
}
