#[cfg(test)]
use std::cell::Cell;
use std::ops::Range;

use smallvec::SmallVec;

use super::{AccessMode, AllocationKey, ContractError, ResourceLifetime, ResourceRegistry};
use crate::plan_hash::PlanMap;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BufferView {
    pub(super) allocation: AllocationKey,
    pub(super) range: Range<u64>,
    pub(super) version: u32,
    pub(super) buffer: wgpu::Buffer,
}
impl BufferView {
    pub const fn allocation(&self) -> AllocationKey {
        self.allocation
    }
    pub fn range(&self) -> Range<u64> {
        self.range.clone()
    }
    pub const fn version(&self) -> u32 {
        self.version
    }
    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferUseKind {
    Uniform,
    Storage,
    Vertex,
    Index,
    /// Draw args read by an indirect draw.
    Indirect,
    Copy,
}
#[derive(Clone, Debug)]
pub struct BufferUse {
    pub view: BufferView,
    pub before: Option<u32>,
    pub access: AccessMode,
    pub kind: BufferUseKind,
}
impl BufferUse {
    pub fn read(view: BufferView, kind: BufferUseKind) -> Self {
        Self {
            before: Some(view.version),
            view,
            access: AccessMode::Read,
            kind,
        }
    }
    pub fn write(view: BufferView, kind: BufferUseKind) -> Self {
        Self {
            before: None,
            view,
            access: AccessMode::Write,
            kind,
        }
    }
    pub fn read_write(view: BufferView, before: u32, kind: BufferUseKind) -> Self {
        Self {
            before: Some(before),
            view,
            access: AccessMode::ReadWrite,
            kind,
        }
    }
}
#[derive(Clone)]
pub(super) struct BufferAllocation {
    pub key: AllocationKey,
    pub buffer: wgpu::Buffer,
    pub lifetime: ResourceLifetime,
    pub initial: Option<u32>,
}
impl ResourceRegistry {
    pub fn import_buffer(
        &mut self,
        buffer: &wgpu::Buffer,
        lifetime: ResourceLifetime,
        initial: Option<u32>,
    ) -> Result<AllocationKey, ContractError> {
        if let Some((key, _)) = self.retired_buffers.iter().find(|(_, old)| old == buffer) {
            return Err(ContractError::StaleAllocation(*key));
        }
        if let Some(&slot) = self.buffer_handles.get(buffer) {
            let entry = &self.buffers[slot];
            if (entry.lifetime, entry.initial) != (lifetime, initial) {
                return Err(ContractError::Identity(entry.key));
            }
            return Ok(entry.key);
        }
        let key = self
            .prior_keys
            .buffers
            .get(buffer)
            .copied()
            .unwrap_or_else(super::registry::next_key);
        self.push_buffer(BufferAllocation {
            key,
            buffer: buffer.clone(),
            lifetime,
            initial,
        });
        Ok(key)
    }
    pub fn upgrade_buffer_lifetime(
        &mut self,
        key: AllocationKey,
        lifetime: ResourceLifetime,
    ) -> Result<(), ContractError> {
        let allocation = &mut self.buffers[self.buffer_index.slot(key)?];
        if allocation.lifetime == ResourceLifetime::ImportedReadOnly
            && lifetime == ResourceLifetime::PersistentMutable
        {
            allocation.lifetime = lifetime;
        } else if allocation.lifetime != lifetime {
            return Err(ContractError::Identity(key));
        }
        Ok(())
    }
    pub fn replace_buffer(
        &mut self,
        key: AllocationKey,
        buffer: &wgpu::Buffer,
    ) -> Result<AllocationKey, ContractError> {
        let slot = self.buffer_index.slot(key)?;
        if self.buffers[slot].lifetime == ResourceLifetime::ImportedReadOnly {
            return Err(ContractError::ReadOnlyReplacement(key));
        }
        if self.buffer_handles.contains_key(buffer)
            || self.retired_buffers.iter().any(|(_, old)| old == buffer)
        {
            return Err(ContractError::Identity(key));
        }
        let entry = &mut self.buffers[slot];
        entry.key.generation = key
            .generation
            .checked_add(1)
            .ok_or(ContractError::Identity(key))?;
        self.backing_revision = self.backing_revision.wrapping_add(1);
        self.retired_buffers.push((key, entry.buffer.clone()));
        super::registry::replace_handle(&mut self.buffer_handles, &entry.buffer, buffer, slot);
        entry.buffer = buffer.clone();
        entry.initial = None;
        self.buffer_index.replace(key, entry.key, slot);
        Ok(entry.key)
    }
    pub(super) fn buffer_allocation(
        &self,
        key: AllocationKey,
    ) -> Result<&BufferAllocation, ContractError> {
        Ok(&self.buffers[self.buffer_index.slot(key)?])
    }
    pub fn buffer_view(
        &self,
        key: AllocationKey,
        range: Range<u64>,
        version: u32,
    ) -> Result<BufferView, ContractError> {
        let entry = self.buffer_allocation(key)?;
        if range.start >= range.end || range.end > entry.buffer.size() {
            return Err(ContractError::Range(key));
        }
        Ok(BufferView {
            allocation: key,
            range,
            version,
            buffer: entry.buffer.clone(),
        })
    }
    pub fn check_buffer(&self, view: &BufferView) -> Result<(), ContractError> {
        self.checked_buffer(view).map(|_| ())
    }
    fn checked_buffer(&self, view: &BufferView) -> Result<&BufferAllocation, ContractError> {
        let entry = self.buffer_allocation(view.allocation)?;
        if entry.buffer != view.buffer {
            return Err(ContractError::Identity(view.allocation));
        }
        if view.range.start >= view.range.end || view.range.end > entry.buffer.size() {
            return Err(ContractError::Range(view.allocation));
        }
        Ok(entry)
    }
}

pub(super) fn overlaps(a: &Range<u64>, b: &Range<u64>) -> bool {
    a.start < b.end && b.start < a.end
}

#[cfg(test)]
mod version_tests;

mod run;
pub(super) use run::BufferRun;

#[cfg(test)]
thread_local! {
    static VERSION_VISITS: Cell<usize> = const { Cell::new(0) };
}

/// Takes the number of span probes during range lookup and version validation.
#[cfg(test)]
pub(super) fn take_version_visits() -> usize {
    VERSION_VISITS.replace(0)
}

#[cfg(test)]
fn record_version_visit() {
    VERSION_VISITS.set(VERSION_VISITS.get() + 1);
}

struct VersionSpan {
    range: Range<u64>,
    version: u32,
}

#[derive(Default)]
pub(super) struct BufferVersions {
    // Each list contains sorted, disjoint writes. Gaps use the imported initial version.
    current: PlanMap<AllocationKey, SmallVec<[VersionSpan; 1]>>,
}
impl BufferVersions {
    pub fn validate(
        &mut self,
        registry: &ResourceRegistry,
        usage: &BufferUse,
    ) -> Result<(), ContractError> {
        let allocation = registry.checked_buffer(&usage.view)?;
        validate_usage(allocation, usage)?;

        #[cfg(test)]
        let map_capacity = self.current.capacity();
        let spans = self.current.get_mut(&allocation.key);
        let current: &[VersionSpan] = spans.as_ref().map_or(&[], |spans| spans.as_slice());
        let intersecting = validate_range(current, usage, allocation.initial)?;
        if usage.access == AccessMode::Read {
            return Ok(());
        }

        let spans = match spans {
            Some(spans) => spans,
            None => self.current.entry(allocation.key).or_default(),
        };
        #[cfg(test)]
        let span_capacity = spans.capacity();
        overwrite(
            spans,
            intersecting,
            VersionSpan {
                range: usage.view.range.clone(),
                version: usage.view.version,
            },
        );
        #[cfg(test)]
        {
            if spans.capacity() > span_capacity {
                super::binding_cost_tests::version_range_growth();
            }
            if self.current.capacity() > map_capacity {
                super::binding_cost_tests::version_range_growth();
            }
        }
        Ok(())
    }
}

fn validate_range(
    spans: &[VersionSpan],
    usage: &BufferUse,
    initial: Option<u32>,
) -> Result<Range<usize>, ContractError> {
    validate_span_range(spans, usage, &usage.view.range, initial)
}

/// As `validate_range`, for `range` of the usage's view: the part of it a run leaves exposed.
fn validate_span_range(
    spans: &[VersionSpan],
    usage: &BufferUse,
    range: &Range<u64>,
    initial: Option<u32>,
) -> Result<Range<usize>, ContractError> {
    let first = spans.partition_point(|span| {
        #[cfg(test)]
        record_version_visit();
        span.range.end <= range.start
    });
    let mut past = first;
    let mut cursor = range.start;
    while cursor < range.end {
        let Some(span) = spans.get(past) else { break };
        #[cfg(test)]
        record_version_visit();
        if span.range.start >= range.end {
            break;
        }
        if cursor < span.range.start {
            validate_version(usage, initial)?;
        }
        validate_version(usage, Some(span.version))?;
        cursor = span.range.end;
        past += 1;
    }
    if cursor < range.end {
        validate_version(usage, initial)?;
    }
    Ok(first..past)
}

fn overwrite(
    spans: &mut SmallVec<[VersionSpan; 1]>,
    mut replaced: Range<usize>,
    mut write: VersionSpan,
) {
    // Adjacent equal versions can join the write. Intersecting spans have older versions.
    if let Some(previous) = replaced.start.checked_sub(1).and_then(|i| spans.get(i))
        && previous.range.end == write.range.start
        && previous.version == write.version
    {
        write.range.start = previous.range.start;
        replaced.start -= 1;
    }
    if let Some(next) = spans.get(replaced.end)
        && next.range.start == write.range.end
        && next.version == write.version
    {
        write.range.end = next.range.end;
        replaced.end += 1;
    }

    let covered = &spans[replaced.clone()];
    let left = covered.first().and_then(|span| {
        (span.range.start < write.range.start).then_some(VersionSpan {
            range: span.range.start..write.range.start,
            version: span.version,
        })
    });
    let right = covered.last().and_then(|span| {
        (span.range.end > write.range.end).then_some(VersionSpan {
            range: write.range.end..span.range.end,
            version: span.version,
        })
    });
    let mut replacement = left.into_iter().chain([write]).chain(right);
    let mut index = replaced.start;
    while index < replaced.end {
        let Some(span) = replacement.next() else {
            break;
        };
        spans[index] = span;
        index += 1;
    }
    if index < replaced.end {
        drop(spans.drain(index..replaced.end));
    } else if let Some(span) = replacement.next() {
        spans.insert_many(index, std::iter::once(span).chain(replacement));
    }
}

fn validate_version(usage: &BufferUse, current: Option<u32>) -> Result<(), ContractError> {
    let version = usage.view.version;
    let reads = usage.access != AccessMode::Write;
    let valid_read = !reads || (current.is_some() && current == usage.before);
    let valid_version = if usage.access == AccessMode::Read {
        usage.before == Some(version)
    } else {
        current.is_none_or(|current| version > current)
    };
    if !valid_read || !valid_version {
        return Err(ContractError::Producer(usage.view.allocation));
    }
    Ok(())
}

fn validate_usage(allocation: &BufferAllocation, usage: &BufferUse) -> Result<(), ContractError> {
    let writes = usage.access != AccessMode::Read;
    if writes && allocation.lifetime == ResourceLifetime::ImportedReadOnly {
        return Err(ContractError::ReadOnly(allocation.key));
    }
    let required = match (usage.kind, usage.access) {
        (BufferUseKind::Uniform, AccessMode::Read) => wgpu::BufferUsages::UNIFORM,
        (BufferUseKind::Storage, _) => wgpu::BufferUsages::STORAGE,
        (BufferUseKind::Vertex, AccessMode::Read) => wgpu::BufferUsages::VERTEX,
        (BufferUseKind::Index, AccessMode::Read) => wgpu::BufferUsages::INDEX,
        (BufferUseKind::Indirect, AccessMode::Read) => wgpu::BufferUsages::INDIRECT,
        (BufferUseKind::Copy, AccessMode::Read) => wgpu::BufferUsages::COPY_SRC,
        (BufferUseKind::Copy, AccessMode::Write) => wgpu::BufferUsages::COPY_DST,
        _ => return Err(ContractError::Binding(allocation.key)),
    };
    if !allocation.buffer.usage().contains(required)
        || (usage.access == AccessMode::Write) != usage.before.is_none()
    {
        return Err(ContractError::Binding(allocation.key));
    }
    Ok(())
}
