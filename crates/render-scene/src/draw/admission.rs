//! Admission of the complete scene upload against the device memory census.
//!
//! The census accounts for live and reserved allocations and checks the whole upload before any
//! buffer or texture is created. A device whose capacity is unknown admits every upload.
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
