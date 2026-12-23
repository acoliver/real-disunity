use super::{Fault, one_frame};
use std::cell::RefCell;

struct Probe {
    before: (u64, u64),
    after: (u64, u64),
    route: Result<bool, &'static str>,
    closed: bool,
    ticket: Result<u32, &'static str>,
    trace: RefCell<Vec<&'static str>>,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            before: (7, 7),
            after: (8, 8),
            route: Ok(true),
            closed: false,
            ticket: Ok(19),
            trace: RefCell::default(),
        }
    }
}

fn run(probe: &mut Probe, expected: u64) -> Result<u32, Fault<&'static str>> {
    one_frame(
        probe,
        expected,
        |p| {
            p.trace.borrow_mut().push("cursor");
            p.before
        },
        |p| {
            p.trace.borrow_mut().push("frame");
            p.before = p.after;
            p.route.map(|submitted| (submitted, p.closed))
        },
        |p| {
            p.trace.borrow_mut().push("pending");
            p.ticket
        },
    )
}

#[test]
fn returns_original_pending_after_one_ordinary_frame() {
    let mut p = Probe::default();
    assert_eq!(run(&mut p, 7), Ok(19));
    assert_eq!(
        p.trace.into_inner(),
        ["cursor", "frame", "cursor", "pending"]
    );
}

#[test]
fn rejects_either_wrong_preincrement_cursor_without_redrawing() {
    for before in [(6, 7), (7, 6), (9, 9)] {
        let mut p = Probe {
            before,
            ..Probe::default()
        };
        assert_eq!(run(&mut p, 7), Err(Fault::WrongStart));
        assert_eq!(p.trace.into_inner(), ["cursor"]);
    }
}

#[test]
fn rejects_overflow_before_redrawing() {
    let mut p = Probe {
        before: (u64::MAX, u64::MAX),
        ..Probe::default()
    };
    assert_eq!(run(&mut p, u64::MAX), Err(Fault::Overflow));
    assert!(p.trace.into_inner().is_empty());
}

#[test]
fn rejects_recipe_or_busy_false_without_inspecting_pending() {
    let mut p = Probe {
        route: Ok(false),
        ..Probe::default()
    };
    assert_eq!(run(&mut p, 7), Err(Fault::NoOrdinaryFrame));
    assert_eq!(p.trace.into_inner(), ["cursor", "frame"]);
}

#[test]
fn rejects_closed_success_without_inspecting_pending() {
    let mut p = Probe {
        closed: true,
        ..Probe::default()
    };
    assert_eq!(run(&mut p, 7), Err(Fault::Closed));
    assert_eq!(p.trace.into_inner(), ["cursor", "frame"]);
}

#[test]
fn rejects_missing_or_multiple_increments_before_pending() {
    for after in [(7, 8), (8, 7), (9, 8), (8, 9), (9, 9)] {
        let mut p = Probe {
            after,
            ..Probe::default()
        };
        assert_eq!(run(&mut p, 7), Err(Fault::WrongEnd));
        assert_eq!(p.trace.into_inner(), ["cursor", "frame", "cursor"]);
    }
}

#[test]
fn preserves_original_frame_and_pending_errors_without_retries() {
    let mut p = Probe {
        route: Err("render failed"),
        ..Probe::default()
    };
    assert_eq!(run(&mut p, 7), Err(Fault::Original("render failed")));
    assert_eq!(p.trace.into_inner(), ["cursor", "frame"]);
    let mut p = Probe {
        ticket: Err("row absent"),
        ..Probe::default()
    };
    assert_eq!(run(&mut p, 7), Err(Fault::Original("row absent")));
    assert_eq!(
        p.trace.into_inner(),
        ["cursor", "frame", "cursor", "pending"]
    );
}
