//! Census counts that must outlive their resource's owner while a frame reads the resource.
use worldrunner_render_gpu::submission::{FrameOwner, Publications, SubmitError};

/// Keeps `counted` until the submission of `encoder`'s frame completes, or until that frame is
/// dropped unsubmitted.
///
/// # Errors
/// When `encoder` does not belong to the frame being prepared.
pub(crate) fn hold_for_frame(
    encoder: &wgpu::CommandEncoder,
    counted: impl Send + 'static,
) -> Result<(), SubmitError> {
    let owner = FrameOwner::new(counted, Publications::for_encoder(encoder)?.authority());
    Publications::retain_lease(encoder, &owner.lease())?;
    owner.detach();
    Ok(())
}

/// The bytes the census holds for `owner`.
#[cfg(test)]
pub(crate) fn owned(census: &worldrunner_render_gpu::census::MemoryCensus, owner: &str) -> u64 {
    census
        .snapshot()
        .owners()
        .iter()
        .filter(|(name, _)| name == owner)
        .map(|(_, bytes)| *bytes)
        .sum()
}

/// Runs `observe` while the submitted frames are complete on the GPU and their completion
/// bookkeeping has not run, then lets it run. `observe` must not submit or panic.
#[cfg(test)]
pub(crate) fn while_in_flight<T>(
    context: &crate::device::GpuContext,
    observe: impl FnOnce() -> T,
) -> T {
    context.submission().wait_submitted().unwrap();
    let held = worldrunner_render_gpu::test_support::HeldPoller::start(context.device());
    let observed = observe();
    held.release_after(std::time::Duration::ZERO)
        .join()
        .unwrap();
    held.join();
    observed
}
