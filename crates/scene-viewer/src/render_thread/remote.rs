//! The windowless renderer on the render thread.
//!
//! The renderer and its host live on the thread. Main sends each frame as a [`StagePacket`] and
//! gets back what it needs to finish the frame: the frame's output, the renderer's facts about it
//! and the [`RenderReturns`] main applies. Rare requests between frames borrow the host back
//! ([`Remote::lend`]) or run a call on the renderer ([`Remote::call`]); both first wait for the
//! frames already sent.

#[cfg(test)]
use super::gate::Gate;
use super::{Queued, RenderThread};
use crate::ViewerError;
#[cfg(feature = "test-support")]
use crate::entry_observation;
#[cfg(feature = "test-support")]
use crate::entry_observation::Observation;
use crate::renderer::{FrameOutput, Renderer};
use crate::retained::render_host::{RenderHost, RenderReturns, StagePacket};
use crate::retained::session::FrameFacts;
use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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
    #[cfg(feature = "test-support")]
    pub(crate) observation: Option<Observation>,
}

/// A collection of finished GPU work the thread ran between frames.
pub(crate) struct Collected {
    /// Whether completion polling is still needed.
    pub(crate) pending: Result<bool, ViewerError>,
    pub(crate) returns: RenderReturns,
    #[cfg(feature = "test-support")]
    pub(crate) observation: Option<Observation>,
}

/// What came back from the thread, in the order it was sent.
pub(crate) enum Finished {
    Frame(Box<FrameDone>),
    Collected(Box<Collected>),
}

#[cfg(feature = "test-support")]
fn absorb(observation: Option<Observation>) {
    if let Some(observation) = observation {
        entry_observation::absorb(observation);
    }
}

pub(crate) struct Remote {
    thread: RenderThread<Job, Done>,
    /// Whether main holds the host (lent back), so the next frame carries it to the thread.
    lent: bool,
    /// Frames and collections sent that have not come back.
    outstanding: usize,
    /// Set at shutdown: frames still queued are dropped undrawn, which cancels their packets.
    cancel: Arc<AtomicBool>,
    #[cfg(test)]
    pub(crate) open_on_stop: Option<Gate>,
}

impl Remote {
    /// Builds the renderer with `build` on a new render thread. Every session's renderer starts
    /// here, so the render thread's setup belongs to this one place.
    ///
    /// # Errors
    /// Fails when the renderer cannot be built or the thread cannot start.
    /// Main keeps the render host until the first frame or call carries it over, so a renderer
    /// that cannot be built leaves main with everything it had.
    pub(crate) fn spawn(
        build: impl FnOnce() -> Result<Renderer, ViewerError> + Send + 'static,
    ) -> Result<Self, ViewerError> {
        let thread = RenderThread::spawn(
            move || {
                Ok(RenderState {
                    renderer: build()?,
                    host: None,
                })
            },
            |state: &mut RenderState, job: Job| job(state),
        )?;
        Ok(Self {
            thread,
            lent: true,
            outstanding: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            open_on_stop: None,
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
        let cancel = Arc::clone(&self.cancel);
        #[cfg(feature = "test-support")]
        let observe = entry_observation::observing();
        let job: Job = Box::new(move |state: &mut RenderState| {
            #[cfg(feature = "test-support")]
            let (frame, observation) = if observe {
                let mut frame = None;
                let observation = entry_observation::observe(|| {
                    frame = Some(draw_frame_done(state, returning, packet, cancel, clock));
                });
                let frame = frame.expect("the observed frame ran");
                (frame, Some(observation))
            } else {
                (
                    draw_frame_done(state, returning, packet, cancel, clock),
                    None,
                )
            };
            #[cfg(not(feature = "test-support"))]
            let frame = draw_frame_done(state, returning, packet, cancel, clock);
            #[cfg(feature = "test-support")]
            let frame = FrameDone {
                drawn: frame.drawn,
                facts: frame.facts,
                returns: frame.returns,
                observation,
            };
            Box::new(frame) as Done
        });
        self.send(job)
    }

    /// What the thread finished since the last call, in order, without waiting.
    ///
    /// # Errors
    /// Fails once the thread has panicked.
    pub(crate) fn finished(&mut self) -> Result<Vec<Finished>, ViewerError> {
        let results = self.thread.results()?;
        self.outstanding -= results.len();
        let frames = results.into_iter().map(finished).collect::<Vec<_>>();
        #[cfg(feature = "test-support")]
        let frames = absorb_finished(frames);
        Ok(frames)
    }

    /// Whether frames or collections are on their way back.
    pub(crate) fn busy(&self) -> bool {
        self.outstanding != 0
    }

    /// Whether another frame may be sent now: one is being drawn and at most one waits behind it.
    pub(crate) fn has_room(&self) -> bool {
        self.outstanding < 2
    }

    /// Whether main holds the host.
    pub(crate) fn is_lent(&self) -> bool {
        self.lent
    }

    /// Collects finished GPU work on the thread without waiting for it. The host must be on the
    /// thread.
    ///
    /// # Errors
    /// Fails when the thread has panicked or ended.
    pub(crate) fn collect(&mut self, packet: StagePacket) -> Result<(), ViewerError> {
        debug_assert!(!self.lent, "collect runs with the host on the thread");
        #[cfg(feature = "test-support")]
        let observe = entry_observation::observing();
        self.send(Box::new(move |state: &mut RenderState| {
            #[cfg(feature = "test-support")]
            let (collected, observation) = if observe {
                let mut collected = None;
                let observation = entry_observation::observe(|| {
                    collected = Some(collect_done(state, packet));
                });
                let collected = collected.expect("the observed collection ran");
                (collected, Some(observation))
            } else {
                (collect_done(state, packet), None)
            };
            #[cfg(not(feature = "test-support"))]
            let collected = collect_done(state, packet);
            #[cfg(feature = "test-support")]
            let collected = Collected {
                pending: collected.pending,
                returns: collected.returns,
                observation,
            };
            Box::new(collected) as Done
        }))
    }

    /// Borrows the host back after every frame sent so far. Returns those frames for main to
    /// finish. The host goes back with the next frame.
    ///
    /// # Errors
    /// Fails when the thread has panicked.
    /// Drops the frames still queued undrawn and borrows the host back once the frame being
    /// drawn is done, for shutdown.
    ///
    /// # Errors
    /// Fails when the thread has panicked.
    pub(crate) fn stop(&mut self, home: &mut RenderHost) -> Result<Vec<Finished>, ViewerError> {
        self.cancel.store(true, Ordering::SeqCst);
        #[cfg(test)]
        if let Some(gate) = self.open_on_stop.take() {
            gate.open();
        }
        self.lend(home)
    }

    pub(crate) fn lend(&mut self, home: &mut RenderHost) -> Result<Vec<Finished>, ViewerError> {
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
    ) -> Result<(Vec<Finished>, T), ViewerError> {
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
    ) -> Result<(Vec<Finished>, (T, RenderReturns)), ViewerError> {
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
    pub(crate) fn shutdown(&mut self) -> Result<Vec<Finished>, ViewerError> {
        let frames = self.settle()?;
        self.thread.shutdown()?;
        Ok(frames)
    }

    /// Waits for every frame sent so far and returns them.
    ///
    /// # Errors
    /// Fails when the thread has panicked.
    pub(crate) fn settle(&mut self) -> Result<Vec<Finished>, ViewerError> {
        self.thread.drain()?;
        self.finished()
    }

    /// A drain that waits for every packet sent before the call, for a caller off the render
    /// thread, such as a synchronous flush. It does not take the results main still collects.
    pub(crate) fn drain_handle(&self) -> crate::RenderDrain {
        self.thread.drain_handle()
    }

    fn call_on_state<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut RenderState) -> T + Send + 'static,
    ) -> Result<(Vec<Finished>, T), ViewerError> {
        #[cfg(feature = "test-support")]
        let observe = entry_observation::observing();
        self.send(Box::new(move |state: &mut RenderState| {
            #[cfg(feature = "test-support")]
            let value = if observe {
                let mut value = None;
                let observation = entry_observation::observe(|| {
                    value = Some(work(state));
                });
                CallValue {
                    value: value.expect("the observed call ran"),
                    observation: Some(observation),
                }
            } else {
                CallValue {
                    value: work(state),
                    observation: None,
                }
            };
            #[cfg(not(feature = "test-support"))]
            let value = CallValue { value: work(state) };
            // The caller downcasts to exactly this type, in every build.
            let value: CallValue<T> = value;
            Box::new(value) as Done
        }))?;
        self.thread.drain()?;
        let mut results = self.thread.results()?;
        self.outstanding -= results.len();
        let value = results
            .pop()
            .and_then(|done| done.downcast::<CallValue<T>>().ok())
            .expect("the call's result comes last");
        let frames = results.into_iter().map(finished).collect::<Vec<_>>();
        #[cfg(feature = "test-support")]
        let frames = absorb_finished(frames);
        #[cfg(feature = "test-support")]
        absorb(value.observation);
        Ok((frames, value.value))
    }

    /// One job may run and one wait; a further one waits for room.
    fn send(&mut self, job: Job) -> Result<(), ViewerError> {
        match self.thread.send(job)? {
            Queued::Sent => {}
            Queued::Full(job) => self.thread.send_waiting(job)?,
        }
        self.outstanding += 1;
        Ok(())
    }
}

fn finished(done: Done) -> Finished {
    match done.downcast::<FrameDone>() {
        Ok(frame) => Finished::Frame(frame),
        Err(done) => Finished::Collected(
            done.downcast::<Collected>()
                .expect("unawaited results are frames or collections"),
        ),
    }
}

/// What one frame records on the render thread, before its returns leave with it.
fn draw_frame_done(
    state: &mut RenderState,
    returning: Option<RenderHost>,
    packet: StagePacket,
    cancel: Arc<AtomicBool>,
    clock: crate::RenderClock,
) -> FrameDone {
    if let Some(host) = returning {
        state.host = Some(host);
    }
    let host = state
        .host
        .as_mut()
        .expect("the render thread holds the host");
    let drawn = if cancel.load(Ordering::SeqCst) {
        packet.cancel(host);
        Ok(None)
    } else {
        packet.apply(host);
        state.renderer.set_clock(clock);
        state.renderer.render_frame(host)
    };
    let facts = FrameFacts::of(&mut state.renderer, &drawn);
    let returns = host.take_returns();
    // Report this thread's encode counts before the frame's spans leave, so the row travels
    // with them and main's next merge carries it into the update that is then current.
    crate::cpu_profile::CpuProfile::encode_counters();
    FrameDone {
        drawn,
        facts,
        returns,
        #[cfg(feature = "test-support")]
        observation: None,
    }
}

/// What one collection records on the render thread.
fn collect_done(state: &mut RenderState, packet: StagePacket) -> Collected {
    let host = state
        .host
        .as_mut()
        .expect("the render thread holds the host");
    packet.apply(host);
    let pending = state
        .renderer
        .poll()
        .and_then(|()| state.renderer.collect_render_host(host));
    Collected {
        pending,
        returns: host.take_returns(),
        #[cfg(feature = "test-support")]
        observation: None,
    }
}

/// The value a `call_on_state` job hands back, with what it recorded on the render thread.
struct CallValue<T> {
    value: T,
    #[cfg(feature = "test-support")]
    observation: Option<Observation>,
}

/// Absorbs the observations of finished frames and collections in the order they were sent.
#[cfg(feature = "test-support")]
fn absorb_finished(mut frames: Vec<Finished>) -> Vec<Finished> {
    for frame in &mut frames {
        match frame {
            Finished::Frame(frame) => absorb(std::mem::take(&mut frame.observation)),
            Finished::Collected(collected) => absorb(std::mem::take(&mut collected.observation)),
        }
    }
    frames
}
