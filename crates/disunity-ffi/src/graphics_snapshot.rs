//! Typed graphics extraction for the linked Rust host.
use std::{cell::Cell, time::Instant};

use crate::{DisunityResult, callbacks::observe, errors::AbiError, profile::record_profile};
use worldrunner_world_simulation::{
    World,
    graphics::{GraphicsSnapshot, MaterialId, check_renderer_sets},
    ui::presentation::UiPresentation,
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

fn measure_take<T>(work: impl FnOnce() -> T) -> T {
    measure_phase("snapshot_take", work)
}

/// Runs `work` and records its time as a native phase while this thread is profiled.
pub(crate) fn measure_phase<T>(stage: &str, work: impl FnOnce() -> T) -> T {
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

/// Keeps versions named by this take and drops versions of work taken previously.
fn retire_mesh_versions(session: &mut crate::store::Session, snapshot: &GraphicsSnapshot) {
    let previous = std::mem::take(&mut session.mesh_versions);
    let current: std::collections::BTreeSet<_> = snapshot
        .work
        .iter()
        .filter_map(|work| match work {
            worldrunner_world_simulation::graphics::OffscreenWork::DrawMesh { mesh, .. }
            | worldrunner_world_simulation::graphics::OffscreenWork::DrawMeshIndirect {
                mesh,
                ..
            }
            | worldrunner_world_simulation::graphics::OffscreenWork::DrawMeshBatch {
                mesh, ..
            }
            | worldrunner_world_simulation::graphics::OffscreenWork::DrawSkybox { mesh, .. } => {
                previous.contains(mesh).then_some(*mesh)
            }
            _ => None,
        })
        .collect();
    for version in previous.difference(&current) {
        session.meshes.remove(version);
    }
    session.mesh_versions = current;
}

/// Takes the frame's pending graphics work and resource tables, including resources named by UI
/// draws. The store lock is released before the host draws. Drop the snapshot before advancing
/// the world so the world can mutate its tables in place.
///
/// Errors are returned directly to the linked Rust caller and do not change the ABI diagnostic.
/// # Errors
/// Fails when `world` is not a live world, when the world refuses to describe an object it listed,
/// or when the take names a renderer or record set it does not list.
pub fn take_graphics_snapshot(world: u64) -> Result<GraphicsSnapshot, AbiError> {
    let mut store = crate::lock_store();
    let session = store.session_mut(world)?;
    let materials = ui_materials(session.ui_presentation.as_deref());
    let taken =
        measure_take(|| GraphicsSnapshot::take_with_materials(&mut session.native, materials))?;
    retire_mesh_versions(session, &taken);
    report_take_metrics(&mut session.native);
    check_renderer_sets(&taken).map_err(|error| AbiError::Message(error.to_string()))?;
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

fn report_take_metrics(world: &mut World) {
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
        for reason in &metrics.renderer_rebuild_reasons {
            record_profile(
                PROFILE_WORLD.get(),
                "count",
                &format!("renderer_rebuild_{reason}"),
                1,
            );
        }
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
}

#[cfg(test)]
#[path = "graphics_profile_tests.rs"]
mod profile_tests;
#[cfg(test)]
#[path = "graphics_snapshot_ui_tests.rs"]
mod tests;
