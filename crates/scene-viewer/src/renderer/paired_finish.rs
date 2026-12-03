//! Validates the original frame preparation before the returned frame can submit.
use std::future::Future;
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use worldrunner_render_gpu::submission::{
    PrepareError, PreparedFrame, Publications, SubmissionAuthority, TransactionStatus,
};

use crate::ViewerError;

pub(super) fn checked_prepare(
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
    deadline: Instant,
    encode: impl FnOnce(&mut wgpu::CommandEncoder, &mut Publications) -> Result<(), ViewerError>,
) -> Result<PreparedFrame, ViewerError> {
    let expired = || Instant::now() >= deadline;
    check_deadline(&expired)?;
    // Locals unwind in reverse order. Explicit pops also run in reverse order, even on Err.
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let prepared = check_deadline(&expired).and_then(|()| {
        authority
            .prepare(device, |encoder, root| {
                check_root(encoder, root, authority)?;
                check_deadline(&expired)?;
                encode(encoder, root)?;
                check_root(encoder, root, authority)?;
                check_deadline(&expired)
            })
            .map_err(|error| match error {
                PrepareError::Preparation(error) => error,
                error => ViewerError::Gpu(error.to_string()),
            })
    });
    let internal = internal.pop();
    let validation = validation.pop();
    let oom = oom.pop();
    let scope = resolve([internal, validation, oom], expired, || {
        device
            .poll(wgpu::PollType::Poll)
            .map(|_| ())
            .map_err(|error| ViewerError::Gpu(error.to_string()))
    });
    let frame = accept(prepared, scope)?;
    authority
        .check_device()
        .map_err(|error| ViewerError::Gpu(error.to_string()))?;
    check_deadline(&expired)?;
    Ok(frame)
}

fn check_root(
    encoder: &wgpu::CommandEncoder,
    root: &Publications,
    authority: &SubmissionAuthority,
) -> Result<(), ViewerError> {
    let actual = Publications::for_encoder(encoder)
        .map_err(|error| ViewerError::Gpu(format!("paired finish: {error}")))?;
    if actual.status() != TransactionStatus::Preparing
        || root.status() != TransactionStatus::Preparing
        || !actual.same_transaction(root)
        || !actual.authority().same_authority(root.authority())
        || !actual.authority().same_authority(authority)
    {
        return Err(ViewerError::Gpu(
            "paired finish: foreign preparation".into(),
        ));
    }
    Ok(())
}

fn check_deadline(expired: &impl Fn() -> bool) -> Result<(), ViewerError> {
    if expired() {
        return Err(ViewerError::Gpu("paired finish: deadline expired".into()));
    }
    Ok(())
}

fn resolve<F, E>(
    futures: [F; 3],
    expired: impl Fn() -> bool,
    mut poll_device: impl FnMut() -> Result<(), ViewerError>,
) -> Result<(), ViewerError>
where
    F: Future<Output = Option<E>>,
    E: std::fmt::Display,
{
    let mut futures = futures.map(|future| Some(Box::pin(future)));
    let mut context = Context::from_waker(Waker::noop());
    loop {
        for slot in &mut futures {
            if let Some(future) = slot {
                check_deadline(&expired)?;
                let result = future.as_mut().poll(&mut context);
                check_deadline(&expired)?;
                match result {
                    Poll::Ready(Some(error)) => {
                        return Err(ViewerError::Gpu(format!("paired finish: {error}")));
                    }
                    Poll::Ready(None) => *slot = None,
                    Poll::Pending => (),
                }
            }
        }
        check_deadline(&expired)?;
        if futures.iter().all(Option::is_none) {
            return Ok(());
        }
        poll_device()?;
        check_deadline(&expired)?;
    }
}

fn accept<T>(
    prepared: Result<T, ViewerError>,
    scope: Result<(), ViewerError>,
) -> Result<T, ViewerError> {
    let frame = prepared?;
    scope?;
    Ok(frame)
}

#[cfg(test)]
#[path = "paired_finish/tests.rs"]
mod tests;
