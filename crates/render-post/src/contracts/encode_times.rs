//! Per-thread CPU time spent in scene encoding steps.

use std::time::Instant;

/// Nanosecond totals since the previous call to [`take`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EncodeTimes {
    pub inputs: u128,
    pub admit: u128,
    pub prepare: u128,
    pub record: u128,
    pub finish: u128,
    pub pass_begin: u128,
    pub pass_draws: u128,
    pub pass_end: u128,
}

/// One measured part of scene encoding.
#[derive(Clone, Copy)]
pub enum Step {
    Inputs,
    Admit,
    Prepare,
    Record,
    Finish,
    PassBegin,
    PassDraws,
    PassEnd,
}

#[derive(Clone, Copy, Default)]
struct State {
    enabled: bool,
    recording: usize,
    generation: u64,
    times: EncodeTimes,
}

thread_local! {
    static STATE: std::cell::Cell<State> = const { std::cell::Cell::new(State {
        enabled: false,
        recording: 0,
        generation: 0,
        times: EncodeTimes {
            inputs: 0,
            admit: 0,
            prepare: 0,
            record: 0,
            finish: 0,
            pass_begin: 0,
            pass_draws: 0,
            pass_end: 0,
        },
    }) };
}

/// Sets whether this thread measures encode steps.
pub fn set_enabled(enabled: bool) {
    STATE.with(|state| {
        let mut current = state.get();
        if enabled {
            current.times = EncodeTimes::default();
            current.recording = 0;
            current.generation = current.generation.wrapping_add(1);
        } else if current.enabled {
            current.recording = 0;
            current.generation = current.generation.wrapping_add(1);
        }
        current.enabled = enabled;
        state.set(current);
    });
}

/// Returns and resets this thread's encode timings.
pub fn take() -> EncodeTimes {
    STATE.with(|state| {
        let mut current = state.get();
        let times = current.times;
        current.times = EncodeTimes::default();
        current.recording = 0;
        current.generation = current.generation.wrapping_add(1);
        state.set(current);
        times
    })
}

/// Adds one measured step when dropped.
pub struct Guard {
    step: Step,
    start: Option<Instant>,
    generation: u64,
    recording: bool,
}

/// Starts measuring one step on this thread.
pub fn measure(step: Step) -> Guard {
    let (start, generation, recording) = STATE.with(|state| {
        let mut current = state.get();
        if !current.enabled || (is_pass(step) && current.recording == 0) {
            return (None, current.generation, false);
        }
        let recording = matches!(step, Step::Record);
        if recording {
            current.recording += 1;
            state.set(current);
        }
        (Some(Instant::now()), current.generation, recording)
    });
    Guard {
        step,
        start,
        generation,
        recording,
    }
}

fn is_pass(step: Step) -> bool {
    matches!(step, Step::PassBegin | Step::PassDraws | Step::PassEnd)
}

impl Drop for Guard {
    fn drop(&mut self) {
        let Some(start) = self.start else {
            return;
        };
        let elapsed = start.elapsed().as_nanos();
        STATE.with(|state| {
            let mut current = state.get();
            if current.generation != self.generation {
                return;
            }
            let total = match self.step {
                Step::Inputs => &mut current.times.inputs,
                Step::Admit => &mut current.times.admit,
                Step::Prepare => &mut current.times.prepare,
                Step::Record => &mut current.times.record,
                Step::Finish => &mut current.times.finish,
                Step::PassBegin => &mut current.times.pass_begin,
                Step::PassDraws => &mut current.times.pass_draws,
                Step::PassEnd => &mut current.times.pass_end,
            };
            *total = total.saturating_add(elapsed);
            if self.recording {
                current.recording = current.recording.saturating_sub(1);
            }
            state.set(current);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn timed_step(step: Step) {
        let guard = measure(step);
        let start = Instant::now();
        while start.elapsed().is_zero() {
            std::hint::spin_loop();
        }
        drop(guard);
    }

    #[test]
    fn enabled_step_records_and_take_resets() {
        set_enabled(true);
        timed_step(Step::Inputs);
        let first = take();
        assert!(first.inputs > 0);
        assert_eq!(take(), EncodeTimes::default());
        set_enabled(false);
    }

    #[test]
    fn enabling_again_clears_previous_totals() {
        set_enabled(true);
        drop(measure(Step::Inputs));
        set_enabled(true);
        assert_eq!(take(), EncodeTimes::default());
        set_enabled(false);
    }

    #[test]
    fn pass_step_without_record_is_zero_while_enabled() {
        set_enabled(true);
        drop(measure(Step::PassBegin));
        let times = take();
        assert_eq!(times.pass_begin + times.pass_draws + times.pass_end, 0);
        set_enabled(false);
    }

    #[test]
    fn disabled_steps_and_passes_outside_record_are_zero() {
        set_enabled(false);
        drop(measure(Step::Inputs));
        drop(measure(Step::PassBegin));
        assert_eq!(take(), EncodeTimes::default());
    }
}
