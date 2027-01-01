//! Diagnose build refusals by checking individual textures and records against the frame's inputs.

use std::collections::BTreeSet;

use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{ProgramArena, ProgramRuntime};
use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_render_program::unity::offscreen::{
    BuildKind, BuildMetrics, BuildOffer, OffscreenError, OffscreenOperations, OffscreenState,
    RecordSlots, Refusal,
};

use super::super::frame::{Adapted, each_texture};
use super::super::{holdings, record_names};

/// The retained refusal path's view of the segment before recovery pruned any record: the
/// original length, carried through every recovery retry so a compacted build keeps the slots
/// its survivors had. The reclaim retry in `adapter::build_for` has no such view: it rebuilds
/// the unpruned frame, so it builds without a mapping.
struct RetryContext<'a> {
    original_len: Option<usize>,
    offer: BuildOffer<'a>,
    metrics: Option<&'a BuildMetrics>,
}

pub(super) struct RefusedBuild<'a> {
    pub(super) first: Refusal,
    pub(super) offer: BuildOffer<'a>,
    pub(super) metrics: Option<&'a BuildMetrics>,
}

impl<'a> RetryContext<'a> {
    /// Starts recovery for a refused synchronous segment, preserving its length once before
    /// any record is pruned. Other builds preserve nothing and retry without a mapping.
    fn start(
        adapted: &mut Adapted,
        offer: BuildOffer<'a>,
        metrics: Option<&'a BuildMetrics>,
    ) -> Self {
        let original_len = (offer.kind == BuildKind::Sync && offer.retain_selections).then(|| {
            adapted
                .record_ordinals
                .get_or_insert_with(|| (0..adapted.frame.records.len()).collect());
            adapted.frame.records.len()
        });
        Self {
            original_len,
            offer,
            metrics,
        }
    }

    fn offer_for<'b>(&'b self, adapted: &'b Adapted) -> BuildOffer<'b> {
        let record_slots = self.original_len.and_then(|original_len| {
            adapted
                .record_ordinals
                .as_deref()
                .map(|ordinals| RecordSlots {
                    original_len,
                    ordinals,
                })
        });
        BuildOffer {
            record_slots,
            ..self.offer
        }
    }

    fn retry_build(
        &self,
        state: &mut OffscreenState,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        adapted: &Adapted,
    ) -> Result<OffscreenOperations, Refusal> {
        retry_build(
            state,
            runtime,
            arena,
            adapted,
            self.offer_for(adapted),
            self.metrics,
        )
    }
}

/// Builds the frame again after `first` refused it, without the parts that do not build alone.
///
/// When `first` names a record, the render textures all built with it, so that record is built
/// alone and left out if the state refuses it alone too, and the frame is built again until it
/// builds: one build alone and one build of the frame for each record refused. A record that
/// builds alone was refused for what the records do together, and a refusal that names no record
/// leaves nothing to follow, so both build each record alone, as below.
///
/// The render textures come first, since the state creates them before it plans a record, so
/// `first` may be one of theirs. A refusal for the budget is retried once with the textures that
/// did not fit gone, and the records are tried alone only if that retry fails for another reason:
/// a record allocates no storage, so the budget is never its fault, and building each alone costs
/// as much as the frame.
pub(super) fn rebuild_without_unusable_parts(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
    refused: RefusedBuild<'_>,
) -> Result<OffscreenOperations, OffscreenError> {
    let RefusedBuild {
        first,
        offer,
        metrics,
    } = refused;
    adapted.report.phases.refusals += 1;
    // Leaving records out renumbers the ones after them, so a read could land on another record.
    adapted.frame.taps.clear();
    adapted.report.reads.clear();
    let over_budget = is_over_budget(&first.error);
    // Observe the original refusal through recovery, never the individual probes.
    let _observation = if over_budget {
        crate::update_timing::Profile::budget_recovery()
    } else {
        None
    };
    if over_budget && adapted.report.holdings.is_empty() {
        adapted.report.holdings = holdings::describe(runtime);
    }
    // A refusal that is the whole frame's is not found in a part, and building the parts one at a
    // time costs as much as the frame for each of them.
    if first.error.is_frame_wide() {
        return Err(first.error);
    }
    let retry = RetryContext::start(adapted, offer, metrics);
    if let Some(index) = first.record.filter(|_| !over_budget) {
        return rebuild_without_named_records(state, runtime, arena, adapted, index, &retry);
    }
    adapted.report.phases.probes += adapted.frame.render_textures.len();
    drop_unusable_textures(state, runtime, arena, adapted);
    if over_budget {
        match retry.retry_build(state, runtime, arena, adapted) {
            Ok(operations) => return Ok(operations),
            Err(refusal) if refusal.error.is_frame_wide() || is_over_budget(&refusal.error) => {
                return Err(refusal.error);
            }
            Err(_) => {}
        }
    }
    adapted.report.phases.probes += adapted.frame.records.len();
    drop_unusable_records(state, runtime, arena, adapted);
    build_rest(state, runtime, arena, adapted, &retry)
}

/// Leaves out the record the state refused and builds the frame again, for as long as the state
/// refuses a record that it also refuses alone. The frame the state then refuses for another
/// reason has each of its records built alone.
fn rebuild_without_named_records(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
    named: usize,
    retry: &RetryContext<'_>,
) -> Result<OffscreenOperations, OffscreenError> {
    let mut index = named;
    while drop_record_refused_alone(state, runtime, arena, adapted, index) {
        match retry.retry_build(state, runtime, arena, adapted) {
            Ok(operations) => return Ok(operations),
            Err(refusal) if refusal.error.is_frame_wide() => return Err(refusal.error),
            Err(Refusal {
                record: Some(next), ..
            }) => index = next,
            Err(_) => break,
        }
    }
    adapted.report.phases.probes += adapted.frame.records.len();
    drop_unusable_records(state, runtime, arena, adapted);
    build_rest(state, runtime, arena, adapted, retry)
}

/// Count only the work from a successful retry, preserving the initial attempt's timings.
pub(super) fn retry_build(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &Adapted,
    offer: BuildOffer<'_>,
    metrics: Option<&BuildMetrics>,
) -> Result<OffscreenOperations, Refusal> {
    let attempt = metrics.map(|_| BuildMetrics::default());
    let operations = state.build_offer(runtime, arena, &adapted.frame, offer, attempt.as_ref())?;
    if let (Some(output), Some(work)) = (metrics, attempt) {
        output.records_planned.set(work.records_planned.get());
        output.records_reused.set(work.records_reused.get());
        output.draws_planned.set(work.draws_planned.get());
    }
    Ok(operations)
}

/// Builds what is left of the frame once its unusable parts are out.
fn build_rest(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &Adapted,
    retry: &RetryContext<'_>,
) -> Result<OffscreenOperations, OffscreenError> {
    retry
        .retry_build(state, runtime, arena, adapted)
        .map_err(|refusal| refusal.error)
}

/// Builds the record at `index` alone, with the globals in force for it. When the state refuses
/// it alone, the record is left out of the frame and counted by the error's name.
fn drop_record_refused_alone(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
    index: usize,
) -> bool {
    let Some(record) = adapted.frame.records.get(index) else {
        return false;
    };
    let globals = adapted.frame.records[..index]
        .iter()
        .rfind(|earlier| matches!(earlier, Record::Globals(_)));
    let records = globals
        .cloned()
        .into_iter()
        .chain([record.clone()])
        .collect();
    adapted.report.phases.probes += 1;
    let Err(error) = check_part(&mut adapted.frame, records, |part| {
        state.check(runtime, arena, part)
    }) else {
        return false;
    };
    let record = &adapted.frame.records[index];
    let kind = format!("record:{}", record_names::kind(record));
    let note = record_names::drawn_with(record, &adapted.frame, state);
    adapted.report.fail(&kind, note.as_deref(), &error);
    adapted.report.built = adapted.report.built.saturating_sub(1);
    adapted.frame.records.remove(index);
    if let Some(ordinals) = &mut adapted.record_ordinals {
        ordinals.remove(index);
    }
    true
}

pub(super) fn is_over_budget(error: &OffscreenError) -> bool {
    matches!(
        error,
        OffscreenError::Program(ProgramError::OverBudget { .. })
    )
}

/// Use the frame's existing scene inputs while substituting the work under test.
fn check_part<T>(
    frame: &mut OffscreenFrame,
    records: Vec<Record>,
    check: impl FnOnce(&OffscreenFrame) -> T,
) -> T {
    let records = std::mem::replace(&mut frame.records, records);
    let reads = std::mem::take(&mut frame.later_reads);
    let taps = std::mem::take(&mut frame.taps);
    let result = check(frame);
    frame.taps = taps;
    frame.later_reads = reads;
    frame.records = records;
    result
}

/// Removes the render textures that do not build on their own and the records that name them.
fn drop_unusable_textures(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
) {
    let unusable = probe_unusable_textures(state, runtime, arena, adapted);
    if unusable.is_empty() {
        return;
    }
    adapted
        .frame
        .render_textures
        .retain(|spec| !unusable.contains(&spec.id));
    drop_records_using_textures(adapted, &unusable);
    adapted
        .frame
        .later_reads
        .retain(|read| !unusable.contains(&read.texture));
}

fn probe_unusable_textures(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
) -> BTreeSet<worldrunner_render_program::ids::TextureId> {
    let mut unusable = BTreeSet::new();
    let textures = std::mem::take(&mut adapted.frame.render_textures);
    for spec in &textures {
        adapted.frame.render_textures.push(spec.clone());
        let checked = check_part(&mut adapted.frame, Vec::new(), |part| {
            state.check(runtime, arena, part)
        });
        adapted.frame.render_textures.clear();
        if let Err(error) = checked {
            adapted.report.fail("rendertexture", None, &error);
            unusable.insert(spec.id);
        }
    }
    adapted.frame.render_textures = textures;
    unusable
}

fn drop_records_using_textures(
    adapted: &mut Adapted,
    unusable: &BTreeSet<worldrunner_render_program::ids::TextureId>,
) {
    let before = adapted.frame.records.len();
    let keep: Vec<bool> = adapted
        .frame
        .records
        .iter()
        .map(|record| {
            let mut hit = false;
            each_texture(record, |id| hit |= unusable.contains(&id));
            !hit
        })
        .collect();
    if let Some(ordinals) = &mut adapted.record_ordinals {
        assert_eq!(
            ordinals.len(),
            before,
            "record origins must align before compaction"
        );
    }
    let mut records = Vec::with_capacity(before);
    let mut kept_ordinals = Vec::new();
    for (index, record) in std::mem::take(&mut adapted.frame.records)
        .into_iter()
        .enumerate()
    {
        if keep[index] {
            records.push(record);
            if let Some(ordinals) = &adapted.record_ordinals {
                kept_ordinals.push(ordinals[index]);
            }
        }
    }
    adapted.frame.records = records;
    if let Some(ordinals) = &mut adapted.record_ordinals {
        *ordinals = kept_ordinals;
    }
    let dropped = before - adapted.frame.records.len();
    adapted.report.built = adapted.report.built.saturating_sub(dropped);
    if dropped > 0 {
        *adapted
            .report
            .failures
            .entry("record:UnusableRenderTexture".to_owned())
            .or_default() += dropped;
    }
}

/// Removes the records that do not build on their own.
fn drop_unusable_records(
    state: &mut OffscreenState,
    runtime: &mut ProgramRuntime,
    arena: &ProgramArena,
    adapted: &mut Adapted,
) {
    probe_records(
        &mut adapted.frame,
        adapted.record_ordinals.as_mut(),
        |alone, record| {
            // An isolated camera canvas may lack bindings from preceding work. Keep it for the whole-frame build.
            if matches!(record, Record::Draws(list) if list.camera_ui.is_some()) {
                return true;
            }
            let Err(error) = state.check(runtime, arena, alone) else {
                return true;
            };
            let kind = format!("record:{}", record_names::kind(record));
            let note = record_names::drawn_with(record, alone, state);
            adapted.report.fail(&kind, note.as_deref(), &error);
            adapted.report.built = adapted.report.built.saturating_sub(1);
            false
        },
    );
}

fn probe_records(
    frame: &mut OffscreenFrame,
    mut ordinals: Option<&mut Vec<usize>>,
    mut keep: impl FnMut(&OffscreenFrame, &Record) -> bool,
) {
    let mut records = std::mem::take(&mut frame.records);
    let mut kept = 0;
    // A record stands alone with the globals that were in force for it.
    let mut globals = None;
    for index in 0..records.len() {
        let record = &records[index];
        if matches!(record, Record::Globals(_)) {
            globals = Some(record.clone());
        } else {
            let work = globals.iter().cloned().chain([record.clone()]).collect();
            if !check_part(frame, work, |part| keep(part, record)) {
                continue;
            }
        }
        records.swap(index, kept);
        if let Some(ordinals) = &mut ordinals {
            ordinals.swap(index, kept);
        }
        kept += 1;
    }
    records.truncate(kept);
    if let Some(ordinals) = ordinals {
        ordinals.truncate(kept);
    }
    frame.records = records;
}

#[cfg(test)]
#[path = "isolation_test.rs"]
mod isolation_test;
