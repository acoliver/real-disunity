//! Admission of a scene upload against the adapter's device-local memory.
//!
//! The presentation budget counts descriptor bytes against a limit the host chose. It does not
//! know how much memory the adapter has, so a scene that fits the budget can still be larger
//! than the card. The memory census knows both what is resident and, where the platform
//! publishes it, the adapter's device-local memory. An upload that would pass that memory is
//! refused here, before any buffer or texture of it is created. An adapter whose memory is
//! unknown admits every upload, as before.
use wgpu::Device;
use worldrunner_render_gpu::census::MemoryCensus;
use worldrunner_render_gpu::configuration::AllocationSet;

use super::DrawError;

/// Checks that the storage `set` asks for fits beside what `census` counts.
///
/// A set whose size cannot be computed is admitted here; the upload reports why it is invalid.
///
/// # Errors
///
/// Returns [`DrawError::DeviceMemory`] when the adapter's memory is known and too small.
pub(super) fn admit(
    device: &Device,
    census: &MemoryCensus,
    set: &AllocationSet,
) -> Result<(), DrawError> {
    if census.device_local().is_none() {
        return Ok(());
    }
    match set.validate(&device.limits()) {
        Ok(bytes) => Ok(census.admit(bytes)?),
        Err(_) => Ok(()),
    }
}
