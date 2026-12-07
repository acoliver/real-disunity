//! Measures the native host's update boundaries without emitting inside advance.
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

use crate::{DisunityAdvance, DisunityHost, HostError, gpu_flush::symbol, native::DisunityResult};

thread_local! {
    static UPDATE: RefCell<Option<UpdateProfile>> = const { RefCell::new(None) };
    static DECODES: RefCell<Vec<(u64, Duration)>> = const { RefCell::new(Vec::new()) };
}

struct UpdateProfile {
    frame: u64,
    timings: Option<AdvanceTimings>,
}

#[derive(Clone, Copy)]
enum Phase {
    Scheduler,
    Dispatch,
    Check,
    Resume,
    RenderFrame,
}

#[derive(Default)]
struct Sample {
    calls: u64,
    wall: Duration,
}

struct AdvanceTimings {
    started: Option<Instant>,
    total: Duration,
    stages: [Sample; 5],
}

impl AdvanceTimings {
    fn current() -> Self {
        Self {
            started: UPDATE.with_borrow(|update| update.is_some().then(Instant::now)),
            total: Duration::ZERO,
            stages: Default::default(),
        }
    }

    fn run<T>(&mut self, phase: Phase, work: impl FnOnce() -> T) -> T {
        let Some(_) = self.started else { return work() };
        let started = Instant::now();
        let result = work();
        let stage = &mut self.stages[phase as usize];
        stage.wall += started.elapsed();
        stage.calls += 1;
        result
    }

    fn finish(mut self) {
        let Some(started) = self.started else { return };
        self.total = started.elapsed();
        UPDATE.with_borrow_mut(|update| {
            if let Some(update) = update {
                update.timings = Some(self);
            }
        });
    }

    fn emit(self, frame: u64) {
        let measured: Duration = self.stages.iter().map(|sample| sample.wall).sum();
        for (name, sample) in ["scheduler", "dispatch", "check", "resume", "render_frame"]
            .into_iter()
            .zip(self.stages)
        {
            eprintln!(
                "[advance-phase] f{frame} {name} calls={} ns={}",
                sample.calls,
                sample.wall.as_nanos()
            );
        }
        eprintln!(
            "[advance-phase] f{frame} total ns={} remainder_ns={}",
            self.total.as_nanos(),
            self.total.saturating_sub(measured).as_nanos()
        );
    }
}

pub(crate) fn record_decode(frame: u64, duration: Duration) {
    DECODES.with_borrow_mut(|rows| rows.push((frame, duration)));
}

impl DisunityHost {
    /// Starts on the host thread before that update's timed advance.
    pub fn begin_update_timings(&self, frame: u64) {
        UPDATE.with_borrow_mut(|update| {
            *update = Some(UpdateProfile {
                frame,
                timings: None,
            })
        });
        if let Some((begin, _)) = self.bridge.update_timings {
            unsafe { begin(frame) };
        }
    }

    /// Emits all buffered update timings after the update has returned.
    pub fn report_update_timings(&self) -> Result<(), HostError> {
        if let Some((_, end)) = self.bridge.update_timings {
            unsafe { end() };
        }
        if let Some(UpdateProfile {
            frame,
            timings: Some(timings),
        }) = UPDATE.with_borrow_mut(Option::take)
        {
            timings.emit(frame);
        }
        DECODES.with_borrow_mut(|rows| {
            for (frame, duration) in rows.drain(..) {
                eprintln!(
                    "[native-phase] f{frame} snapshot_decode ns={}",
                    duration.as_nanos()
                );
            }
        });
        let world = self.world.ok_or(HostError::NoWorld)?;
        let report: unsafe extern "C" fn(u64) -> DisunityResult =
            symbol(&self._library, b"disunity_profile_graphics_report\0")?;
        let result = unsafe { report(world) };
        if result.code == 0 {
            Ok(())
        } else {
            Err(self.native_error(result))
        }
    }
}

impl DisunityHost {
    /// Advances the native scheduler, releasing the ABI call before managed dispatch.
    pub fn advance(&mut self, numerator: u64, denominator: u64) -> Result<(), HostError> {
        self.advance_with_render_span(numerator, denominator, || ())
    }

    /// Advances the same scheduler, with a caller-owned span around the managed render callback.
    pub fn advance_with_render_span<T>(
        &mut self,
        numerator: u64,
        denominator: u64,
        render_span: impl FnOnce() -> T,
    ) -> Result<(), HostError> {
        let start = std::mem::take(&mut self.measure_dispatch).then(std::time::Instant::now);
        let world = self.world.ok_or(HostError::NoWorld)?;
        let mut profile = AdvanceTimings::current();
        let mut work = DisunityAdvance::default();
        let mut result = profile.run(Phase::Scheduler, || unsafe {
            (self.advance)(world, numerator, denominator, &mut work)
        });
        let mut failure = None;
        while result.code == 0 && work.kind == 1 {
            let code = profile.run(Phase::Dispatch, || unsafe {
                (self.bridge.dispatch)(work.script, work.message)
            });
            let message = if code == 0 {
                String::new()
            } else {
                self.bridge.failure()
            };
            if failure.is_none() && code != 0 {
                failure = Some(message.clone());
            }
            result = profile.run(Phase::Check, || unsafe {
                (self.callback_check)(world, work.ticket)
            });
            if result.code != 0 {
                break;
            }
            let length = u32::try_from(message.len()).map_err(|_| HostError::Abi(2))?;
            result = profile.run(Phase::Resume, || unsafe {
                (self.resume)(
                    world,
                    work.ticket,
                    u32::from(code != 0),
                    message.as_ptr(),
                    length,
                    &mut work,
                )
            });
        }
        if let Some(start) = start {
            self.first_dispatch = Some(start.elapsed());
        }
        if let Some(message) = failure {
            return Err(HostError::Managed(message));
        }
        if result.code != 0 {
            return Err(self.native_error(result));
        }
        let result = {
            let _span = render_span();
            profile.run(Phase::RenderFrame, || self.render_frame())
        };
        profile.finish();
        result
    }
}
