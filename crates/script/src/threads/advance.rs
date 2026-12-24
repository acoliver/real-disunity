//! Advancing the clocks and running the threads that come due.

use std::sync::atomic::Ordering;

use mlua::{MultiValue, Table, Thread, ThreadStatus, Value};

use super::ThreadFailure;
use super::state::{Waiting, id};
use crate::error::ScriptError;
use crate::original::GameScripts;

/// What a thread's yield asks for.
enum Request {
    /// Any yield that is not the scheduler's: run again at the next advance.
    Other,
    /// Sleep, or wait of the given kind, for a whole number of ms; negative for until woken.
    Wait(i64, Option<usize>),
}

impl GameScripts {
    /// The time of the default clock, in milliseconds.
    pub fn now(&self) -> Result<u64, ScriptError> {
        Ok(crate::error::lock(self.scheduler(), "scheduler")?.now())
    }

    /// The time of the clock called `name`, if the scheduler has one.
    pub fn clock_now(&self, name: &str) -> Result<Option<u64>, ScriptError> {
        let scheduler = crate::error::lock(self.scheduler(), "scheduler")?;
        Ok(scheduler
            .clock_index(name)
            .map(|index| scheduler.clocks[index].now))
    }

    /// Sets the time of the clock called `name`. Threads already waiting keep their wake times.
    pub fn set_clock(&self, name: &str, ms: u64) -> Result<(), ScriptError> {
        self.with_clock(name, |clock| clock.now = ms)
    }

    /// Whether the clock called `name` has a nonzero [`Self::clock_pause_mask`].
    /// A paused clock does not move in an advance, and its threads do not run.
    /// Clocks start unpaused.
    ///
    /// # Errors
    ///
    /// Returns [`ScriptError::Sandbox`] with `no clock named {name}` for an unknown clock.
    pub fn clock_paused(&self, name: &str) -> Result<bool, ScriptError> {
        self.clock_pause_mask(name).map(|mask| mask != 0)
    }

    /// The scheduler-owned pause mask of the clock called `name`. Clocks start with
    /// mask zero. Any nonzero mask pauses advancement and execution of that clock's threads.
    ///
    /// # Errors
    ///
    /// Returns [`ScriptError::Sandbox`] with `no clock named {name}` for an unknown clock.
    pub fn clock_pause_mask(&self, name: &str) -> Result<u32, ScriptError> {
        let scheduler = crate::error::lock(self.scheduler(), "scheduler")?;
        let index = scheduler
            .clock_index(name)
            .ok_or_else(|| ScriptError::Sandbox {
                message: format!("no clock named {name}"),
            })?;
        Ok(scheduler.clocks[index].pause_mask)
    }

    /// ORs `bits` into the named clock's pause mask and returns the new mask.
    /// Zero bits leave the current mask unchanged. Any nonzero mask pauses the clock.
    ///
    /// # Errors
    ///
    /// Returns [`ScriptError::Sandbox`] with `no clock named {name}` for an unknown clock.
    pub fn pause_clock(&self, name: &str, bits: u32) -> Result<u32, ScriptError> {
        self.with_clock(name, |clock| {
            clock.pause_mask |= bits;
            clock.pause_mask
        })
    }

    /// Clears `bits` from the named clock's pause mask and returns the new mask.
    /// Zero bits leave the current mask unchanged. The clock resumes when its mask is zero.
    ///
    /// # Errors
    ///
    /// Returns [`ScriptError::Sandbox`] with `no clock named {name}` for an unknown clock.
    pub fn resume_clock(&self, name: &str, bits: u32) -> Result<u32, ScriptError> {
        self.with_clock(name, |clock| {
            clock.pause_mask &= !bits;
            clock.pause_mask
        })
    }

    /// With `true`, ORs bit 1 into the clock's pause mask, exactly as
    /// [`Self::pause_clock`] with bits 1 does. With `false`, clears every pause bit.
    /// A nonzero mask stops the clock and its threads during advancement.
    ///
    /// # Errors
    ///
    /// Returns [`ScriptError::Sandbox`] with `no clock named {name}` for an unknown clock.
    pub fn set_clock_paused(&self, name: &str, paused: bool) -> Result<(), ScriptError> {
        self.with_clock(name, |clock| {
            if paused {
                clock.pause_mask |= 1;
            } else {
                clock.pause_mask = 0;
            }
        })
    }

    fn with_clock<R>(
        &self,
        name: &str,
        change: impl FnOnce(&mut super::state::ClockState) -> R,
    ) -> Result<R, ScriptError> {
        let mut scheduler = crate::error::lock(self.scheduler(), "scheduler")?;
        let index = scheduler
            .clock_index(name)
            .ok_or_else(|| ScriptError::Sandbox {
                message: format!("no clock named {name}"),
            })?;
        Ok(change(&mut scheduler.clocks[index]))
    }

    /// Threads waiting to run, including ones sleeping until woken.
    pub fn thread_count(&self) -> Result<usize, ScriptError> {
        Ok(crate::error::lock(self.scheduler(), "scheduler")?.queued())
    }

    /// Makes a thread in a wait due now and resumes it with `values`, as a native bound to the
    /// policy's `wake` does. Returns whether the thread was in a wait.
    pub fn wake_thread(&self, thread: &Thread, values: Vec<Value>) -> Result<bool, ScriptError> {
        let values = MultiValue::from_iter(values);
        let mut scheduler = crate::error::lock(self.scheduler(), "scheduler")?;
        Ok(scheduler.wake(thread, Some(values)))
    }

    /// Advances the clocks by `ms` and runs every thread due by then. Returns the threads that
    /// failed; the others keep running. A thread that interrupts the advance ends it there:
    /// the clocks stay at the time of that thread and the rest stay due.
    pub fn advance(&self, ms: u64) -> Result<Vec<ThreadFailure>, ScriptError> {
        self.advance_clocks(ms, None)
    }

    /// Advances only the named clock and runs only its due threads. Other clocks and their
    /// deferred threads stay untouched, even when overdue. Pause state is preserved; a paused
    /// clock does not advance. Wakeups keep the policy's ordering: wake time, then reschedule
    /// order or creation order for ties, just as in [`Self::advance`]. Interrupts end the step
    /// at the interrupting thread's time. An unknown clock or clock overflow is an error.
    pub fn advance_clock(&self, name: &str, ms: u64) -> Result<Vec<ThreadFailure>, ScriptError> {
        let index = crate::error::lock(self.scheduler(), "scheduler")?
            .clock_index(name)
            .ok_or_else(|| refused(&format!("no clock named {name}")))?;
        self.advance_clocks(ms, Some(index))
    }

    fn advance_clocks(
        &self,
        ms: u64,
        only: Option<usize>,
    ) -> Result<Vec<ThreadFailure>, ScriptError> {
        let start = {
            let mut scheduler = crate::error::lock(self.scheduler(), "scheduler")?;
            scheduler
                .begin_advance(ms, only)
                .ok_or_else(|| refused("the scheduler clock overflowed"))?
        };
        let mut failures = Vec::new();
        let mut elapsed = 0;
        loop {
            let due =
                crate::error::lock(self.scheduler(), "scheduler")?.next_due(&start, ms, elapsed);
            let Some((waiting, at)) = due else { break };
            elapsed = at;
            if let Some(failure) = self.resume(waiting)? {
                failures.push(failure);
            }
            if crate::error::lock(self.scheduler(), "scheduler")?.interrupted {
                return Ok(failures);
            }
        }
        crate::error::lock(self.scheduler(), "scheduler")?.set_elapsed(&start, ms);
        Ok(failures)
    }

    /// What a waiting thread is resumed with: its arguments, or for a wait that timed out the
    /// kind's timeout value. The kind's `on_resume` hook runs first.
    fn delivery(&self, waiting: &mut Waiting) -> mlua::Result<MultiValue> {
        let Some(kind) = waiting.wait else {
            return Ok(std::mem::take(&mut waiting.args));
        };
        let (timeout, hook) = {
            let scheduler =
                crate::error::lock(self.scheduler(), "scheduler").map_err(mlua::Error::external)?;
            let spec = &scheduler.waits[kind];
            (spec.timeout.clone(), spec.on_resume.clone())
        };
        if let Some(hook) = hook {
            hook.call::<()>(waiting.thread.clone())?;
        }
        if waiting.woken {
            return Ok(std::mem::take(&mut waiting.args));
        }
        Ok(MultiValue::from_iter([timeout.to_lua(self.lua())?]))
    }

    fn resume(&self, mut waiting: Waiting) -> Result<Option<ThreadFailure>, ScriptError> {
        let thread = waiting.thread.clone();
        let args = self.delivery(&mut waiting);
        crate::error::lock(self.scheduler(), "scheduler")?.begin_run(&waiting);
        self.instructions().store(0, Ordering::Relaxed);
        let (result, overrun) = match args {
            Ok(args) => self.budget().resume_scheduled(self.lua(), &thread, args),
            Err(error) => (Err(error), None),
        };
        let mut scheduler = crate::error::lock(self.scheduler(), "scheduler")?;
        scheduler.end_run();
        let killed = scheduler.killed_running;
        let ended = result.is_err()
            || overrun.is_some()
            || thread.status() != ThreadStatus::Resumable
            || killed;
        if ended {
            scheduler.origins.remove(&id(&thread));
        }
        if let Some(message) = overrun {
            return Ok(Some(ThreadFailure { message }));
        }
        let yielded = match result {
            Err(error) => {
                return Ok(Some(ThreadFailure {
                    message: error.to_string(),
                }));
            }
            Ok(_) if thread.status() != ThreadStatus::Resumable || killed => return Ok(None),
            Ok(values) => values,
        };
        waiting.woken = false;
        let message = match request(&yielded, self.sleep_token(), scheduler.waits.len()) {
            Request::Other => {
                scheduler.file_deferred(waiting);
                None
            }
            Request::Wait(ms, kind) => {
                waiting.wait = kind;
                scheduler.file_sleep(waiting, u64::try_from(ms).ok())
            }
        };
        Ok(message.map(|message| ThreadFailure { message }))
    }
}

/// Reads a yield: the token, a number of milliseconds, and for a wait the kind.
fn request(values: &MultiValue, token: &Table, kinds: usize) -> Request {
    let mut values = values.iter();
    let (Some(Value::Table(first)), Some(Value::Integer(ms))) = (values.next(), values.next())
    else {
        return Request::Other;
    };
    if first != token {
        return Request::Other;
    }
    match values.next() {
        None => Request::Wait(*ms, None),
        Some(Value::Integer(kind)) => match usize::try_from(*kind) {
            Ok(kind) if kind < kinds => Request::Wait(*ms, Some(kind)),
            _ => Request::Other,
        },
        Some(_) => Request::Other,
    }
}

fn refused(message: &str) -> ScriptError {
    ScriptError::Sandbox {
        message: message.into(),
    }
}
