use super::submission::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

fn context() -> (wgpu::Device, wgpu::Queue) {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    (gpu.device, gpu.queue)
}

#[test]
fn frame_identity_excludes_cancelled_and_unrelated_preparations() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    let mut first = None;
    let prepared = authority
        .prepare(&device, |_, edits| {
            assert!(edits.same_frame(edits));
            first = Some(edits.clone());
            Ok::<_, ()>(())
        })
        .unwrap();
    prepared.cancel();
    let first = first.unwrap();
    assert!(!first.same_frame(&first));
    let next = authority
        .prepare(&device, |_, edits| {
            assert!(!first.same_frame(edits));
            Ok::<_, ()>(())
        })
        .unwrap();
    drop(next);
}

#[test]
fn frame_identity_spans_only_the_owned_live_capture() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    let mut first = None;
    let prefix = authority
        .begin_capture(
            &device,
            capture::CaptureWrites::new([], [], []).unwrap(),
            (),
            |_, edits, ()| {
                first = Some(edits.clone());
                Ok::<_, ()>(())
            },
        )
        .unwrap();
    let continuation = prefix.submit().unwrap();
    let first = first.unwrap();
    let suffix = continuation
        .resume(
            &device,
            |_, _| Ok::<_, ()>(()),
            |_, edits, (), ()| {
                assert!(!first.same_transaction(edits));
                assert!(first.same_frame(edits));
                Ok::<_, ()>(())
            },
        )
        .unwrap();
    suffix
        .submit()
        .unwrap()
        .finish(&device, |_, _| Ok::<_, ()>(()))
        .unwrap();
    authority.drain_captures(&device).unwrap();
    assert!(!first.same_frame(&first));
}

#[test]
fn failure_cancel_busy_and_next_frame_publication() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue.clone());
    let resident = Arc::new(Mutex::new(0));
    let failed = authority.prepare(&device, |_, edits| {
        let resident = resident.clone();
        edits.stage(move || *resident.lock().unwrap() = 1);
        Err::<(), _>("failed")
    });
    assert!(matches!(failed, Err(PrepareError::Preparation("failed"))));
    assert_eq!(*resident.lock().unwrap(), 0);
    let prepared = authority
        .prepare(&device, |_, edits| {
            let resident = resident.clone();
            edits.stage(move || *resident.lock().unwrap() = 2);
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(*resident.lock().unwrap(), 0);
    assert!(matches!(
        authority.prepare(&device, |_, _| Ok::<_, ()>(())),
        Err(PrepareError::Busy(_))
    ));
    assert!(matches!(
        authority.clone().prepare(&device, |_, _| Ok::<_, ()>(())),
        Err(PrepareError::Busy(_))
    ));
    prepared.cancel();
    assert_eq!(*resident.lock().unwrap(), 0);
    let prepared = authority
        .prepare(&device, |_, edits| {
            let resident = resident.clone();
            edits.stage(move || *resident.lock().unwrap() += 3);
            Ok::<_, ()>(())
        })
        .unwrap();
    let submission = prepared.submit().unwrap();
    assert_eq!(*resident.lock().unwrap(), 3);
    let next = authority
        .prepare(&device, |_, _| {
            assert_eq!(*resident.lock().unwrap(), 3);
            Ok::<_, ()>(())
        })
        .unwrap();
    drop(next);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    assert_eq!(*resident.lock().unwrap(), 3);
}

#[test]
fn dropped_transaction_discards_publications() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue.clone());
    let resident = Arc::new(Mutex::new(false));
    let prepared = authority
        .prepare(&device, |_, edits| {
            let resident = resident.clone();
            edits.stage(move || *resident.lock().unwrap() = true);
            Ok::<_, ()>(())
        })
        .unwrap();
    drop(prepared);
    assert!(!*resident.lock().unwrap());
    assert!(authority.prepare(&device, |_, _| Ok::<_, ()>(())).is_ok());
}

#[test]
fn production_submission_sites_are_confined_to_authority() {
    fn visit(path: &std::path::Path) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().unwrap() != "tests" {
                    visit(&path);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let name = path.file_name().unwrap().to_str().unwrap();
                if name.contains("test")
                    || name.contains("regression")
                    || name == "submission.rs"
                    || name == "lane.rs"
                    || name == "concurrency.rs"
                    || matches!(
                        name,
                        "numerical.rs" | "regressions.rs" | "msaa.rs" | "contracts.rs"
                    )
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let production = text.split("#[cfg(test)]\nmod tests").next().unwrap();
                assert!(
                    !production.contains("queue.submit(")
                        && !production.contains("queue().submit("),
                    "direct submission in {}",
                    path.display()
                );
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    visit(&root);
}

#[test]
fn device_loss_stops_admission_without_retry_or_publication() {
    let (device, queue) = crate::test_support::fresh_device();
    let authority = SubmissionAuthority::new(queue);
    let published = Arc::new(Mutex::new(false));
    let frame = authority
        .prepare(&device, |_, edits| {
            let published = published.clone();
            edits.stage(move || *published.lock().unwrap() = true);
            Ok::<_, ()>(())
        })
        .unwrap();
    authority.report_device_loss("injected".into());
    assert!(matches!(frame.submit(), Err(SubmitError::DeviceLost(_))));
    assert!(!*published.lock().unwrap());
    assert!(matches!(
        authority.prepare(&device, |_, _| Ok::<_, ()>(())),
        Err(PrepareError::DeviceLost(_))
    ));
}

#[test]
fn all_convenience_paths_enter_preparation() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for file in [
        "render-scene/src/offscreen.rs",
        "render-scene/src/shadows.rs",
        "render-scene/src/draw/retained.rs",
        "render-post/src/readback.rs",
    ] {
        let source = std::fs::read_to_string(root.join(file)).unwrap();
        assert!(
            source.contains(".prepare("),
            "convenience path bypasses preparation: {file}"
        );
        assert!(
            source.contains(".submit()?"),
            "convenience path bypasses submission: {file}"
        );
    }
}

#[test]
fn preparation_and_publication_unwinds_release_exclusion() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _ = authority.prepare(&device, |_, edits| -> Result<(), ()> {
                edits.stage(|| panic!("must be discarded"));
                panic!("recording failure");
            });
        }))
        .is_err()
    );
    assert!(Publications::current().is_none());
    let frame = authority
        .prepare(&device, |_, edits| {
            edits.stage(|| panic!("caller publication failure"));
            Ok::<_, ()>(())
        })
        .unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| frame.submit())).is_err());
    authority
        .prepare(&device, |_, _| Ok::<_, ()>(()))
        .unwrap()
        .cancel();
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}

#[test]
fn configuration_reservation_excludes_every_clone_until_release() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    let guard = authority.try_configuration().unwrap();
    assert!(!authority.is_idle());
    let other = authority.clone();
    let worker_device = device.clone();
    std::thread::spawn(move || {
        assert!(matches!(
            other.prepare(&worker_device, |_, _| Ok::<_, ()>(())),
            Err(PrepareError::Busy(_))
        ));
        assert!(matches!(
            other.submit_commands([]),
            Err(SubmitError::Busy(_))
        ));
        assert!(matches!(
            other.try_configuration(),
            Err(SubmitError::Busy(_))
        ));
    })
    .join()
    .unwrap();
    drop(guard);
    authority
        .prepare(&device, |_, _| Ok::<_, ()>(()))
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(authority.try_configuration().is_ok());
}

#[test]
fn prepared_flights_register_completion_on_their_own_queue() {
    let (device, queue) = crate::test_support::fresh_device();
    let (unpolled_device, other_queue) = crate::test_support::fresh_device();
    assert_ne!(device, unpolled_device);
    assert_ne!(queue, other_queue);
    let authority = SubmissionAuthority::new(queue);
    let flights = crate::flight::FrameAdmission::new(2).unwrap();
    let first = flights.try_acquire().unwrap();
    let frame = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
    let a = flights.submit_prepared(first, frame, None).unwrap();
    let second = flights.try_acquire().unwrap();
    let frame = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
    let b = flights.submit_prepared(second, frame, None).unwrap();
    a.wait(&device).unwrap();
    b.wait(&device).unwrap();
    device.poll(wgpu::PollType::Poll).unwrap();
    assert!(a.is_complete());
    assert!(b.is_complete());
    assert!(flights.is_idle());
}

#[test]
fn replaced_encoder_cannot_publish_an_abandoned_upload() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    let published = Arc::new(Mutex::new(false));
    let frame = authority
        .prepare(&device, |encoder, edits| {
            let published = published.clone();
            edits.stage(move || *published.lock().unwrap() = true);
            *encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            Ok::<_, ()>(())
        })
        .unwrap();
    assert!(matches!(
        frame.submit(),
        Err(SubmitError::Transaction(TransactionError::ForeignEncoder))
    ));
    assert!(!*published.lock().unwrap());
    assert!(authority.is_idle());
}

struct DropProbe(Arc<AtomicUsize>);
impl Drop for DropProbe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn retained_by_a_recording_frame(
    detach: bool,
) -> (
    SubmissionAuthority,
    RecordingFrame,
    wgpu::Device,
    Arc<AtomicUsize>,
) {
    let (device, queue) = crate::test_support::fresh_device();
    let authority = SubmissionAuthority::new(queue);
    let dropped = Arc::new(AtomicUsize::new(0));
    let owner = FrameOwner::new(DropProbe(dropped.clone()), &authority);
    let recording = authority.begin(&device).unwrap();
    Publications::retain_lease(&recording, &owner.lease()).unwrap();
    if detach {
        owner.detach();
    } else {
        drop(owner);
    }
    (authority, recording, device, dropped)
}

#[test]
fn a_detached_owner_stays_held_by_its_frame_until_the_gpu_has_completed_it() {
    let (authority, recording, device, dropped) = retained_by_a_recording_frame(true);
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        0,
        "the frame holds the owner"
    );
    recording.finish().submit().unwrap().index().unwrap();
    assert_eq!(authority.submitted_serial(), 1);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .unwrap();
    assert_eq!(authority.completed_serial(), 1);
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        1,
        "completion released the owner"
    );
}

#[test]
fn a_detached_owner_is_released_at_once_when_its_frame_is_cancelled() {
    let (authority, recording, _device, dropped) = retained_by_a_recording_frame(true);
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    recording.finish().cancel();
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    assert_eq!(authority.submitted_serial(), 0, "nothing was submitted");
}

#[test]
fn a_detached_owner_with_no_frame_is_released_at_once_and_takes_no_new_frame() {
    let (device, queue) = crate::test_support::fresh_device();
    let authority = SubmissionAuthority::new(queue);
    let dropped = Arc::new(AtomicUsize::new(0));
    let owner = FrameOwner::new(DropProbe(dropped.clone()), &authority);
    let lease = owner.lease();
    owner.detach();
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        0,
        "the lease clone still holds it"
    );
    let recording = authority.begin(&device).unwrap();
    assert!(matches!(
        Publications::retain_lease(&recording, &lease),
        Err(SubmitError::Lease(LeaseError::Expired))
    ));
    drop(lease);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

#[test]
fn a_dropped_owner_still_expires_the_frame_that_retained_it() {
    let (authority, recording, _device, dropped) = retained_by_a_recording_frame(false);
    assert!(matches!(
        recording.finish().submit(),
        Err(SubmitError::Lease(LeaseError::Expired))
    ));
    assert_eq!(authority.submitted_serial(), 0);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

/// The owner's frame is complete on the GPU, but a held poller has not run its completion
/// bookkeeping (hub issue 4d2b47c55165). Plain retire still sees the frame in flight; retiring
/// settled waits for the bookkeeping and then hands the owner back.
#[test]
fn retiring_settled_waits_for_bookkeeping_a_held_poller_has_not_run() {
    let (device, queue) = crate::test_support::fresh_device();
    let authority = SubmissionAuthority::new(queue);
    let dropped = Arc::new(AtomicUsize::new(0));
    let mut owner = FrameOwner::new(DropProbe(dropped.clone()), &authority);
    let recording = authority.begin(&device).unwrap();
    Publications::retain_lease(&recording, &owner.lease()).unwrap();
    recording.finish().submit().unwrap().index().unwrap();
    let held = crate::test_support::HeldPoller::start(&device);
    assert!(
        matches!(owner.retire(), Err(LeaseError::Busy)),
        "the held poller has not recorded the completion"
    );
    let releaser = held.release_after(std::time::Duration::from_millis(200));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let probe = owner
        .retire_settled(&device, deadline)
        .expect("the completion record arrives before the deadline");
    assert_eq!(authority.completed_serial(), 1);
    drop(probe);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    releaser.join().unwrap();
    held.join();
}

fn copy_buffer(device: &wgpu::Device, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("lane order"),
        size: 4,
        usage,
        mapped_at_creation: false,
    })
}

fn copy_frame(
    authority: &SubmissionAuthority,
    device: &wgpu::Device,
    source: &wgpu::Buffer,
    destination: &wgpu::Buffer,
) -> Submitted {
    authority
        .prepare(device, |encoder, _| {
            encoder.copy_buffer_to_buffer(source, 0, destination, 0, 4);
            Ok::<_, ()>(())
        })
        .unwrap()
        .submit()
        .unwrap()
}

fn read_mapped(device: &wgpu::Device, buffer: &wgpu::Buffer, submitted: &Submitted) -> Vec<u8> {
    let index = submitted.index().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            send.send(result).unwrap();
        });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(index),
            timeout: None,
        })
        .unwrap();
    receive.recv().unwrap().unwrap();
    let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
    buffer.unmap();
    bytes
}

/// A write made while recording the next frame must not reach the GPU ahead of the frame that
/// was pushed before it, even when the lane has not submitted that frame yet.
#[test]
fn a_write_after_a_queued_frame_lands_after_that_frame() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    let source = copy_buffer(
        &device,
        wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
    );
    let readback = wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ;
    let (old, new) = (
        copy_buffer(&device, readback),
        copy_buffer(&device, readback),
    );
    authority.write_buffer(&source, 0, &[1, 2, 3, 4]);
    let release = authority.hold_lane();
    let first = copy_frame(&authority, &device, &source, &old);
    assert!(!first.is_submitted());
    authority.write_buffer(&source, 0, &[5, 6, 7, 8]);
    let second = copy_frame(&authority, &device, &source, &new);
    assert!(!first.is_submitted());
    release.send(()).unwrap();
    assert_eq!(read_mapped(&device, &new, &second), [5, 6, 7, 8]);
    assert_eq!(read_mapped(&device, &old, &first), [1, 2, 3, 4]);
}

#[test]
fn begin_is_admitted_while_the_previous_frame_waits_on_the_lane() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    let release = authority.hold_lane();
    let queued = authority
        .prepare(&device, |_, _| Ok::<_, ()>(()))
        .unwrap()
        .submit()
        .unwrap();
    assert!(!queued.is_submitted());
    let recording = authority.begin(&device).unwrap();
    assert!(matches!(
        authority.begin(&device),
        Err(SubmitError::Busy(_))
    ));
    recording.finish().cancel();
    release.send(()).unwrap();
    queued.index().unwrap();
}

#[test]
fn queued_jobs_hold_serials_flight_and_configuration() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    let release = authority.hold_lane();
    let frame = |authority: &SubmissionAuthority| {
        authority
            .prepare(&device, |_, _| Ok::<_, ()>(()))
            .unwrap()
            .submit()
            .unwrap()
    };
    let first = frame(&authority);
    let second = frame(&authority);
    assert_eq!(second.serial(), first.serial() + 1);
    assert_eq!(authority.submitted_serial(), second.serial());
    assert!(!first.is_submitted() && !second.is_submitted());
    assert!(!authority.is_idle());
    assert!(matches!(
        authority.try_configuration(),
        Err(SubmitError::Busy(_))
    ));
    release.send(()).unwrap();
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(second.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    authority
        .await_completion_record(
            &device,
            second.serial(),
            std::time::Instant::now() + std::time::Duration::from_secs(30),
        )
        .unwrap();
    assert!(authority.is_idle());
    assert!(authority.try_configuration().is_ok());
}

#[test]
fn dropping_the_last_authority_runs_every_pushed_job() {
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    let source = copy_buffer(
        &device,
        wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
    );
    let readback = copy_buffer(
        &device,
        wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    );
    let release = authority.hold_lane();
    authority.write_buffer(&source, 0, &[9, 8, 7, 6]);
    let copied = copy_frame(&authority, &device, &source, &readback);
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        release.send(()).unwrap();
    });
    drop(authority);
    releaser.join().unwrap();
    assert!(copied.is_submitted());
    assert_eq!(read_mapped(&device, &readback, &copied), [9, 8, 7, 6]);
}

#[test]
fn a_job_system_thread_has_no_transaction_to_look_up() {
    let jobs = worldrunner_jobs::JobSystem::new(2);
    assert!(Publications::current().is_none());
    let refused = jobs.run_indexed(4, 2, |_| {
        std::panic::catch_unwind(Publications::current).is_err()
    });
    assert_eq!(refused, [true; 4]);
    assert!(Publications::current().is_none());
}

struct ScopeRestoreProbe {
    expected: Option<Publications>,
    observed: Arc<Mutex<Option<bool>>>,
}

impl Drop for ScopeRestoreProbe {
    fn drop(&mut self) {
        let current = Publications::current();
        let restored = match &self.expected {
            Some(expected) => current.is_some_and(|current| current.same_frame(expected)),
            None => current.is_none(),
        };
        *self.observed.lock().unwrap() = Some(restored);
    }
}

fn stage_scope_probe(
    recording: &RecordingFrame,
    expected: Option<Publications>,
) -> Arc<Mutex<Option<bool>>> {
    let observed = Arc::new(Mutex::new(None));
    let probe = ScopeRestoreProbe {
        expected,
        observed: observed.clone(),
    };
    Publications::for_encoder(recording)
        .unwrap()
        .stage(move || drop(probe));
    observed
}

#[test]
fn abandoned_nested_recording_restores_scope_before_clearing_staged_edits() {
    let (device, queue) = context();
    let outer = SubmissionAuthority::new(queue.clone());
    let inner = SubmissionAuthority::new(queue);
    let outer_recording = outer.begin(&device).unwrap();
    let outer_publications = Publications::current().unwrap();
    let inner_recording = inner.begin(&device).unwrap();
    let observed = stage_scope_probe(&inner_recording, Some(outer_publications.clone()));

    drop(inner_recording);

    assert_eq!(*observed.lock().unwrap(), Some(true));
    assert!(Publications::current().is_some_and(|current| current.same_frame(&outer_publications)));
    drop(outer_recording);
    assert!(Publications::current().is_none());
}

#[test]
fn recording_unwind_restores_scope_before_cancellation_discards_edits() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let (device, queue) = context();
    let authority = SubmissionAuthority::new(queue);
    let observed = Arc::new(Mutex::new(None));

    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let recording = authority.begin(&device).unwrap();
            let probe = ScopeRestoreProbe {
                expected: None,
                observed: observed.clone(),
            };
            Publications::for_encoder(&recording)
                .unwrap()
                .stage(move || drop(probe));
            panic!("cancel the unpublished recording");
        }))
        .is_err()
    );

    assert_eq!(*observed.lock().unwrap(), Some(true));
    assert!(Publications::current().is_none());
    authority.begin(&device).unwrap().finish().cancel();
}

#[test]
fn finish_restores_the_outer_scope_before_the_finished_frame_is_cancelled() {
    let (device, queue) = context();
    let outer = SubmissionAuthority::new(queue.clone());
    let inner = SubmissionAuthority::new(queue);
    let outer_recording = outer.begin(&device).unwrap();
    let outer_publications = Publications::current().unwrap();
    let inner_recording = inner.begin(&device).unwrap();
    let observed = stage_scope_probe(&inner_recording, Some(outer_publications.clone()));

    let finished = inner_recording.finish();
    assert!(Publications::current().is_some_and(|current| current.same_frame(&outer_publications)));
    finished.cancel();

    assert_eq!(*observed.lock().unwrap(), Some(true));
    assert!(Publications::current().is_some_and(|current| current.same_frame(&outer_publications)));
    drop(outer_recording);
    assert!(Publications::current().is_none());
}
