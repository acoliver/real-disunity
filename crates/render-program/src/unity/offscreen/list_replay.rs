//! Whole-list replay: a draw list whose inputs and effects are those of the build
//! before is not planned or finished again. Its finished operation and its effects on the build
//! come from the entry the last build kept, after the entry has been proved equal to a cold
//! build of the list.
//!
//! Planning a list stays the one path that makes an entry. A list that is not replayed is planned
//! from its inputs, and a build that may replay keeps what planning it left for the next.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use worldrunner_render_gpu::submission::FrameLease;
use worldrunner_render_post::contracts::{AllocationKey, TypedOperation, TypedWork};

use crate::ids::ShaderId;
use crate::stats::Counters;

use super::build_metrics::{BuildKind, BuildOffer, ReplayMetrics};
use super::constants_plan::{Segment, Tail};
use super::counts::DrawCounts;
use super::error::OffscreenError;
use super::frame::{GlobalState, OffscreenFrame, Record};
use super::list_effects::{Closed, Effects, EffectsRefusal};
use super::list_globals::GlobalReads;
use super::list_repack::{Reach, RepackLog, RepackPlan};
use super::list_stamp::{
    Env, Interned, ListMismatch, ListStamp, Refreshed, StampMismatch, Verdict,
};
use super::list_steps;
use super::plan::{ProgramEntry, Services};
use super::retire::Retirement;
use super::steps::{Globals, Step};

/// What a build does with the lists it plans.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ListMode {
    /// Plans every list and keeps nothing: a terminal capture or a build with taps.
    Off,
    /// Plans every list and discards the resulting operations after diagnosis.
    Check,
    /// Plans every list and keeps what planning left.
    Capture,
    /// Replays the lists that replay and plans the rest, keeping what planning them left.
    Replay,
}

impl ListMode {
    fn retains_lists(self) -> bool {
        matches!(self, Self::Capture | Self::Replay)
    }
}

/// What the last build kept of one list.
pub(super) struct ListEntry {
    stamp: ListStamp,
    effects: Effects,
    operation: TypedOperation,
    draws: usize,
    /// The constants buffers the operation binds, as (chunk, allocation key).
    constants: Vec<(usize, AllocationKey)>,
    /// What packs the constants a global value can change, when the list's reads are named.
    repack: Option<RepackPlan>,
}

/// What a list replayed under other values holds in place of what it was planned with.
pub(super) struct Repacked {
    segment: Segment,
    globals: Arc<GlobalState>,
    /// The list and draw inputs, when values of those differ.
    refreshed: Option<Refreshed>,
}

impl ListEntry {
    fn adopt(&mut self, repacked: Repacked) {
        self.stamp.adopt_globals(repacked.globals);
        if let Some(refreshed) = repacked.refreshed {
            self.stamp.adopt_values(refreshed);
        }
        self.effects.adopt_segment(repacked.segment);
    }
}

/// The lists the last build of one kind kept, by record index.
#[derive(Default)]
pub(super) struct Book {
    /// Whether a build of the book's kind has published, even an empty set of lists.
    published: bool,
    slots: Vec<Option<ListEntry>>,
    /// Ordinary draw-list positions, including lists that could not be retained.
    positions: Vec<usize>,
}

impl Book {
    fn entry(&self, index: usize) -> Option<&ListEntry> {
        self.slots.get(index)?.as_ref()
    }
}

/// The lists the last successful build of each kind kept, for the arena it ran in. A synchronous
/// segment keeps its own book, so it never displaces the ordinary frame's lists.
#[derive(Default)]
pub(super) struct ListBook {
    lease: Option<FrameLease>,
    books: [Book; 2],
    /// Frees the entries a publication or another arena replaces, off the thread that builds.
    retired: Retirement<Vec<Option<ListEntry>>>,
}

impl ListBook {
    /// Forgets the entries of another arena, whose allocations this arena does not have.
    pub(super) fn begin(&mut self, lease: &FrameLease) {
        if !self.lease.as_ref().is_some_and(|old| old.same_owner(lease)) {
            self.lease = Some(lease.clone());
            for book in std::mem::take(&mut self.books) {
                self.retire(book.slots);
            }
        }
    }

    /// Hands `slots` to the freeing thread unless every entry was taken from it.
    fn retire(&mut self, slots: Vec<Option<ListEntry>>) {
        if slots.iter().any(Option::is_some) {
            self.retired.retire(slots);
        }
    }

    /// The batches of replaced entries handed to the freeing thread.
    #[cfg(test)]
    pub(super) fn retired_batches(&self) -> usize {
        self.retired.retired
    }

    /// Replaced shaders can affect skipped draws that never produced a program entry.
    pub(super) fn invalidate_shader(&mut self, shader: ShaderId) {
        for slot in self.books.iter_mut().flat_map(|book| &mut book.slots) {
            if slot
                .as_ref()
                .is_some_and(|entry| entry.stamp.names_shader(shader))
            {
                *slot = None;
            }
        }
    }

    fn book(&self, kind: BuildKind) -> &Book {
        &self.books[kind.slot()]
    }

    /// The lists both books hold.
    #[cfg(test)]
    pub(super) fn retained_entries(&self) -> usize {
        self.books
            .iter()
            .flat_map(|book| &book.slots)
            .flatten()
            .count()
    }

    /// Keeps the lists a build that succeeded replayed and planned, finished as
    /// `operations[uploads..]`, and no others. The build's kind chooses the book it replaces.
    pub(super) fn publish(
        &mut self,
        build: ListBuild,
        (offer, counters): (BuildOffer<'_>, &Counters),
        (operations, uploads): (&[TypedOperation], usize),
        (constants, records): (&[AllocationKey], usize),
    ) {
        build.count(counters, offer.replay);
        if !build.mode.retains_lists() {
            return;
        }
        let book = &mut self.books[offer.kind.slot()];
        let mut next: Vec<Option<ListEntry>> = (0..records).map(|_| None).collect();
        for (previous, current) in build.replayed {
            next[current] = book.slots[previous].take();
        }
        for (current, repacked) in build.repacked {
            if let Some(entry) = next[current].as_mut() {
                entry.adopt(repacked);
            }
        }
        for kept in build.captured {
            let operation = operations[uploads + kept.step].clone();
            let used = constants
                .iter()
                .enumerate()
                .filter(|(_, key)| {
                    operation
                        .buffers
                        .iter()
                        .any(|read| read.view.allocation() == **key)
                })
                .map(|(chunk, key)| (chunk, *key))
                .collect();
            next[kept.index] = Some(ListEntry {
                stamp: kept.stamp,
                effects: kept.effects,
                operation,
                draws: kept.draws,
                constants: used,
                repack: kept.repack,
            });
        }
        book.positions = build.positions;
        let replaced = std::mem::replace(&mut book.slots, next);
        book.published = true;
        self.retire(replaced);
    }
}

/// A list planned in this build, waiting for its finished operation.
struct Kept {
    index: usize,
    step: usize,
    stamp: ListStamp,
    effects: Effects,
    draws: usize,
    repack: Option<RepackPlan>,
}

/// What one build replayed and planned of its lists.
pub(super) struct ListBuild {
    mode: ListMode,
    kind: BuildKind,
    interned: Interned,
    positions: Vec<usize>,
    replayed: Vec<(usize, usize)>,
    /// The replayed lists, by their record index, whose constants were packed again.
    repacked: Vec<(usize, Repacked)>,
    /// The constants of the list being planned that a global value can change.
    pub(super) repack: RepackLog,
    replayed_draws: usize,
    /// The lists planned from their inputs.
    built: usize,
    misses: Option<ReplayMetrics>,
    captured: Vec<Kept>,
}

impl ListBuild {
    pub(super) fn for_frame(mode: ListMode, offer: BuildOffer<'_>, frame: &OffscreenFrame) -> Self {
        let mut build = Self::new(mode, offer.kind, offer.replay.is_some());
        if mode.retains_lists() && offer.kind == BuildKind::Ordinary {
            for (index, record) in frame.records.iter().enumerate() {
                if matches!(record, Record::Draws(_)) {
                    build.positions.push(index);
                }
            }
        }
        build
    }

    // Equal-length ordinary sequences pair once in draw order, even across holes in the book.
    // A segment or changed list count has no such correspondence. Keep exact-slot lookup there.
    fn previous(&self, book: &Book, index: usize) -> usize {
        if self.positions.len() == book.positions.len() && !self.positions.is_empty() {
            book.positions[self.built + self.replayed.len()]
        } else {
            index
        }
    }

    fn new(mode: ListMode, kind: BuildKind, measured: bool) -> Self {
        Self {
            mode,
            kind,
            interned: Interned::default(),
            positions: Vec::new(),
            replayed: Vec::new(),
            repacked: Vec::new(),
            repack: RepackLog::default(),
            replayed_draws: 0,
            built: 0,
            misses: measured.then(ReplayMetrics::default),
            captured: Vec::new(),
        }
    }

    pub(super) fn kind(&self) -> BuildKind {
        self.kind
    }

    /// The lists and draws replayed.
    pub(super) fn replayed_counts(&self) -> (usize, usize) {
        (self.replayed.len(), self.replayed_draws)
    }

    /// Counts what the finished build replayed and planned, excluding diagnostic checks.
    pub(super) fn count(&self, counters: &Counters, measured: Option<&Cell<ReplayMetrics>>) {
        if self.mode == ListMode::Check {
            return;
        }
        counters.lists_built(self.built);
        counters.lists_replayed(self.replayed.len(), self.replayed_draws);
        if let (Some(measured), Some(mut counts)) = (measured, self.misses) {
            counts.eligible = self.built + self.replayed.len() - counts.disabled;
            measured.set(counts);
        }
    }

    fn repacked(&mut self) {
        if let Some(counts) = &mut self.misses {
            counts.repacked += 1;
        }
    }

    fn miss(&mut self, why: ReplayMiss) {
        let Some(counts) = &mut self.misses else {
            return;
        };
        let field = match why {
            ReplayMiss::Disabled => &mut counts.disabled,
            ReplayMiss::Missing(None) => &mut counts.missing_none,
            ReplayMiss::Missing(Some(BuildKind::Ordinary)) => &mut counts.missing_ordinary,
            ReplayMiss::Missing(Some(BuildKind::Sync)) => &mut counts.missing_sync,
            ReplayMiss::Effects(why) => {
                counts.effects += 1;
                match why {
                    EffectsRefusal::Imports => &mut counts.effects_imports,
                    EffectsRefusal::Tracker => &mut counts.effects_tracker,
                    EffectsRefusal::Constants => &mut counts.effects_constants,
                }
            }
            ReplayMiss::Stamp(why) => match why {
                StampMismatch::List(why) => {
                    counts.stamp_list += 1;
                    match why {
                        ListMismatch::Shape => &mut counts.stamp_list_shape,
                        ListMismatch::Draws => &mut counts.stamp_list_draws,
                        ListMismatch::Values => &mut counts.stamp_list_values,
                    }
                }
                StampMismatch::Globals => &mut counts.stamp_globals,
                StampMismatch::StateNames => &mut counts.stamp_state_names,
                StampMismatch::Record => &mut counts.stamp_record,
                StampMismatch::Draws => &mut counts.stamp_draws,
                StampMismatch::World => &mut counts.stamp_world,
            },
        };
        *field += 1;
    }
}

#[derive(Clone, Copy)]
enum ReplayMiss {
    Disabled,
    Missing(Option<BuildKind>),
    Stamp(StampMismatch),
    Effects(EffectsRefusal),
}

/// A list replayed: the operation the build before finished, and the constants buffers its bind
/// groups name.
pub(super) struct Replayed {
    operation: TypedOperation,
    pub(super) draws: usize,
    constants: Vec<(usize, AllocationKey)>,
}

impl Replayed {
    /// Whether a constants buffer the operation binds is not the one `buffers` now holds for its
    /// chunk, so the operation would bind a buffer this build does not fill.
    pub(super) fn is_stale(&self, buffers: &[AllocationKey]) -> bool {
        self.constants
            .iter()
            .any(|(chunk, key)| buffers.get(*chunk) != Some(key))
    }

    pub(super) fn into_operation(self) -> TypedOperation {
        self.operation
    }
}

/// The counts and names a list adds are planned apart from the build's and then merged in, so a
/// planned list and a replayed one add the same.
struct Scope {
    counts: DrawCounts,
    missing: BTreeSet<String>,
    start: (usize, usize),
}

impl Scope {
    fn open(svc: &mut Services<'_>) -> Self {
        svc.journal.start();
        Self {
            counts: std::mem::take(&mut *svc.counts),
            missing: std::mem::take(&mut *svc.missing),
            start: svc.constants.start_segment(),
        }
    }

    fn close(self, svc: &mut Services<'_>) -> Closed {
        let counts = std::mem::replace(&mut *svc.counts, self.counts);
        let missing = std::mem::replace(&mut *svc.missing, self.missing);
        svc.counts.absorb(&counts);
        svc.missing.extend(missing.iter().cloned());
        Closed {
            counts,
            missing,
            events: svc.journal.stop(),
            segment: svc.constants.finish_segment(self.start),
        }
    }
}

/// The step of the list `record` holds, replayed from the build before when it would come out
/// equal, and `None` when it would not.
pub(super) fn replay(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    (index, record): (usize, &Record),
    globals: Globals<'_>,
) -> Option<Step> {
    if !matches!(record, Record::Draws(_)) {
        return None;
    }
    let (previous, entry, repacked) = match replay_entry(svc, frame, (index, record), globals) {
        Ok(entry) => entry,
        Err(why) => {
            svc.lists.miss(why);
            return None;
        }
    };
    // Publication carries the original entry forward. Rebind its clone on every hit,
    // including the build immediately after a move.
    let mut operation = entry.operation.clone();
    let TypedWork::Draws { pass, .. } = &mut operation.work else {
        unreachable!("only draw passes are retained")
    };
    operation.id.occurrence = u32::try_from(index).unwrap_or(u32::MAX);
    pass.id = operation.id;
    svc.lists.replayed.push((previous, index));
    if let Some(repacked) = repacked {
        svc.lists.repacked.push((index, repacked));
        svc.lists.repacked();
    }
    svc.lists.replayed_draws += entry.draws;
    Some(Step::Replay(Box::new(Replayed {
        operation,
        draws: entry.draws,
        constants: entry.constants.clone(),
    })))
}

fn replay_entry<'a>(
    svc: &mut Services<'a>,
    frame: &OffscreenFrame,
    (index, record): (usize, &Record),
    globals: Globals<'_>,
) -> Result<(usize, &'a ListEntry, Option<Repacked>), ReplayMiss> {
    if svc.lists.mode != ListMode::Replay {
        return Err(ReplayMiss::Disabled);
    }
    let lists = svc.list_book.ok_or(ReplayMiss::Missing(None))?;
    let book = lists.book(svc.lists.kind);
    let previous = svc.lists.previous(book, index);
    let entry = book.entry(previous).ok_or(ReplayMiss::Missing(
        book.published.then_some(svc.lists.kind),
    ))?;
    let env = Env {
        frame,
        textures: svc.textures,
        meshes: svc.meshes,
        programs: &*svc.programs,
        state_names: svc.selection_inputs.state_names().len(),
    };
    let verdict = entry
        .stamp
        .validate(&env, &mut svc.lists.interned, (record, globals.source))
        .map_err(ReplayMiss::Stamp)?;
    let repacked = match verdict {
        Verdict::Exact => None,
        Verdict::Repack => Some(repack(
            svc,
            frame,
            entry,
            (record, globals),
            Reach::Globals,
        )?),
        Verdict::RepackValues => Some(repack(svc, frame, entry, (record, globals), Reach::Draws)?),
    };
    let applied = match &repacked {
        Some(repacked) => entry.effects.apply_with(svc, &repacked.segment),
        None => entry.effects.apply(svc),
    };
    if let Err(refusal) = applied {
        // A repacked list whose constants do not land as they did is a miss of what it was
        // repacked for.
        return Err(match verdict {
            Verdict::Exact => ReplayMiss::Effects(refusal),
            Verdict::Repack => ReplayMiss::Stamp(StampMismatch::Globals),
            Verdict::RepackValues => ReplayMiss::Stamp(StampMismatch::Draws),
        });
    }
    Ok((previous, entry, repacked))
}

/// The constants `entry` pushed, packed again under the values in force. `reach` tells which
/// blocks can differ.
fn repack(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    entry: &ListEntry,
    (record, globals): (&Record, Globals<'_>),
    reach: Reach,
) -> Result<Repacked, ReplayMiss> {
    let refused = || {
        ReplayMiss::Stamp(match reach {
            Reach::Globals => StampMismatch::Globals,
            Reach::Draws => StampMismatch::Draws,
        })
    };
    let Record::Draws(list) = record else {
        return Err(refused());
    };
    let segment = entry
        .repack
        .as_ref()
        .and_then(|plan| {
            let held = (entry.effects.segment(), reach);
            plan.segment(svc, frame, (list, globals), held)
        })
        .ok_or_else(refused)?;
    let refreshed = match reach {
        Reach::Globals => None,
        Reach::Draws => {
            let env = Env {
                frame,
                textures: svc.textures,
                meshes: svc.meshes,
                programs: &*svc.programs,
                state_names: svc.selection_inputs.state_names().len(),
            };
            Some(
                entry
                    .stamp
                    .refresh(&env, &mut svc.lists.interned, list)
                    .ok_or_else(refused)?,
            )
        }
    };
    Ok(Repacked {
        segment,
        globals: svc.lists.interned.globals(globals.source),
        refreshed,
    })
}

/// Plans the list `record` holds, and keeps what planning it left when the build keeps lists.
/// `step` is the place the list's step takes among the build's.
pub(super) fn build(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    (index, record): (usize, &Record),
    (globals, step): (Globals<'_>, usize),
) -> Result<Step, OffscreenError> {
    let Record::Draws(list) = record else {
        return Err(OffscreenError::Unknown("a draw list".to_owned()));
    };
    let retains = svc.lists.mode.retains_lists();
    // Where the plan ended after this list last build, taken before the list is counted as planned.
    let previous_end = retains.then(|| previous_end(svc, index)).flatten();
    svc.lists.built += 1;
    // An empty list reads no globals. Only an actual skipped item makes coverage incomplete.
    let mut reads = GlobalReads::capture(retains);
    if !retains {
        return list_steps::list_step(svc, frame, index, globals, list, &mut reads);
    }
    svc.lists.repack.start(true);
    let scope = Scope::open(svc);
    let planned = list_steps::list_step(svc, frame, index, globals, list, &mut reads);
    let mut closed = scope.close(svc);
    svc.constants.stabilize(&mut closed.segment, previous_end);
    // The log is spent whether or not the list is kept, so later pushes are not noted.
    let repack = svc.lists.repack.finish(closed.segment.pushes());
    let planned = planned?;
    if let Step::Camera { draws, .. } = &planned {
        keep(
            svc,
            frame,
            (index, record, globals),
            (step, draws.clone()),
            (closed, reads, repack),
        );
    }
    Ok(planned)
}

/// Where the constants plan ended after the list the build before kept in the place of the list at
/// `index`.
fn previous_end(svc: &Services<'_>, index: usize) -> Option<Tail> {
    let book = svc.list_book?.book(svc.lists.kind);
    let entry = book.entry(svc.lists.previous(book, index))?;
    entry.effects.segment().end()
}

/// Keeps the list just planned, including the dependencies of draws it left out.
fn keep(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    (index, record, globals): (usize, &Record, Globals<'_>),
    (step, draws): (usize, Range<usize>),
    (closed, reads, repack): (Closed, GlobalReads, Option<RepackPlan>),
) {
    let global_reads = if closed.complete() {
        reads
    } else {
        GlobalReads::All
    };
    let repack = repack.filter(|_| global_reads.is_named());
    let programs = programs_of(svc, &draws);
    let env = Env {
        frame,
        textures: svc.textures,
        meshes: svc.meshes,
        programs: &*svc.programs,
        state_names: svc.selection_inputs.state_names().len(),
    };
    let Some(stamp) = ListStamp::capture(
        &env,
        &mut svc.lists.interned,
        (record, globals.source),
        programs,
        global_reads,
    ) else {
        return;
    };
    let effects = Effects::capture(svc, closed);
    svc.lists.captured.push(Kept {
        index,
        step,
        stamp,
        effects,
        draws: draws.len(),
        repack,
    });
}

/// The programs the planned `draws` use, each once.
fn programs_of(svc: &Services<'_>, draws: &Range<usize>) -> Vec<Arc<ProgramEntry>> {
    let mut programs: Vec<Arc<ProgramEntry>> = Vec::new();
    for draw in &svc.draws.camera[draws.clone()] {
        let entry = &svc.draws.plan(draw.plan).entry;
        if !programs.iter().any(|held| Arc::ptr_eq(held, entry)) {
            programs.push(Arc::clone(entry));
        }
    }
    programs
}

#[cfg(test)]
mod tests {
    use super::{BuildKind, Counters, ListBuild, ListMode};

    fn lists(mode: ListMode, built: usize, replayed_draws: &[usize]) -> ListBuild {
        let mut tally = ListBuild::new(mode, BuildKind::Ordinary, false);
        tally.built = built;
        tally
            .replayed
            .extend((0..replayed_draws.len()).map(|i| (i, i)));
        tally.replayed_draws = replayed_draws.iter().sum();
        tally
    }

    fn totals(counters: &Counters) -> (u64, u64, u64) {
        let stats = counters.snapshot();
        (
            stats.lists_built,
            stats.lists_replayed,
            stats.draws_replayed,
        )
    }

    #[test]
    fn successful_checks_do_not_count_toward_recovery_build() {
        let counters = Counters::default();
        lists(ListMode::Replay, 5, &[3, 4]).count(&counters, None);
        let before = totals(&counters);

        lists(ListMode::Check, 2, &[]).count(&counters, None);
        let after_one = totals(&counters);
        lists(ListMode::Check, 4, &[]).count(&counters, None);
        let after_two = totals(&counters);

        lists(ListMode::Replay, 3, &[5]).count(&counters, None);
        let recovered = totals(&counters);
        lists(ListMode::Off, 2, &[]).count(&counters, None);
        let nonretained = totals(&counters);

        assert_eq!(
            [before, after_one, after_two, recovered, nonretained],
            [(5, 2, 7), (5, 2, 7), (5, 2, 7), (8, 3, 12), (10, 3, 12)]
        );
    }

    #[test]
    fn successful_capture_retry_counts_rebuilt_lists() {
        let counters = Counters::default();
        lists(ListMode::Replay, 3, &[2]).count(&counters, None);

        // A stale attempt never reaches the tally. The successful retry rebuilds every list.
        lists(ListMode::Capture, 4, &[]).count(&counters, None);
        assert_eq!(totals(&counters), (7, 1, 2));
    }
}

#[cfg(test)]
mod replay_metrics_test {
    use std::cell::Cell;

    use super::{
        BuildKind, Counters, EffectsRefusal, ListBuild, ListMode, ReplayMetrics, ReplayMiss,
    };

    #[test]
    fn replay_metrics_effects_refusals_split_by_reason_and_sum_to_the_total() {
        let counters = Counters::default();
        let measured = Cell::default();
        let mut build = ListBuild::new(ListMode::Replay, BuildKind::Ordinary, true);
        build.built = 4;
        for why in [
            EffectsRefusal::Imports,
            EffectsRefusal::Tracker,
            EffectsRefusal::Tracker,
            EffectsRefusal::Constants,
        ] {
            build.miss(ReplayMiss::Effects(why));
        }
        build.count(&counters, Some(&measured));
        let counts = measured.get();
        assert_eq!(
            counts,
            ReplayMetrics {
                eligible: 4,
                effects: 4,
                effects_imports: 1,
                effects_tracker: 2,
                effects_constants: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            counts.effects,
            counts.effects_imports + counts.effects_tracker + counts.effects_constants
        );
    }

    #[test]
    fn replay_metrics_capture_retry_counts_only_final_disabled_lists() {
        let counters = Counters::default();
        let measured = Cell::default();
        let mut stale = ListBuild::new(ListMode::Replay, BuildKind::Ordinary, true);
        stale.replayed.push((0, 0));
        stale.miss(ReplayMiss::Effects(EffectsRefusal::Tracker));
        // A stale attempt is discarded without counting; its capture retry starts a fresh tally.
        let mut retry = ListBuild::new(ListMode::Capture, BuildKind::Ordinary, true);
        retry.built = 2;
        retry.miss(ReplayMiss::Disabled);
        retry.miss(ReplayMiss::Disabled);
        retry.count(&counters, Some(&measured));
        let totals = counters.snapshot();
        assert_eq!((totals.lists_built, totals.lists_replayed), (2, 0));
        assert_eq!(
            measured.get(),
            ReplayMetrics {
                disabled: 2,
                ..Default::default()
            }
        );
    }
}
