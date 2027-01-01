//! Per-thread CPU time spent in scene encoding steps.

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

/// Sets whether this thread measures encode steps.
pub fn set_enabled(enabled: bool) {
    let _ = enabled;
}

/// Returns and resets this thread's encode timings.
pub fn take() -> EncodeTimes {
    EncodeTimes::default()
}

/// Adds one measured step when dropped.
pub struct Guard;

/// Starts measuring one step on this thread.
pub fn measure(_step: Step) -> Guard {
    Guard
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
        let times = take();
        assert_eq!(times, EncodeTimes::default());
        assert_eq!(times.pass_begin + times.pass_draws + times.pass_end, 0);
    }
}
