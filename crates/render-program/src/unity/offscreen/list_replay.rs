//! Whole-list replay: a draw list whose inputs and place in the frame are those of the build
//! before is not planned or finished again. Its finished operation and its effects on the build
//! come from the entry the last build kept, after the entry has been proved equal to a cold
//! build of the list.
//!
//! Planning a list stays the one path that makes an entry. A list that is not replayed is planned
//! from its inputs, and a build that may replay keeps what planning it left for the next.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use worldrunner_render_gpu::submission::FrameLease;
use worldrunner_render_post::contracts::{AllocationKey, TypedOperation};

use crate::stats::Counters;

use super::counts::DrawCounts;
use super::error::OffscreenError;
use super::frame::{Instances, OffscreenFrame, Record};
use super::list_effects::{Closed, Effects};
use super::list_stamp::{Env, Interned, ListStamp};
use super::list_steps;
use super::plan::{ProgramEntry, Services};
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
}

/// The lists the last successful build kept, by record index, for the arena it ran in.
#[derive(Default)]
pub(super) struct ListBook {
    lease: Option<FrameLease>,
    slots: Vec<Option<ListEntry>>,
}

impl ListBook {
    /// Forgets the entries of another arena, whose allocations this arena does not have.
    pub(super) fn begin(&mut self, lease: &FrameLease) {
        if !self.lease.as_ref().is_some_and(|old| old.same_owner(lease)) {
            *self = Self {
                lease: Some(lease.clone()),
                slots: Vec::new(),
            };
        }
    }

    fn entry(&self, index: usize) -> Option<&ListEntry> {
        self.slots.get(index)?.as_ref()
    }

    /// Keeps the lists a build that succeeded replayed and planned, finished as
    /// `operations[uploads..]`, and no others.
    pub(super) fn publish(
        &mut self,
        build: ListBuild,
        (operations, uploads): (&[TypedOperation], usize),
        (constants, records): (&[AllocationKey], usize),
    ) {
        if !build.mode.retains_lists() {
            return;
        }
        let mut next: Vec<Option<ListEntry>> = (0..records).map(|_| None).collect();
        for &index in &build.replayed {
            next[index] = self.slots.get_mut(index).and_then(Option::take);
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
            });
        }
        self.slots = next;
    }
}

/// A list planned in this build, waiting for its finished operation.
struct Kept {
    index: usize,
    step: usize,
    stamp: ListStamp,
    effects: Effects,
    draws: usize,
}

/// What one build replayed and planned of its lists.
pub(super) struct ListBuild {
    mode: ListMode,
    interned: Interned,
    replayed: Vec<usize>,
    replayed_draws: usize,
    /// The lists planned from their inputs.
    built: usize,
    captured: Vec<Kept>,
}

impl ListBuild {
    pub(super) fn new(mode: ListMode) -> Self {
        Self {
            mode,
            interned: Interned::default(),
            replayed: Vec::new(),
            replayed_draws: 0,
            built: 0,
            captured: Vec::new(),
        }
    }

    /// The lists and draws replayed.
    pub(super) fn replayed_counts(&self) -> (usize, usize) {
        (self.replayed.len(), self.replayed_draws)
    }

    /// Counts what the finished build replayed and planned, excluding diagnostic checks.
    pub(super) fn count(&self, counters: &Counters) {
        if self.mode == ListMode::Check {
            return;
        }
        counters.lists_built(self.built);
        counters.lists_replayed(self.replayed.len(), self.replayed_draws);
    }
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
    if svc.lists.mode != ListMode::Replay {
        return None;
    }
    let entry = svc.list_book?.entry(index)?;
    let env = Env {
        frame,
        textures: svc.textures,
        meshes: svc.meshes,
        programs: &*svc.programs,
        state_names: svc.selection_inputs.state_names().len(),
    };
    let same = entry
        .stamp
        .matches(&env, &mut svc.lists.interned, (record, globals.source));
    if !same || !entry.effects.apply(svc) {
        return None;
    }
    svc.lists.replayed.push(index);
    svc.lists.replayed_draws += entry.draws;
    Some(Step::Replay(Box::new(Replayed {
        operation: entry.operation.clone(),
        draws: entry.draws,
        constants: entry.constants.clone(),
    })))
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
    svc.lists.built += 1;
    let dots = list
        .draws
        .iter()
        .any(|item| matches!(item.instances, Instances::Dots(_)));
    if !svc.lists.mode.retains_lists() || dots {
        return list_steps::list_step(svc, frame, index, globals, list);
    }
    let scope = Scope::open(svc);
    let planned = list_steps::list_step(svc, frame, index, globals, list);
    let closed = scope.close(svc);
    let planned = planned?;
    if let Step::Camera { draws, .. } = &planned
        && closed.complete()
    {
        keep(
            svc,
            frame,
            (index, record, globals),
            (step, draws.clone()),
            closed,
        );
    }
    Ok(planned)
}

/// Keeps the list just planned, if the frame still names everything it drew.
fn keep(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    (index, record, globals): (usize, &Record, Globals<'_>),
    (step, draws): (usize, Range<usize>),
    closed: Closed,
) {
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
    use super::{Counters, ListBuild, ListMode};

    fn lists(mode: ListMode, built: usize, replayed_draws: &[usize]) -> ListBuild {
        let mut tally = ListBuild::new(mode);
        tally.built = built;
        tally.replayed.extend(0..replayed_draws.len());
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
        lists(ListMode::Replay, 5, &[3, 4]).count(&counters);
        let before = totals(&counters);

        lists(ListMode::Check, 2, &[]).count(&counters);
        let after_one = totals(&counters);
        lists(ListMode::Check, 4, &[]).count(&counters);
        let after_two = totals(&counters);

        lists(ListMode::Replay, 3, &[5]).count(&counters);
        let recovered = totals(&counters);
        lists(ListMode::Off, 2, &[]).count(&counters);
        let nonretained = totals(&counters);

        assert_eq!(
            [before, after_one, after_two, recovered, nonretained],
            [(5, 2, 7), (5, 2, 7), (5, 2, 7), (8, 3, 12), (10, 3, 12)]
        );
    }

    #[test]
    fn successful_capture_retry_counts_rebuilt_lists() {
        let counters = Counters::default();
        lists(ListMode::Replay, 3, &[2]).count(&counters);

        // A stale attempt never reaches the tally. The successful retry rebuilds every list.
        lists(ListMode::Capture, 4, &[]).count(&counters);
        assert_eq!(totals(&counters), (7, 1, 2));
    }
}
