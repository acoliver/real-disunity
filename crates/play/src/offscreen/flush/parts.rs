//! The parts a run of records is built in.

use std::ops::Range;
use std::sync::Arc;

use worldrunner_render_program::unity::offscreen::frame::{GlobalState, OffscreenFrame, Record};

/// A range of records and the globals selected for an inherited prefix, if any.
pub(super) struct Part<'a> {
    pub(super) range: Range<usize>,
    inherited: Option<&'a Arc<GlobalState>>,
}

impl Part<'_> {
    pub(super) fn new(range: Range<usize>) -> Self {
        Self {
            range,
            inherited: None,
        }
    }

    /// Build one part at a time. An inherited record occupies the slot just before the range.
    pub(super) fn segment(&self, records: &[Record]) -> (Vec<Record>, usize) {
        let mut segment =
            Vec::with_capacity(self.range.len() + usize::from(self.inherited.is_some()));
        if let Some(prefix) = self.inherited {
            segment.push(Record::Globals(Arc::clone(prefix)));
        }
        let offset = self.range.start.saturating_sub(segment.len());
        segment.extend_from_slice(&records[self.range.clone()]);
        (segment, offset)
    }
}

/// Splits `run`, a range of `records`, into consecutive parts that each plan at most `budget`
/// draws, by the bound `frame` gives for each record. A part is closed before the record that
/// would take it over the budget. A record that plans more than the budget alone is a part of
/// its own, so a part holds more than the budget only when one record does.
///
/// The parts cover `run` in order. An empty run is one empty part, which the flush still builds
/// when it is the first, since the first build makes the textures the dispatches bind.
pub(super) fn split<'a>(
    frame: &OffscreenFrame,
    records: &'a [Record],
    run: Range<usize>,
    budget: usize,
) -> Vec<Part<'a>> {
    let mut parts = Vec::new();
    let mut start = run.start;
    let mut held = 0_usize;
    for (index, record) in records.iter().enumerate().take(run.end).skip(run.start) {
        let bound = frame.planned_draw_bound(record);
        add_record_bound(&mut parts, &mut start, &mut held, index, bound, budget);
    }
    parts.push(Part::new(start..run.end));
    let mut active_globals = records[..run.start].iter().rev().find_map(|record| {
        if let Record::Globals(state) = record {
            Some(state)
        } else {
            None
        }
    });
    let mut prefixes = Vec::new();
    for part in &mut parts {
        let segment = &records[part.range.clone()];
        if !matches!(segment.first(), Some(Record::Globals(_))) {
            part.inherited = active_globals;
        }
        // An empty part inherits state, but must not register a prefix for the next authored globals.
        if let Some(prefix) = part.inherited
            && !matches!(records.get(part.range.start), Some(Record::Globals(_)))
        {
            prefixes.push((part.range.clone(), Arc::clone(prefix)));
        }
        for record in segment {
            if let Record::Globals(state) = record {
                active_globals = Some(state);
            }
        }
    }
    frame.register_split_prefixes(prefixes);
    parts
}

fn add_record_bound(
    parts: &mut Vec<Part<'_>>,
    start: &mut usize,
    held: &mut usize,
    index: usize,
    bound: usize,
    budget: usize,
) {
    if *held > 0 && held.saturating_add(bound) > budget {
        parts.push(Part::new(*start..index));
        *start = index;
        *held = 0;
    }
    *held = held.saturating_add(bound);
}
