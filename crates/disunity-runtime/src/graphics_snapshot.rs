//! The frame's graphics snapshot: the offscreen work scripts recorded and everything the work
//! names, taken from the engine image's world and decoded into plain data.
//!
//! The engine image encodes the snapshot (see
//! `worldrunner_world_simulation::graphics::snapshot_wire`); the host decodes it here into the
//! same [`GraphicsSnapshot`] that `GraphicsSnapshot::take` gives a host whose world is in its own
//! process.
use std::{cell::Cell, time::Instant};

use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot,
    snapshot_wire::{self, COMPLETE_TAKE},
};

use crate::gpu_flush::symbol;
use crate::native::DisunityResult;
use crate::{DisunityHost, GpuFlush, HostError};

/// `disunity_graphics_snapshot`: world, applied serial, buffer, capacity and length written.
pub(crate) type SnapshotCall =
    unsafe extern "C" fn(u64, u64, *mut u8, u32, *mut u32) -> DisunityResult;

thread_local! {
    static PROFILE_FRAME: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Asks the engine image for the snapshot's size, then for its bytes, and decodes them. The size
/// query holds the snapshot in the engine image, so the copy that follows gets the same one and
/// no record is lost or taken twice.
fn fetch(
    call: SnapshotCall,
    world: u64,
    serial: u64,
    check: impl Fn(DisunityResult) -> Result<(), HostError>,
) -> Result<Vec<u8>, HostError> {
    let mut length = 0_u32;
    // SAFETY: a zero capacity writes only the length; `length` is writable for one value.
    check(unsafe { call(world, serial, std::ptr::null_mut(), 0, &mut length) })?;
    let mut bytes = vec![0_u8; length as usize];
    // SAFETY: `bytes` holds `length` writable bytes, the capacity passed.
    check(unsafe { call(world, serial, bytes.as_mut_ptr(), length, &mut length) })?;
    bytes.truncate(length as usize);
    Ok(bytes)
}

fn decode_timed<T>(decode: impl FnOnce() -> T) -> T {
    let frame = PROFILE_FRAME.get();
    let started = frame.map(|_| Instant::now());
    let result = decode();
    if let Some((frame, started)) = frame.zip(started) {
        crate::update_profile::record_decode(frame, started.elapsed());
    }
    result
}

impl DisunityHost {
    /// Enables graphics boundary timing for this update on the calling thread.
    pub fn profile_graphics_update(&self, frame: u64) -> Result<(), HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let call: unsafe extern "C" fn(u64, u64) -> DisunityResult =
            symbol(&self._library, b"disunity_profile_graphics_update\0")?;
        let result = unsafe { call(world, frame) };
        if result.code != 0 {
            return Err(self.native_error(result));
        }
        PROFILE_FRAME.set(Some(frame));
        Ok(())
    }

    /// Takes the offscreen work scripts recorded since the last take, with the cameras, renderers,
    /// materials, shaders, render textures, global state and compute resources that work names,
    /// from the world of the running slice. Like `GraphicsSnapshot::take` it drains: the next call
    /// returns only work recorded after this one, and a frame with no work gives a snapshot
    /// with no records that still lists every live render texture.
    pub fn graphics_snapshot(&mut self) -> Result<GraphicsSnapshot, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let call: SnapshotCall = symbol(&self._library, b"disunity_graphics_snapshot\0")?;
        let fetch = |host: &Self, serial| {
            fetch(call, world, serial, |result| {
                if result.code == 0 {
                    Ok(())
                } else {
                    Err(host.native_error(result))
                }
            })
        };
        let applied = self.graphics_cache.serial();
        let serial = if applied == 0 { COMPLETE_TAKE } else { applied };
        let bytes = fetch(self, serial)?;
        let result = decode_timed(|| self.graphics_cache.apply(&bytes));
        match result {
            Ok(snapshot) => Ok(snapshot),
            Err(_) => {
                let complete = fetch(self, COMPLETE_TAKE)?;
                decode_timed(|| self.graphics_cache.apply_complete(&complete))
                    .map_err(HostError::SnapshotDelta)
            }
        }
    }
}

impl GpuFlush<'_> {
    /// The same snapshot as [`DisunityHost::graphics_snapshot`], for the world being flushed:
    /// the pending offscreen work, dispatches included, with the shaders, materials, render
    /// textures, compute shaders and compute buffers it names. A flush handler takes it to
    /// execute the work, then writes results with [`GpuFlush::write_compute_buffer`].
    pub fn snapshot(&mut self) -> Result<GraphicsSnapshot, HostError> {
        let bytes = fetch(self.calls.snapshot, self.world, 0, |result| {
            self.check(result)
        })?;
        decode_timed(|| snapshot_wire::decode(&bytes)).map_err(HostError::Snapshot)
    }
}
