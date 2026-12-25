//! Exclusive two-segment captures with owned, read-only frame inputs.
//! Hosts must keep polling the device and call `poll_captures` or `drain_captures`
//! during shutdown, even when no new frame is requested.
mod contracts;
mod lifecycle;
mod service;
pub(super) use contracts::WriteScope;
pub use contracts::{CaptureWrites, WriteError, WriteKey};
pub(super) use service::Cleanup;

use super::{PreparedFrame, SubmissionAuthority, SubmitError};
use crate::PoisonedMutexGuard;
use std::{
    any::Any,
    sync::{Arc, Mutex},
};

#[derive(Debug, thiserror::Error)]
pub enum CaptureError<E> {
    #[error(transparent)]
    Submission(#[from] SubmitError),
    #[error(transparent)]
    Write(#[from] WriteError),
    #[error("capture readback failed: {0}")]
    Readback(E),
    #[error("capture preparation failed: {0}")]
    Preparation(E),
    #[error("capture completion wait failed: {0}")]
    Poll(#[from] wgpu::PollError),
}

/// Terminal outcome, including failures observed only through a dropped handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureOutcome {
    Complete,
    Cancelled,
    Dropped,
    ReadbackFailed,
    PreparationFailed,
    InvalidWrites,
    DeviceLost,
    SubmissionFailed,
    PollFailed,
}
#[derive(Clone, Debug, Default)]
pub struct CaptureObserver(Arc<Mutex<Option<CaptureOutcome>>>);
impl CaptureObserver {
    pub fn outcome(&self) -> Option<CaptureOutcome> {
        *self.0.lock().into_inner_or_poison()
    }
    fn set(&self, outcome: CaptureOutcome) {
        self.0.lock().into_inner_or_poison().get_or_insert(outcome);
    }
}

struct Lease {
    authority: SubmissionAuthority,
    frozen: Arc<dyn Any + Send + Sync>,
    last: Option<super::Submitted>,
    serial: u64,
    observer: CaptureObserver,
    active: Arc<std::sync::atomic::AtomicBool>,
}
impl std::fmt::Debug for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptureLease")
            .field("serial", &self.serial)
            .finish_non_exhaustive()
    }
}
impl Lease {
    fn fail<E>(&self, error: &CaptureError<E>) {
        let outcome = match error {
            CaptureError::Submission(SubmitError::DeviceLost(_)) => CaptureOutcome::DeviceLost,
            CaptureError::Submission(_) => CaptureOutcome::SubmissionFailed,
            CaptureError::Write(_) => CaptureOutcome::InvalidWrites,
            CaptureError::Readback(_) => CaptureOutcome::ReadbackFailed,
            CaptureError::Preparation(_) => CaptureOutcome::PreparationFailed,
            CaptureError::Poll(_) => CaptureOutcome::PollFailed,
        };
        self.observer.set(outcome);
    }
    fn wait<E>(&self, device: &wgpu::Device) -> Result<(), CaptureError<E>> {
        self.authority.check_device()?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        device.poll(wgpu::PollType::Wait {
            submission_index: self
                .last
                .as_ref()
                .map(super::Submitted::index)
                .transpose()?,
            timeout: Some(std::time::Duration::from_secs(30)),
        })?;
        // Another thread's poll may still be running the callback that records this serial.
        self.authority
            .await_completion_record(device, self.serial, deadline)?;
        self.authority.check_device()?;
        Ok(())
    }
    fn submitted(&mut self, submission: super::Submitted) {
        self.serial = submission.serial();
        self.last = Some(submission);
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let lost = self.authority.check_device().is_err();
        self.observer.set(match (lost, &self.last) {
            (true, _) => CaptureOutcome::DeviceLost,
            (false, Some(_)) => CaptureOutcome::Dropped,
            (false, None) => CaptureOutcome::Cancelled,
        });
        let mut state = self.authority.0.state.lock().unwrap();
        if !lost && let Some(submission) = self.last.take() {
            state.capture_cleanup = Some(Cleanup {
                submission,
                serial: self.serial,
                _frozen: self.frozen.clone(),
                active: self.active.clone(),
            });
        } else {
            self.active
                .store(false, std::sync::atomic::Ordering::Release);
            state.preparing = false;
        }
    }
}

/// Prefix inputs are owned for the entire capture, not borrowed from mutable host state.
#[derive(Debug)]
#[must_use = "submit or drop the prefix"]
pub struct PreparedPrefix<F> {
    record: service::RecordedFrame,
    lease: Lease,
    frozen: Arc<F>,
    writes: CaptureWrites,
}
/// A continuation belongs to exactly one frame and can be resumed only once.
/// ```compile_fail
/// use worldrunner_render_gpu::submission::capture::CaptureContinuation;
/// fn twice(next: CaptureContinuation<()>, device: &wgpu::Device) {
///     let _ = next.resume(device, |_, _| Ok::<_, ()>(()), |_, _, (), ()| Ok(()));
///     let _ = next.resume(device, |_, _| Ok::<_, ()>(()), |_, _, (), ()| Ok(()));
/// }
/// ```
#[derive(Debug)]
#[must_use = "resume or drop the continuation"]
pub struct CaptureContinuation<F> {
    lease: Lease,
    prefix: super::Submitted,
    frozen: Arc<F>,
    writes: CaptureWrites,
}
#[derive(Debug)]
#[must_use = "submit or drop the suffix"]
pub struct PreparedSuffix<F> {
    record: service::RecordedFrame,
    lease: Lease,
    frozen: Arc<F>,
}
#[derive(Debug)]
#[must_use = "finish the capture readback or drop it"]
pub struct SubmittedCapture<F> {
    lease: Lease,
    suffix: super::Submitted,
    _frozen: Arc<F>,
}
