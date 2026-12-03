use super::publish;
use std::option::Option;

type Prepared = Result<u32, &'static str>;

const PRE: u32 = 11;
const TERMINAL: u32 = 19;
const FRAME: u32 = 31;

fn run(
    prepared: Prepared,
    pre: Option<u32>,
    terminal: Option<u32>,
) -> (Prepared, Option<(u32, Option<u32>)>) {
    let mut evidence = None;
    let result = publish(prepared, pre, terminal, &mut evidence);
    (result, evidence)
}

#[test]
fn checked_success_returns_the_original_frame_and_both_original_copies() {
    assert_eq!(
        run(Ok(FRAME), Some(PRE), Some(TERMINAL)),
        (Ok(FRAME), Some((PRE, Some(TERMINAL))))
    );
}

#[test]
fn checked_success_with_only_pre_publishes_neither_copy() {
    assert_eq!(run(Ok(FRAME), Some(PRE), None), (Err("missing pair"), None));
}

#[test]
fn checked_success_with_only_terminal_publishes_neither_copy() {
    assert_eq!(
        run(Ok(FRAME), None, Some(TERMINAL)),
        (Err("missing pair"), None)
    );
}

#[test]
fn staging_shared_between_pre_and_terminal_cannot_qualify() {
    assert_eq!(
        run(Ok(FRAME), Some(PRE), Some(PRE)),
        (Err("missing pair"), None)
    );
}

#[test]
fn original_present_error_precedes_missing_evidence() {
    let err = Err("original presentation error");
    assert_eq!(run(err, None, None), (err, None));
}

#[test]
fn original_capture_error_after_pre_precedes_missing_terminal_evidence() {
    let err = Err("original capture error");
    assert_eq!(run(err, Some(PRE), None), (err, None));
}

#[test]
fn checked_native_finish_error_discards_both_copies() {
    let err = Err("native checked finish error");
    assert_eq!(run(err, Some(PRE), Some(TERMINAL)), (err, None));
}

#[test]
fn checked_deadline_error_discards_both_copies() {
    let err = Err("checked finish deadline error");
    assert_eq!(run(err, Some(PRE), Some(TERMINAL)), (err, None));
}
