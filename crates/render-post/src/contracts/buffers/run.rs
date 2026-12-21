//! The net effect of a run of admitted buffer usages on the version timeline.
use std::ops::Range;

use smallvec::SmallVec;

use super::{
    BufferUse, BufferVersions, VersionSpan, overwrite, validate_span_range, validate_usage,
    validate_version,
};
use crate::contracts::{AccessMode, AllocationKey, ContractError, ResourceRegistry};
use crate::plan_hash::PlanMap;

/// A part of a usage's range that no earlier usage of the run wrote, so it reads the timeline.
struct Exposed {
    usage: BufferUse,
    range: Range<u64>,
}

/// Distinct buffers, views and usages to check, the parts of the run that read the timeline, and
/// the spans the run leaves behind, per allocation.
#[derive(Default)]
pub(in crate::contracts) struct BufferRun {
    distinct: PlanMap<AllocationKey, SmallVec<[BufferUse; 2]>>,
    exposed: Vec<Exposed>,
    left: PlanMap<AllocationKey, SmallVec<[VersionSpan; 1]>>,
}

fn same_checks(a: &BufferUse, b: &BufferUse) -> bool {
    a.view.allocation == b.view.allocation
        && a.view.range == b.view.range
        && a.view.buffer == b.view.buffer
        && a.kind == b.kind
        && a.access == b.access
        && a.before.is_some() == b.before.is_some()
}

impl BufferRun {
    /// Adds the next usage of the run. `None` when the run is inconsistent with itself, which a
    /// per-usage walk would refuse.
    pub(in crate::contracts) fn add(&mut self, usage: &BufferUse) -> Option<()> {
        let key = usage.view.allocation;
        let distinct = self.distinct.entry(key).or_default();
        if !distinct.iter().any(|seen| same_checks(seen, usage)) {
            distinct.push(usage.clone());
        }
        let spans = self.left.entry(key).or_default();
        let range = &usage.view.range;
        let first = spans.partition_point(|span| span.range.end <= range.start);
        let mut past = first;
        let mut cursor = range.start;
        while cursor < range.end {
            let Some(span) = spans.get(past) else { break };
            if span.range.start >= range.end {
                break;
            }
            if cursor < span.range.start {
                self.exposed.push(exposed(usage, cursor..span.range.start));
            }
            validate_version(usage, Some(span.version)).ok()?;
            cursor = span.range.end;
            past += 1;
        }
        if cursor < range.end {
            self.exposed.push(exposed(usage, cursor..range.end));
        }
        if usage.access != AccessMode::Read {
            overwrite(
                spans,
                first..past,
                VersionSpan {
                    range: range.clone(),
                    version: usage.view.version,
                },
            );
        }
        Some(())
    }

    /// Every check the run needs of the registry and the timeline, without changing either.
    pub(in crate::contracts) fn check(
        &self,
        registry: &ResourceRegistry,
        versions: &BufferVersions,
    ) -> Result<(), ContractError> {
        for usage in self.distinct.values().flatten() {
            let allocation = registry.checked_buffer(&usage.view)?;
            validate_usage(allocation, usage)?;
        }
        for part in &self.exposed {
            let allocation = registry.checked_buffer(&part.usage.view)?;
            let spans = versions
                .current
                .get(&allocation.key)
                .map_or(&[][..], SmallVec::as_slice);
            validate_span_range(spans, &part.usage, &part.range, allocation.initial)?;
        }
        Ok(())
    }

    /// Leaves the timeline as the run's usages, applied one after another, would.
    pub(in crate::contracts) fn apply(&self, versions: &mut BufferVersions) {
        for (key, left) in &self.left {
            if left.is_empty() {
                continue;
            }
            let spans = versions.current.entry(*key).or_default();
            for span in left {
                let first = spans.partition_point(|other| other.range.end <= span.range.start);
                let past = first
                    + spans[first..]
                        .iter()
                        .take_while(|other| other.range.start < span.range.end)
                        .count();
                overwrite(
                    spans,
                    first..past,
                    VersionSpan {
                        range: span.range.clone(),
                        version: span.version,
                    },
                );
            }
        }
    }
}

fn exposed(usage: &BufferUse, range: Range<u64>) -> Exposed {
    Exposed {
        usage: usage.clone(),
        range,
    }
}
