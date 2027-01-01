//! Counts of the work admission and encoding do, so tests and run profiles can show what a
//! repeated encode skips. Each thread keeps its own counts in plain cells.

/// What one thread has validated and recorded since the counts were last taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EncodeStats {
    /// Operations that went through the full validation of their attachments, buffers and draws.
    pub operations_validated: usize,
    /// Operations admitted without their operation-local checks, because the same operation was
    /// admitted before against the same resources.
    pub operations_reused: usize,
    /// Draw packets checked against their pass and buffers.
    pub draws_validated: usize,
    /// Draw packets checked for freshness on a reused operation, because their packet
    /// data had not been checked before or had changed.
    pub draws_fresh_checked: usize,
    /// Draw packets on a reused operation whose packet data was already checked and
    /// reused without a freshness walk.
    pub draws_packet_reused: usize,
    /// Draws recorded one at a time into a render pass, with their pipeline, groups and streams.
    pub draws_recorded: usize,
    /// Render bundles recorded from a draw list.
    pub bundles_built: usize,
    /// Render bundles executed in a render pass.
    pub bundles_executed: usize,
    /// Render passes begun for typed work.
    pub passes_begun: usize,
    /// Render passes that could have continued the pass recorded just before them.
    pub passes_joinable: usize,
    /// Render passes that could have continued the last pass but for the work recorded between.
    pub passes_split_by_work: usize,
    /// Draw operations checked in full because their recording was never admitted before: the
    /// operation was authored this update.
    pub draw_ops_fresh: usize,
    /// Draw operations checked in full because their recording was admitted once and nothing is
    /// remembered yet.
    pub draw_ops_unremembered: usize,
    /// Draw operations checked in full because they differ from what their recording remembers.
    pub draw_ops_changed: usize,
}

#[derive(Clone, Copy)]
pub(super) enum Count {
    OperationsValidated,
    OperationsReused,
    DrawsValidated,
    DrawsFreshChecked,
    DrawsPacketReused,
    DrawsRecorded,
    BundlesBuilt,
    BundlesExecuted,
    PassesBegun,
    PassesJoinable,
    PassesSplitByWork,
    DrawsFresh,
    DrawsUnremembered,
    DrawsChanged,
}

thread_local! {
    static STATS: std::cell::Cell<EncodeStats> = const { std::cell::Cell::new(EncodeStats {
        operations_validated: 0,
        operations_reused: 0,
        draws_validated: 0,
        draws_fresh_checked: 0,
        draws_packet_reused: 0,
        draws_recorded: 0,
        bundles_built: 0,
        bundles_executed: 0,
        passes_begun: 0,
        passes_joinable: 0,
        passes_split_by_work: 0,
        draw_ops_fresh: 0,
        draw_ops_unremembered: 0,
        draw_ops_changed: 0,
    }) };
}

/// Adds `amount` to one count of this thread.
pub(super) fn add(count: Count, amount: usize) {
    let mut stats = STATS.get();
    let field = match count {
        Count::OperationsValidated => &mut stats.operations_validated,
        Count::OperationsReused => &mut stats.operations_reused,
        Count::DrawsValidated => &mut stats.draws_validated,
        Count::DrawsFreshChecked => &mut stats.draws_fresh_checked,
        Count::DrawsPacketReused => &mut stats.draws_packet_reused,
        Count::DrawsRecorded => &mut stats.draws_recorded,
        Count::BundlesBuilt => &mut stats.bundles_built,
        Count::BundlesExecuted => &mut stats.bundles_executed,
        Count::PassesBegun => &mut stats.passes_begun,
        Count::PassesJoinable => &mut stats.passes_joinable,
        Count::PassesSplitByWork => &mut stats.passes_split_by_work,
        Count::DrawsFresh => &mut stats.draw_ops_fresh,
        Count::DrawsUnremembered => &mut stats.draw_ops_unremembered,
        Count::DrawsChanged => &mut stats.draw_ops_changed,
    };
    *field += amount;
    STATS.set(stats);
}

/// The counts of this thread since the last call, which resets them.
pub fn take() -> EncodeStats {
    STATS.replace(EncodeStats::default())
}

/// Adds `stats` to this thread's counts, so a test can stand in for admission and encoding work
/// and check what a report of the counts carries.
#[cfg(any(test, feature = "test-support"))]
pub fn seed(stats: EncodeStats) {
    let mut current = STATS.get();
    current.operations_validated += stats.operations_validated;
    current.operations_reused += stats.operations_reused;
    current.draws_validated += stats.draws_validated;
    current.draws_fresh_checked += stats.draws_fresh_checked;
    current.draws_packet_reused += stats.draws_packet_reused;
    current.draws_recorded += stats.draws_recorded;
    current.bundles_built += stats.bundles_built;
    current.bundles_executed += stats.bundles_executed;
    current.passes_begun += stats.passes_begun;
    current.passes_joinable += stats.passes_joinable;
    current.passes_split_by_work += stats.passes_split_by_work;
    current.draw_ops_fresh += stats.draw_ops_fresh;
    current.draw_ops_unremembered += stats.draw_ops_unremembered;
    current.draw_ops_changed += stats.draw_ops_changed;
    STATS.set(current);
}

/// The render-pass set calls one thread has recorded or skipped since the counts were last taken.
/// A call is skipped when the pass already holds the value it would set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetStats {
    /// Set calls recorded into a pass: pipelines, groups, streams, indices and pass state.
    pub recorded: usize,
    /// Set calls left out because the pass already held the value.
    pub skipped: usize,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static SETS: std::cell::Cell<SetStats> = const { std::cell::Cell::new(SetStats {
        recorded: 0,
        skipped: 0,
    }) };
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn add_set(skipped: bool) {
    let mut stats = SETS.get();
    if skipped {
        stats.skipped += 1;
    } else {
        stats.recorded += 1;
    }
    SETS.set(stats);
}

#[cfg(not(any(test, feature = "test-support")))]
#[inline(always)]
pub(super) fn add_set(_: bool) {}

/// The set-call counts of this thread since the last call, which resets them.
#[cfg(any(test, feature = "test-support"))]
pub fn take_sets() -> SetStats {
    SETS.replace(SetStats::default())
}

/// Whether this thread records every set call of every draw, as a reference recording to compare
/// the pixels of the skipping one with.
#[cfg(any(test, feature = "test-support"))]
pub fn record_full_state(full: bool) {
    FULL_STATE.set(full);
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static FULL_STATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn full_state() -> bool {
    FULL_STATE.get()
}

#[cfg(not(any(test, feature = "test-support")))]
#[inline]
pub(super) fn full_state() -> bool {
    false
}
