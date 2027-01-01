//! The frame's graphics snapshot: the offscreen work scripts recorded and everything the work
//! names, taken from the engine image's world as a value.
//!
//! Both the frame and a synchronous GPU flush call
//! [`worldrunner_disunity_ffi::graphics_snapshot::take_graphics_snapshot`] directly. The take
//! can copy resources, but the host never serializes the snapshot. Drop it before the next
//! advance when possible: editing a retained section still held by a reader requires a copy.
use worldrunner_disunity_ffi::{errors::AbiError, result_code};
use worldrunner_world_simulation::graphics::GraphicsSnapshot;

use crate::{DisunityHost, GpuFlush, HostError};

/// The take's refusal as the host error an ABI call with the same refusal would give.
pub(crate) fn refused(error: &AbiError) -> HostError {
    HostError::Native {
        code: result_code::ERROR,
        reason: error.reason(),
        message: error.to_string(),
    }
}

impl DisunityHost {
    /// Enables graphics boundary timing for this update on the calling thread.
    pub fn profile_graphics_update(&self, frame: u64) -> Result<(), HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let result = crate::ffi::graphics_snapshot::disunity_profile_graphics_update(world, frame);
        if result.code != 0 {
            return Err(self.native_error(result));
        }
        Ok(())
    }

    /// Takes the offscreen work scripts recorded since the last take, with the cameras, renderers,
    /// materials, shaders, render textures, global state and compute resources that work names,
    /// from the world of the running slice. Like `GraphicsSnapshot::take` it drains: the next call
    /// returns only work recorded after this one, and a frame with no work gives a snapshot
    /// with no records that still lists every live render texture.
    pub fn graphics_snapshot(&mut self) -> Result<GraphicsSnapshot, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        crate::ffi::graphics_snapshot::take_graphics_snapshot(world).map_err(|e| refused(&e))
    }
}

impl GpuFlush<'_> {
    /// The same snapshot as [`DisunityHost::graphics_snapshot`], for the world being flushed:
    /// the pending offscreen work, dispatches included, with the shaders, materials, render
    /// textures, compute shaders and compute buffers it names. A flush handler takes it to
    /// execute the work, then writes results with [`GpuFlush::write_compute_buffer`].
    pub fn snapshot(&mut self) -> Result<GraphicsSnapshot, HostError> {
        crate::ffi::graphics_snapshot::take_graphics_snapshot(self.world).map_err(|e| refused(&e))
    }
}
