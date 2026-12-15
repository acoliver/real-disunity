//! Optional CPU measurements for the ordered offscreen builder.

use std::cell::Cell;
use std::time::{Duration, Instant};

/// The caller's kind of offscreen work. Both kinds use the same builder and retained list book.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum BuildKind {
    #[default]
    Ordinary,
    Sync,
}

/// Build identity and optional replay tally, independent of CPU spans so recovery can keep its
/// existing timing scope.
#[derive(Clone, Copy, Default)]
pub struct BuildOffer<'a> {
    pub kind: BuildKind,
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
    pub effects: usize,
    pub stamp_list: usize,
    pub stamp_globals: usize,
    pub stamp_state_names: usize,
    pub stamp_record: usize,
    pub stamp_draws: usize,
    pub stamp_world: usize,
}

/// Additive measurements for a caller's build, including any refusal probes and rebuilds.
/// `plan` includes `pack_constants`; the caller excludes it when reporting exclusive time.
#[derive(Default)]
pub struct BuildMetrics {
    pub replay: Cell<ReplayMetrics>,
    pub targets: Cell<Duration>,
    pub plan: Cell<Duration>,
    pub pack_constants: Cell<Duration>,
    pub upload: Cell<Duration>,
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
