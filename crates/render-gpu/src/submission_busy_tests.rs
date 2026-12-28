use super::submission::*;
use std::sync::mpsc;

const FILE: &str = "submission_busy_tests.rs";

fn context() -> (wgpu::Device, SubmissionAuthority) {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    (gpu.device, SubmissionAuthority::new(gpu.queue))
}

/// The refusal `result` carries. Frames and guards have no `Debug`, so `unwrap_err` cannot be used.
fn refusal<T>(result: Result<T, SubmitError>) -> Refusal {
    match result {
        Err(SubmitError::Busy(refusal)) => *refusal,
        Err(error) => panic!("expected a busy refusal, got: {error}"),
        Ok(_) => panic!("expected a busy refusal, but the call was admitted"),
    }
}

fn held(refusal: &Refusal) -> HoldKind {
    match refusal.holder() {
        Holder::Held { kind, location, .. } => {
            assert!(location.file().ends_with(FILE), "{refusal}");
            *kind
        }
        Holder::InFlight { .. } => panic!("expected a hold: {refusal}"),
    }
}

/// What `begin` reports on this thread while a thread called `frame-holder` records a frame.
fn refused_by_another_thread() -> Refusal {
    let (device, authority) = context();
    let (ready, is_ready) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let worker = {
        let (device, authority) = (device.clone(), authority.clone());
        std::thread::Builder::new()
            .name("frame-holder".into())
            .spawn(move || {
                let frame = authority.begin(&device).unwrap();
                ready.send(()).unwrap();
                released.recv().unwrap();
                drop(frame);
            })
            .unwrap()
    };
    is_ready.recv().unwrap();
    let result = authority.begin(&device);
    release.send(()).unwrap();
    worker.join().unwrap();
    refusal(result)
}

fn this_thread() -> String {
    std::thread::current().name().unwrap().to_owned()
}

fn capture_prefix(
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
) -> capture::PreparedPrefix<()> {
    authority
        .begin_capture(
            device,
            capture::CaptureWrites::new([], [], []).unwrap(),
            (),
            |_, _, ()| Ok::<_, ()>(()),
        )
        .unwrap()
}

#[test]
fn a_refused_begin_names_both_calls_and_both_threads() {
    let refusal = refused_by_another_thread();
    assert_eq!(refusal.call(), "begin");
    assert!(refusal.location().file().ends_with(FILE));
    assert_eq!(refusal.thread(), this_thread());
    let Holder::Held {
        kind,
        location,
        thread,
    } = refusal.holder()
    else {
        panic!("expected a hold: {refusal}");
    };
    assert_eq!(*kind, HoldKind::Frame);
    assert_eq!(thread, "frame-holder");
    assert!(location.file().ends_with(FILE));
    assert_ne!(location.line(), refusal.location().line());
}

#[test]
fn the_message_shows_both_locations_and_both_threads() {
    let refusal = refused_by_another_thread();
    let message = SubmitError::Busy(Box::new(refusal.clone())).to_string();
    let Holder::Held { location, .. } = refusal.holder() else {
        panic!("expected a hold: {refusal}");
    };
    for part in [
        "refused begin".to_owned(),
        refusal.location().to_string(),
        this_thread(),
        "an unsubmitted frame".to_owned(),
        location.to_string(),
        "frame-holder".to_owned(),
    ] {
        assert!(
            message.contains(&part),
            "{part:?} is missing from {message:?}"
        );
    }
}

#[test]
fn guards_are_named_by_kind_to_every_refused_call() {
    let (device, authority) = context();
    let check = |guard: ConfigurationGuard, kind| {
        let prepared = authority.prepare(&device, |_, _| Ok::<_, SubmitError>(()));
        let prepared = refusal(prepared.map_err(PrepareError::into_error));
        let submitted = refusal(authority.submit_commands([]));
        let released = refusal(authority.with_release(|_| ()));
        for (refusal, call) in [
            (prepared, "begin"),
            (submitted, "submit_commands"),
            (released, "with_release"),
        ] {
            assert_eq!(refusal.call(), call);
            assert!(refusal.location().file().ends_with(FILE), "{refusal}");
            assert_eq!(held(&refusal), kind);
        }
        drop(guard);
    };
    check(authority.try_replacement().unwrap(), HoldKind::Replacement);
    check(
        authority.try_configuration().unwrap(),
        HoldKind::Configuration,
    );
}

#[test]
fn a_configuration_refused_by_queued_work_reports_the_count() {
    let (_device, authority) = context();
    let release = authority.hold_lane();
    let queued = authority.submit_commands([]).unwrap();
    let refusal = refusal(authority.try_configuration());
    assert_eq!(refusal.call(), "try_configuration");
    assert_eq!(refusal.holder(), &Holder::InFlight { count: 1 });
    release.send(()).unwrap();
    queued.index().unwrap();
}

#[test]
fn a_capture_prefix_is_reported_as_a_capture() {
    let (device, authority) = context();
    let prefix = capture_prefix(&device, &authority);
    assert_eq!(held(&refusal(authority.begin(&device))), HoldKind::Capture);
    drop(prefix);
}

#[test]
fn frame_cancel_submit_and_guard_drop_release_the_hold() {
    let (device, authority) = context();
    drop(authority.begin(&device).unwrap());
    drop(authority.try_replacement().unwrap());
    drop(authority.try_configuration().unwrap());
    let frame = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
    frame.cancel();
    let frame = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
    frame.submit().unwrap().index().unwrap();
    assert!(authority.begin(&device).is_ok());
}

#[test]
fn a_dropped_or_retired_capture_releases_the_hold() {
    let (device, authority) = context();
    drop(capture_prefix(&device, &authority));
    assert!(authority.begin(&device).is_ok());
    drop(capture_prefix(&device, &authority).submit().unwrap());
    authority.drain_captures(&device).unwrap();
    assert!(authority.begin(&device).is_ok());
}
