//! Admission of a scene upload against the device's free memory.
//!
//! The presentation budget counts descriptor bytes against a limit the host chose. It does not
//! know how much memory the device has, so a scene that fits the budget can still be larger
//! than the card. The memory census knows both what is resident and the device's capacity.
//! An upload that would pass that capacity is refused here, before any buffer or texture of
//! it is created. A device whose capacity is unknown admits every upload, as before.
use wgpu::Device;
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass};
use worldrunner_render_gpu::configuration::AllocationSet;

use super::DrawError;

/// Checks that the storage `set` asks for fits beside what `census` counts.
///
/// A set whose size cannot be computed is admitted here; the upload reports why it is invalid.
///
/// # Errors
///
/// Returns [`DrawError::Memory`] when the device's capacity is known and too small.
pub(super) fn admit(
    device: &Device,
    census: &MemoryCensus,
    set: &AllocationSet,
) -> Result<(), DrawError> {
    match set.validate(&device.limits()) {
        Ok(bytes) => Ok(census.admits(ResourceClass::Mesh, "scene upload", bytes)?),
        Err(_) => Ok(()),
    }
}
