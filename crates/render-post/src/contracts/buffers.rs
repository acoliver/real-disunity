use std::ops::Range;

use super::{AccessMode, AllocationKey, ContractError, ResourceLifetime, ResourceRegistry};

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

struct BufferCell {
    allocation: AllocationKey,
    range: Range<u64>,
    version: u32,
}
#[derive(Default)]
pub(super) struct BufferVersions {
    writes: Vec<BufferCell>,
    boundaries: Vec<u64>,
}
impl BufferVersions {
    pub fn validate(
        &mut self,
        registry: &ResourceRegistry,
        usage: &BufferUse,
    ) -> Result<(), ContractError> {
        let allocation = registry.checked_buffer(&usage.view)?;
        validate_usage(allocation, usage)?;
        let endpoints = [usage.view.range.start, usage.view.range.end];
        let boundaries = version_boundaries(&self.writes, usage, &mut self.boundaries, &endpoints);
        for pair in boundaries.windows(2) {
            let range = pair[0]..pair[1];
            let current = self
                .writes
                .iter()
                .rev()
                .find(|cell| {
                    cell.allocation == allocation.key
                        && cell.range.start <= range.start
                        && cell.range.end >= range.end
                })
                .map_or(allocation.initial, |cell| Some(cell.version));
            validate_version(usage, current)?;
            if usage.access != AccessMode::Read {
                self.writes.push(BufferCell {
                    allocation: allocation.key,
                    range,
                    version: usage.view.version,
                });
            }
        }
        Ok(())
    }
}

fn version_boundaries<'a>(
    writes: &[BufferCell],
    usage: &BufferUse,
    scratch: &'a mut Vec<u64>,
    endpoints: &'a [u64; 2],
) -> &'a [u64] {
    scratch.clear();
    let range = &usage.view.range;
    for cell in writes {
        if cell.allocation == usage.view.allocation && overlaps(&cell.range, range) {
            if scratch.is_empty() {
                extend_boundaries(scratch, *endpoints);
            }
            extend_boundaries(
                scratch,
                [
                    cell.range.start.max(range.start),
                    cell.range.end.min(range.end),
                ],
            );
        }
    }
    if scratch.is_empty() {
        return endpoints;
    }
    scratch.sort_unstable();
    scratch.dedup();
    scratch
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

fn extend_boundaries(boundaries: &mut Vec<u64>, pair: [u64; 2]) {
    #[cfg(test)]
    let capacity = boundaries.capacity();
    boundaries.extend(pair);
    #[cfg(test)]
    if boundaries.capacity() != capacity {
        super::binding_cost_tests::version_range_growth();
    }
}
