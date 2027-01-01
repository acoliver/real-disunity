//! Optional CPU measurements for the ordered offscreen builder.

use std::cell::Cell;
use std::time::{Duration, Instant};

use super::frame::DrawList;

/// The caller's kind of offscreen work. Both kinds use the same builder and retained list book.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum BuildKind {
    #[default]
    Ordinary,
    Sync,
}

impl BuildKind {
    /// The place of this kind among the per-kind state the builder retains.
    pub(super) fn slot(self) -> usize {
        match self {
            Self::Ordinary => 0,
            Self::Sync => 1,
        }
    }
}

/// The producer of a draw list, as identified by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListPlanKind {
    Renderer,
    Mesh,
}

/// Sparse retained-record identities within the original segment that recovery compacted.
#[derive(Clone, Copy)]
pub struct RecordSlots<'a> {
    /// Number of records in the original segment before recovery removed any.
    pub original_len: usize,
    /// Original segment ordinals aligned with the offered compacted frame.
    pub ordinals: &'a [usize],
}

/// Build identity and optional replay tally, independent of CPU spans so recovery can keep its
/// existing timing scope.
#[derive(Clone, Copy, Default)]
pub struct BuildOffer<'a> {
    pub kind: BuildKind,
    /// Whole-frame index represented by the first record of this build.
    pub record_offset: usize,
    /// Original record identities for a compacted synchronous retry.
    pub record_slots: Option<RecordSlots<'a>>,
    /// Retain selections across this segment; the caller must finish the global frame afterward.
    pub retain_selections: bool,
    /// Receives the tally of the final counted build. Refusals leave it untouched.
    pub replay: Option<&'a Cell<ReplayMetrics>>,
}

/// List replay outcomes of a finished build. Eligible includes hits and all misses except disabled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplayMetrics {
    pub eligible: usize,
    pub disabled: usize,
    pub missing_none: usize,
    pub missing_ordinary: usize,
    pub missing_sync: usize,
    /// Lists whose stamp matched and whose effects on the build's shared state could not be
    /// applied again: the sum of the three counters that follow.
    pub effects: usize,
    /// A re-import of a texture or buffer the list imported gave another allocation.
    pub effects_imports: usize,
    /// An allocation the list touched had other writes or versions than when it was planned.
    pub effects_tracker: usize,
    /// The constants plan would place the list's blocks elsewhere.
    pub effects_constants: usize,
    /// Lists whose stamp differs from the frame's list: the sum of the three counters that
    /// follow.
    pub stamp_list: usize,
    /// The record is not a draw list, or its camera UI, target, raster, front face or number of
    /// draws differ.
    pub stamp_list_shape: usize,
    /// The draws are as many but one differs in renderer, slot, material override, pass or
    /// instances, which includes a reordering.
    pub stamp_list_draws: usize,
    /// Shape and draws agree and values differ that more than constants read.
    pub stamp_list_values: usize,
    /// A global value or binding the list reads differs.
    pub stamp_globals_reads: usize,
    /// Only constants differ, and a later validation check refused the list.
    pub stamp_globals_rest: usize,
    /// The list has no plan for repacking its constants.
    pub stamp_globals_no_plan: usize,
    /// A block refused its planned repack.
    pub stamp_globals_repack: usize,
    /// The repacked list's effects could not be applied.
    pub stamp_globals_effects: usize,
    /// Global-state diffs computed while validating this build's retained lists.
    pub global_diffs: usize,
    pub stamp_globals: usize,
    pub stamp_state_names: usize,
    pub stamp_record: usize,
    pub stamp_draws: usize,
    pub stamp_world: usize,
    /// Hits whose retained operation was kept and only constants that read changed values were
    /// packed again, those of globals or of the draws' per-draw values, property blocks,
    /// materials and view. Counted within `eligible`, not as a miss.
    pub repacked: usize,
}

/// Additive measurements for a caller's offered build.
/// `plan` includes `pack_constants`; the caller excludes it when reporting exclusive time.
#[derive(Default)]
pub struct BuildMetrics {
    pub replay: Cell<ReplayMetrics>,
    pub targets: Cell<Duration>,
    pub plan: Cell<Duration>,
    pub pack_constants: Cell<Duration>,
    pub upload: Cell<Duration>,
    /// Time spent planning classified lists, including the replay check but excluding packing.
    pub renderer_list_plan_ns: Cell<Duration>,
    pub mesh_list_plan_ns: Cell<Duration>,
    /// Classified attempts after replay misses, including attempts that fail.
    pub renderer_list_plan_calls: Cell<usize>,
    pub mesh_list_plan_calls: Cell<usize>,
    /// Play supplies this only for the initial offer. Recovery uses fresh metrics without it.
    /// Return `None` to leave a list in the unattributed part of the plan.
    pub list_plan_classifier: Option<fn(&DrawList) -> Option<ListPlanKind>>,
    pub finish: Cell<Duration>,
    pub camera_passes: Cell<usize>,
    pub planned_draws: Cell<usize>,
    /// Material/global keyword sets prepared for draws.
    pub material_preparations: Cell<usize>,
    pub uniform_blocks_packed: Cell<usize>,
    pub bytes_packed: Cell<usize>,
    pub pipeline_prototype_hits: Cell<usize>,
    pub pipeline_prototype_misses: Cell<usize>,
    pub descriptions_rebuilt: Cell<usize>,
    pub descriptions_reused: Cell<usize>,
    /// Frame records planned from their inputs; a replayed list does not count.
    pub records_planned: Cell<usize>,
    /// Frame records that are draw lists replayed whole, without planning them again.
    pub records_reused: Cell<usize>,
    /// Draws planned from their inputs; draws inside a replayed list do not count.
    pub draws_planned: Cell<usize>,
    /// Individual state and binding comparisons during selection validation.
    #[cfg(feature = "test-support")]
    pub selection_read_comparisons: Cell<usize>,
    /// Full binding-plan application attempts; retained binding replays do not count.
    #[cfg(feature = "test-support")]
    pub draw_plans_applied: Cell<usize>,
    /// Sampler-state resolutions merged from per-texture read descriptions, however the draw
    /// reached them: a full application or a retained rebind. A warm frame whose sampler inputs
    /// did not change resolves none.
    #[cfg(feature = "test-support")]
    pub sampler_states_merged: Cell<usize>,
    #[cfg(feature = "test-support")]
    pub geometry_registrations: Cell<usize>,
    #[cfg(feature = "test-support")]
    pub geometry_view_requests: Cell<usize>,
    #[cfg(feature = "test-support")]
    pub constant_hashes: Cell<usize>,
    #[cfg(feature = "test-support")]
    pub constant_placements: Cell<usize>,
    #[cfg(feature = "test-support")]
    pub pipeline_key_hashes: Cell<usize>,
    /// Owned pipeline shapes built for key lookups; a request that matches a held shape in
    /// place builds none.
    #[cfg(feature = "test-support")]
    pub pipeline_shapes_built: Cell<usize>,
    /// Draw geometries cloned to look up or make a checked draw; a draw that hits builds none.
    #[cfg(feature = "test-support")]
    pub draw_geometry_clones: Cell<usize>,
}

impl BuildMetrics {
    pub(super) fn record_list_plan(
        &self,
        kind: ListPlanKind,
        elapsed: Duration,
        packing: Duration,
    ) {
        let (time, calls) = match kind {
            ListPlanKind::Renderer => (&self.renderer_list_plan_ns, &self.renderer_list_plan_calls),
            ListPlanKind::Mesh => (&self.mesh_list_plan_ns, &self.mesh_list_plan_calls),
        };
        time.set(time.get() + elapsed.saturating_sub(packing));
        calls.set(calls.get() + 1);
    }
}

/// Times the replay decision and records elapsed time only when a miss starts list building.
pub(super) struct ListPlanSpan<'a> {
    metrics: &'a BuildMetrics,
    kind: ListPlanKind,
    started: Instant,
    packing_before: Duration,
}

impl<'a> ListPlanSpan<'a> {
    pub(super) fn start(metrics: &'a BuildMetrics, kind: ListPlanKind) -> Self {
        Self {
            metrics,
            kind,
            started: Instant::now(),
            packing_before: metrics.pack_constants.get(),
        }
    }

    pub(super) fn finish_on_miss(self) {
        let elapsed = self.started.elapsed();
        let packing = self
            .metrics
            .pack_constants
            .get()
            .saturating_sub(self.packing_before);
        self.metrics.record_list_plan(self.kind, elapsed, packing);
    }
}

/// Each hot-path span accumulates in place instead of emitting one profiler row per block.
pub(super) struct BuildSpan<'a>(Option<(&'a Cell<Duration>, Instant)>);

impl<'a> BuildSpan<'a> {
    pub(super) fn start(time: Option<&'a Cell<Duration>>) -> Self {
        Self(time.map(|time| (time, Instant::now())))
    }
}

impl Drop for BuildSpan<'_> {
    fn drop(&mut self) {
        if let Some((time, start)) = self.0 {
            time.set(time.get() + start.elapsed());
        }
    }
}

#[cfg(test)]
#[path = "build_metrics_test.rs"]
mod tests;
