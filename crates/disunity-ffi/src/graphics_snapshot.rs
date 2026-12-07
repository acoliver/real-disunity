//! The frame's graphics snapshot, handed to a host as bytes.
//!
//! The host asks for the snapshot's size and then copies it out, as for the engine's other
//! variable-length results. The first call takes the world's pending offscreen work with the
//! materials, shaders, cameras, renderers and compute resources that work can reach, encodes it
//! (see `worldrunner_world_simulation::graphics::snapshot_wire`) and keeps the bytes in the
//! session; the call that copies hands them out and forgets them. The size query alone never
//! drains: asking twice returns the same size, and work recorded after the first query waits for
//! the next snapshot. A snapshot nobody copied is dropped when the world advances, as the
//! world's own pending work is.
//!
//! This is the one reader of the frame's offscreen work: the records, the material copies they
//! name, the global state they replay from and the values each dispatch ran with.
//!
//! The snapshot also copies the materials, shaders and buffers of the UI draws the session's last
//! presentation holds, which a host draws with in a frame of their own.
use std::{cell::Cell, time::Instant};

use crate::{DisunityResult, callbacks::mutate, errors::AbiError};
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, snapshot_wire};

thread_local! {
    static PROFILE_FRAME: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Enables graphics timing on the calling thread for this update.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_profile_graphics_update(world: u64, frame: u64) -> DisunityResult {
    mutate(world, |session| {
        PROFILE_FRAME.set(Some(frame));
        session.native.enable_graphics_measurements();
        Ok(())
    })
}

fn measured<T>(stage: &str, work: impl FnOnce() -> T) -> T {
    let Some(frame) = PROFILE_FRAME.get() else {
        return work();
    };
    let started = Instant::now();
    let result = work();
    eprintln!(
        "[native-phase] f{frame} {stage} ns={}",
        started.elapsed().as_nanos()
    );
    result
}

/// Writes the length of the snapshot to `length`. With a zero `capacity` that is all it does.
/// Otherwise `capacity` bytes at `buffer` must hold the snapshot: it is copied there and the
/// session forgets it, and a smaller `capacity` is rejected without copying or dropping
/// anything, so the host can ask again with room for `length` bytes.
///
/// # Safety
/// `buffer` is writable for `capacity` bytes, or null when `capacity` is zero; `length` is
/// writable for one value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_graphics_snapshot(
    world: u64,
    buffer: *mut u8,
    capacity: u32,
    length: *mut u32,
) -> DisunityResult {
    if length.is_null() || (capacity > 0 && buffer.is_null()) {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        if s.graphics_snapshot.is_none() {
            let snapshot = measured("snapshot_take", || {
                let mut snapshot = GraphicsSnapshot::take(&mut s.native)?;
                let ui_materials = s
                    .ui_presentation
                    .iter()
                    .flat_map(|plan| &plan.draws)
                    .filter_map(|draw| draw.material)
                    .map(|material| material.id);
                snapshot.include_materials(&s.native, ui_materials);
                Ok::<_, AbiError>(snapshot)
            })?;
            if let Some(frame) = PROFILE_FRAME.get()
                && let Some(metrics) = s.native.take_graphics_measurements()
            {
                eprintln!(
                    "[native-count] f{frame} renderer_scans={} sections={}",
                    metrics.renderer_scans,
                    metrics.section_rebuilds.join(",")
                );
            }
            let bytes = measured("snapshot_encode", || snapshot_wire::encode(&snapshot))
                .map_err(|error| AbiError::Message(error.to_string()))?;
            s.graphics_snapshot = Some(bytes);
        }
        let held = s.graphics_snapshot.as_deref().unwrap_or_default();
        let needed = u32::try_from(held.len())
            .map_err(|_| AbiError::Message("the graphics snapshot is over 4 GiB".into()))?;
        unsafe { *length = needed };
        if capacity == 0 {
            return Ok(());
        }
        if capacity < needed {
            return Err(AbiError::Message(
                "the buffer is too small for the graphics snapshot".into(),
            ));
        }
        measured("snapshot_copy", || unsafe {
            std::ptr::copy_nonoverlapping(held.as_ptr(), buffer, held.len());
        });
        if let Some(frame) = PROFILE_FRAME.get() {
            eprintln!("[native-count] f{frame} wire_bytes={needed}");
        }
        s.graphics_snapshot = None;
        Ok(())
    })
}

#[cfg(test)]
#[path = "graphics_snapshot_ui_tests.rs"]
mod tests;
