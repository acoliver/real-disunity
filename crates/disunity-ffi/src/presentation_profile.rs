//! Diagnostic record of the last prepare against a base: what the world feed held since the
//! base, which way the prepare went, and where the full extraction spent its time. Recorded only
//! while the host profiles the update, so a normal run pays nothing.
use crate::{DisunityResult, callbacks::read};
use std::time::Instant;
use worldrunner_world_simulation::{
    ChangeKind, FeedChange,
    presentation::frame::{FrameTimings, UiRefreshCounts},
};

/// The last prepare-from-base of a world, as `disunity_presentation_prepare_profile` reports it.
/// `valid` is zero when the prepare was not profiled.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityPrepareProfile {
    pub valid: u32,
    /// 0 full, 1 same, 2 changed, 3 ui, 4 screen (a screen-only refresh).
    pub decision: u32,
    /// Feed rows since the supplied base, by kind. All zero when the base could not be used.
    pub feed_objects: u32,
    pub feed_transforms: u32,
    pub feed_renderers: u32,
    pub feed_lights: u32,
    pub feed_cameras: u32,
    pub feed_ui: u32,
    /// Nanoseconds in the world plan extraction.
    pub world_ns: u64,
    /// Nanoseconds preparing the UI (canvas orders, layout, text).
    pub ui_orders_ns: u64,
    /// Nanoseconds extracting mesh objects.
    pub meshes_ns: u64,
    /// Nanoseconds extracting lights and the shadow switch.
    pub lights_ns: u64,
    /// Nanoseconds composing the UI into the world plan.
    pub compose_ns: u64,
    /// Nanoseconds inside `ui_orders_ns` syncing the UI with the world's change log.
    pub ui_sync_ns: u64,
    /// Nanoseconds inside `ui_orders_ns` refreshing the changed canvas partitions.
    pub ui_refresh_ns: u64,
    /// Nanoseconds inside `ui_orders_ns` assembling the partitions into the frame.
    pub ui_assemble_ns: u64,
}

/// The decisions of [`DisunityPrepareProfile::decision`] a prepare's own status does not say:
/// that status is 0 for full and 2 for changed.
pub(crate) const SAME: u32 = 1;
pub(crate) const UI_ONLY: u32 = 3;
pub(crate) const SCREEN: u32 = 4;

/// Rust callers receive the work counts with the same prepare's fixed-layout C record.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrepareProfile {
    pub record: DisunityPrepareProfile,
    pub ui_counts: UiRefreshCounts,
    pub ui_canvases: u32,
    pub ui_draws: u32,
    pub ui_changed: Vec<UiCanvasRefresh>,
}

/// One canvas partition refreshed or patched by a profiled prepare.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiCanvasRefresh {
    pub handle: u64,
    pub kind: &'static str,
    pub flags: u8,
    pub changed_objects: u32,
    pub draws: u32,
    pub nodes: u32,
}

impl PrepareProfile {
    /// A record of a prepare that found no usable base, or whose feed holds `changes`.
    pub(crate) fn counting(changes: &[FeedChange]) -> Self {
        let mut record = DisunityPrepareProfile::default();
        for change in changes {
            let row = match change.kind {
                ChangeKind::Object => &mut record.feed_objects,
                ChangeKind::Transform => &mut record.feed_transforms,
                ChangeKind::Renderer => &mut record.feed_renderers,
                ChangeKind::Light => &mut record.feed_lights,
                ChangeKind::Camera => &mut record.feed_cameras,
                ChangeKind::Ui => &mut record.feed_ui,
            };
            *row = row.saturating_add(1);
        }
        Self {
            record,
            ..Self::default()
        }
    }

    /// The record of a finished prepare that went the way `decision` says.
    pub(crate) fn decided(mut self, decision: u32) -> Self {
        self.record.valid = 1;
        self.record.decision = decision;
        self
    }

    /// Adds the work and time of a full or UI-only extraction.
    pub(crate) fn add_extraction(
        &mut self,
        timings: FrameTimings,
        objects: &crate::object_ids::ObjectIds,
    ) {
        self.ui_counts += timings.ui_counts;
        self.ui_canvases = u32::try_from(timings.ui_canvases).unwrap_or(u32::MAX);
        self.ui_draws = u32::try_from(timings.ui_draws).unwrap_or(u32::MAX);
        self.ui_changed = timings
            .ui_changed
            .into_iter()
            .map(|row| UiCanvasRefresh {
                handle: objects.id_of(row.root).unwrap_or(0),
                kind: row.kind,
                flags: row.flags,
                changed_objects: u32::try_from(row.changed_objects).unwrap_or(u32::MAX),
                draws: u32::try_from(row.draws).unwrap_or(u32::MAX),
                nodes: u32::try_from(row.nodes).unwrap_or(u32::MAX),
            })
            .collect();
        let record = &mut self.record;
        record.world_ns += nanoseconds(timings.world);
        record.ui_orders_ns += nanoseconds(timings.ui);
        record.ui_sync_ns += nanoseconds(timings.ui_sync);
        record.ui_refresh_ns += nanoseconds(timings.ui_refresh);
        record.ui_assemble_ns += nanoseconds(timings.ui_assemble);
        record.meshes_ns += nanoseconds(timings.meshes);
        record.lights_ns += nanoseconds(timings.lights);
    }
}

fn nanoseconds(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// Runs `work`, adding its nanoseconds to `slot` when there is one, so an unprofiled prepare
/// reads no clock.
pub(crate) fn timed_ns<T>(slot: Option<&mut u64>, work: impl FnOnce() -> T) -> T {
    let Some(slot) = slot else { return work() };
    let started = Instant::now();
    let result = work();
    *slot += nanoseconds(started.elapsed());
    result
}

/// Reads the C record and UI counts together under the session lock.
pub fn read_prepare_profile(world: u64, output: &mut PrepareProfile) -> DisunityResult {
    read(world, |s| {
        *output = s.prepare_profile.clone().unwrap_or_default();
        Ok(())
    })
}

/// Copies out the profile of the world's last prepare-from-base.
///
/// # Safety
/// `output` is writable for one record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_presentation_prepare_profile(
    world: u64,
    output: *mut DisunityPrepareProfile,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    read(world, |s| {
        // SAFETY: The caller guarantees `output` is writable for one value, and the check above rejects null.
        unsafe { *output = s.prepare_profile.clone().unwrap_or_default().record };
        Ok(())
    })
}
