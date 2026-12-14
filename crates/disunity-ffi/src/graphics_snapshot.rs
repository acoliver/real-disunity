//! One graphics extraction, with independent delivery for callers of the C ABI.
//!
//! The linked Rust host takes shared values and releases the store lock before drawing. The C
//! ABI freezes the same kind of take in the session for size/copy, delta delivery and replay.
//! A typed take drains only the world's live work; it never reads or replaces a pending copy.
use std::{cell::Cell, time::Instant};

use crate::{DisunityResult, callbacks::observe, errors::AbiError, profile::record_profile};
use worldrunner_world_simulation::{
    World, WorldError,
    graphics::{GraphicsSnapshot, MaterialId, snapshot_wire},
    ui::presentation::UiPresentation,
};

#[cfg(test)]
use snapshot_wire::COMPLETE_TAKE;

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
            let materials = ui_materials(s.ui_presentation.as_deref());
            profiled_take(&mut s.native, |world| {
                GraphicsSnapshot::take_revisioned(world, materials)
            })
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

/// Takes the graphics snapshot of `world` as a value, for a host that runs in this image. It drains
/// the frame's work exactly as the observation copy does, and reads the same tables and UI
/// materials. The store lock is held for the take only, so the host draws from the result with the
/// ABI free to run, and it should drop the snapshot before the world next advances so that the
/// world mutates its tables in place.
///
/// The error comes back as the return value and is not left in the session's last error: the
/// caller is a Rust host that has no managed error read to serve, unlike the ABI calls.
///
/// # Errors
/// Fails when `world` is not a live world, when the world refuses to describe an object it listed,
/// or when the take names a renderer or record set it does not list.
pub fn take_graphics_snapshot(world: u64) -> Result<GraphicsSnapshot, AbiError> {
    let mut store = crate::lock_store();
    let session = store.session_mut(world)?;
    let materials = ui_materials(session.ui_presentation.as_deref());
    let taken = profiled_take(&mut session.native, |world| {
        GraphicsSnapshot::take_with_materials(world, materials)
    })?;
    snapshot_wire::check_renderer_sets(&taken)
        .map_err(|error| AbiError::Message(error.to_string()))?;
    Ok(taken)
}

/// The materials of the UI draws the session's last presentation holds, which the snapshot copies.
fn ui_materials(presentation: Option<&UiPresentation>) -> impl Iterator<Item = MaterialId> + '_ {
    presentation
        .into_iter()
        .flat_map(|plan| &plan.draws)
        .filter_map(|draw| draw.material)
        .map(|material| material.id)
}

fn profiled_take<T>(
    world: &mut World,
    take: impl FnOnce(&mut World) -> Result<T, WorldError>,
) -> Result<T, AbiError> {
    let taken = measured("snapshot_take", || take(world))?;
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
        for (phase, ns) in metrics.phases() {
            record_profile(
                PROFILE_WORLD.get(),
                "phase",
                &format!("take_{}", phase.name()),
                u128::from(ns),
            );
        }
        for (name, bytes) in [
            ("take_cbuf_bytes_cloned", metrics.cbuf_bytes_cloned),
            (
                "take_renderer_vec_cow_bytes",
                metrics.renderer_vec_cow_bytes,
            ),
        ] {
            record_profile(PROFILE_WORLD.get(), "count", name, u128::from(bytes));
        }
    }
    Ok(taken)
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
