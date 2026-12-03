use std::cell::Cell;
use std::future::{poll_fn, ready};
use std::task::Poll;

use super::*;

fn failure(result: Result<(), ViewerError>, label: &str) {
    let error = result.expect_err(label).to_string();
    assert!(error.contains(label), "{error}");
}

#[test]
fn refuses_any_captured_error() {
    for lane in 0..3 {
        let futures = std::array::from_fn(|i| ready((lane == i).then_some("scope fault")));
        failure(resolve(futures, || false, || Ok(())), "scope fault");
    }
}

#[test]
fn refuses_expired_entry_without_touching_futures_or_driver() {
    let futures = std::array::from_fn(|_| {
        poll_fn(|_| -> Poll<Option<&str>> { panic!("polled after deadline") })
    });
    failure(
        resolve(futures, || true, || panic!("driver polled after deadline")),
        "deadline",
    );
}

#[test]
fn ready_result_at_deadline_is_rejected() {
    let expired = Cell::new(false);
    let futures = std::array::from_fn(|_| {
        poll_fn(|_| {
            expired.set(true);
            Poll::Ready(None::<&str>)
        })
    });
    failure(resolve(futures, || expired.get(), || Ok(())), "deadline");
}

#[test]
fn refuses_driver_failure_when_scope_is_pending() {
    let futures = std::array::from_fn(|_| poll_fn(|_| Poll::Pending::<Option<&str>>));
    failure(
        resolve(
            futures,
            || false,
            || Err(ViewerError::Gpu("poll fault".into())),
        ),
        "poll fault",
    );
}

#[test]
fn refuses_ready_after_driver_crosses_deadline() {
    let expired = Cell::new(false);
    let futures = std::array::from_fn(|_| {
        poll_fn(|_| {
            assert!(
                !expired.get(),
                "future polled after timed-out driver returned"
            );
            Poll::Pending::<Option<&str>>
        })
    });
    failure(
        resolve(
            futures,
            || expired.get(),
            || {
                expired.set(true);
                Ok(())
            },
        ),
        "deadline",
    );
}

#[test]
fn waits_only_until_remaining_scopes_are_ready() {
    let polls = Cell::new(0);
    let futures = std::array::from_fn(|index| {
        let polls = &polls;
        let consumed = Cell::new(false);
        poll_fn(move |_| {
            assert!(!consumed.get(), "future polled again after readiness");
            if index <= polls.get() {
                consumed.set(true);
                Poll::Ready(None::<&str>)
            } else {
                Poll::Pending
            }
        })
    });
    resolve(
        futures,
        || false,
        || {
            polls.set(polls.get() + 1);
            assert!(polls.get() <= 2);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(polls.get(), 2);
}

#[derive(Debug)]
struct Payload<'a>(&'a Cell<u8>);

impl Drop for Payload<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn scope_failure_cancels_the_owned_success() {
    let drops = Cell::new(0);
    let err = accept(
        Ok(Payload(&drops)),
        Err(ViewerError::Gpu("scope fault".into())),
    )
    .expect_err("failed scope must drop the native success");
    assert!(err.to_string().contains("scope fault"));
    assert_eq!(drops.get(), 1);
}

#[test]
fn preserves_original_error_and_returns_same_success_once() {
    failure(
        accept(
            Err(ViewerError::Gpu("encode fault".into())),
            Err(ViewerError::Gpu("scope fault".into())),
        ),
        "encode fault",
    );
    let drops = Cell::new(0);
    let payload = accept(Ok(Payload(&drops)), Ok(())).unwrap();
    assert!(std::ptr::eq(payload.0, &raw const drops));
    assert_eq!(drops.get(), 0);
    drop(payload);
    assert_eq!(drops.get(), 1);
}
