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

use crate::{DisunityResult, callbacks::observe, errors::AbiError, profile::record_profile};
#[cfg(test)]
use worldrunner_world_simulation::graphics::snapshot_wire::{self, COMPLETE_TAKE};
use worldrunner_world_simulation::{
    World,
    graphics::{GraphicsSnapshot, MaterialId, RevisionedSnapshot},
};

thread_local! {
    static PROFILE_FRAME: Cell<Option<u64>> = const { Cell::new(None) };
    static PROFILE_WORLD: Cell<u64> = const { Cell::new(0) };
}

pub(crate) fn profile_active() -> bool {
    PROFILE_FRAME.get().is_some()
}

#[cfg(test)]
pub(crate) fn stop_profile() {
    PROFILE_FRAME.set(None);
}

/// Enables graphics timing on the calling thread for this update.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_profile_graphics_update(world: u64, frame: u64) -> DisunityResult {
    observe(world, |session| {
        PROFILE_FRAME.set(Some(frame));
        PROFILE_WORLD.set(world);
        session.native.enable_graphics_measurements();
        Ok(())
    })
}

pub(super) fn measured<T>(stage: &str, work: impl FnOnce() -> T) -> T {
    let Some(_) = PROFILE_FRAME.get() else {
        return work();
    };
    let started = Instant::now();
    let result = work();
    record_profile(
        PROFILE_WORLD.get(),
        "phase",
        stage,
        started.elapsed().as_nanos(),
    );
    result
}

/// Emits buffered profiling records owned by `world` after advance.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_profile_graphics_report(world: u64) -> crate::DisunityResult {
    let result = crate::callbacks::observe(world, |_| Ok(()));
    if result.code != 0 {
        return result;
    }
    for record in crate::profile::drain_profile_records(world) {
        eprintln!("{record}");
    }
    for (family, sample) in crate::profile::take_mutation_samples(world) {
        eprintln!(
            "[native-mutate] family={family} calls={} lock_ns={} work_ns={}",
            sample.calls, sample.lock_ns, sample.work_ns
        );
    }
    crate::DisunityResult::ok()
}

/// Writes the length of the snapshot to `length`. With a zero `capacity` that is all it does.
/// Otherwise `capacity` bytes at `buffer` must hold the snapshot: it is copied there and the
/// session forgets it, and a smaller `capacity` is rejected without copying or dropping
/// anything, so the host can ask again with room for `length` bytes.
///
///
/// `applied_serial == 0` requests the packed full format. Other serials request a delta
/// from the last delivered take when available, or a complete delta otherwise.
/// `COMPLETE_TAKE` requests a complete delta, replaying the last frozen take if there is one.
///
/// # Safety
/// `buffer` is writable for `capacity` bytes, or null when `capacity` is zero; `length` is
/// writable for one value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_graphics_snapshot(
    world: u64,
    applied_serial: u64,
    buffer: *mut u8,
    capacity: u32,
    length: *mut u32,
) -> DisunityResult {
    if length.is_null() || (capacity > 0 && buffer.is_null()) {
        return DisunityResult::invalid_argument();
    }
    observe(world, |s| {
        let held = s.graphics_snapshot.prepare(applied_serial, || {
            take(
                &mut s.native,
                s.ui_presentation
                    .iter()
                    .flat_map(|plan| &plan.draws)
                    .filter_map(|draw| draw.material)
                    .map(|material| material.id),
            )
        })?;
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
        if PROFILE_FRAME.get().is_some() {
            record_profile(PROFILE_WORLD.get(), "count", "wire_bytes", needed as u128);
        }
        s.graphics_snapshot.copied(applied_serial);
        Ok(())
    })
}

fn take(
    world: &mut World,
    materials: impl IntoIterator<Item = MaterialId>,
) -> Result<RevisionedSnapshot, AbiError> {
    let snapshot = measured("snapshot_take", || {
        GraphicsSnapshot::take_revisioned(world, materials)
    })?;
    if PROFILE_FRAME.get().is_some()
        && let Some(metrics) = world.take_graphics_measurements()
    {
        record_profile(
            PROFILE_WORLD.get(),
            "count",
            "renderer_scans",
            metrics.renderer_scans as u128,
        );
        for (name, count) in [
            ("render_set_builds", metrics.render_set_builds),
            ("render_set_reuses", metrics.render_set_reuses),
            ("drawable_epoch_bumps", metrics.drawable_epoch_bumps),
        ] {
            record_profile(PROFILE_WORLD.get(), "count", name, count as u128);
        }
        record_profile(
            PROFILE_WORLD.get(),
            "count",
            "section_rebuilds",
            metrics.section_rebuilds.len() as u128,
        );
    }
    Ok(snapshot)
}

#[cfg(test)]
#[path = "graphics_snapshot_delta_tests.rs"]
mod delta_tests;
#[cfg(test)]
#[path = "graphics_profile_tests.rs"]
mod profile_tests;
#[cfg(test)]
#[path = "graphics_snapshot_ui_tests.rs"]
mod tests;
