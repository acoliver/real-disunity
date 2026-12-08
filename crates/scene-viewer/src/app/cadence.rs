use std::time::{Duration, Instant};
use winit::event_loop::ControlFlow;

pub(super) fn with_wakeup(flow: ControlFlow, deadline: Option<Instant>) -> ControlFlow {
    match (flow, deadline) {
        (ControlFlow::Wait, Some(deadline)) => ControlFlow::WaitUntil(deadline),
        (ControlFlow::WaitUntil(next), Some(deadline)) => {
            ControlFlow::WaitUntil(next.min(deadline))
        }
        _ => flow,
    }
}

/// How soon a frame waiting for a free frame slot is tried again. Completions are only seen when
/// the loop polls the device, so the loop wakes at this interval instead of sleeping until the
/// following completion deadline.
const RETRY: Duration = Duration::from_millis(1);

/// Returns whether a frame starts at `now`, and how long the loop may sleep after it is requested.
///
/// A frame starts whenever the renderer would admit it (`slot_free`); pacing comes from the
/// surface's present mode, a vsync mode pacing frames at the display and an uncapped mode leaving
/// them uncapped. A full flight is the one waiting state: the loop sleeps until the retry notices
/// the completion instead of polling every turn, so the event thread does not spin a core while
/// frames are in flight.
pub(super) fn schedule(
    now: Instant,
    active: bool,
    pending: bool,
    slot_free: bool,
) -> (bool, ControlFlow) {
    let completion = now + Duration::from_millis(16);
    if !active {
        return (
            false,
            if pending {
                ControlFlow::WaitUntil(completion)
            } else {
                ControlFlow::Wait
            },
        );
    }
    if slot_free {
        (true, ControlFlow::Poll)
    } else {
        (false, ControlFlow::WaitUntil(now + RETRY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_with_a_free_slot_starts_on_the_poll_and_a_full_flight_sleeps_one_retry() {
        let now = Instant::now();
        for pending in [false, true] {
            assert_eq!(
                schedule(now, true, pending, true),
                (true, ControlFlow::Poll)
            );
        }
        // A frame waiting for a slot sleeps one retry and wakes to notice the completion, so
        // the event thread does not spin while frames are in flight. When the slot frees the
        // frame starts on the same turn.
        assert_eq!(
            schedule(now, true, true, false),
            (false, ControlFlow::WaitUntil(now + RETRY))
        );
        assert_eq!(
            schedule(now, true, false, false),
            (false, ControlFlow::WaitUntil(now + RETRY))
        );
        let freed = now + 3 * RETRY;
        assert_eq!(
            schedule(freed, true, false, true),
            (true, ControlFlow::Poll)
        );
    }

    #[test]
    fn an_inactive_loop_pauses_until_a_timer_or_completion_wakes_it() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        assert_eq!(
            with_wakeup(ControlFlow::Wait, Some(now)),
            ControlFlow::WaitUntil(now)
        );
        assert_eq!(
            with_wakeup(ControlFlow::WaitUntil(later), Some(now)),
            ControlFlow::WaitUntil(now)
        );
        assert_eq!(
            with_wakeup(ControlFlow::WaitUntil(now), Some(later)),
            ControlFlow::WaitUntil(now)
        );
        assert_eq!(with_wakeup(ControlFlow::Poll, Some(now)), ControlFlow::Poll);
        assert_eq!(with_wakeup(ControlFlow::Wait, None), ControlFlow::Wait);
        let (_, paused) = schedule(now, false, false, true);
        assert_eq!(paused, ControlFlow::Wait);
    }

    #[test]
    fn an_inactive_loop_with_pending_completion_wakes_for_it() {
        let now = Instant::now();
        assert_eq!(
            schedule(now, false, true, true),
            (
                false,
                ControlFlow::WaitUntil(now + Duration::from_millis(16))
            )
        );
    }
}
