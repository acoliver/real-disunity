//! Report operations with unused frame-local outputs, without changing execution.
use super::{
    AccessMode, AllocationKey, BufferUse, CompiledOperations, ContractError, RasterId,
    ResourceLifetime, ResourceRegistry, ResourceUse, TypedOperation, TypedWork, UseKind,
};
use rustc_hash::FxHashMap;
use std::ops::Range;

#[derive(Default)]
struct Consumers {
    textures: FxHashMap<AllocationKey, Vec<super::TextureRange>>,
    buffers: FxHashMap<AllocationKey, Vec<Range<u64>>>,
}

impl Consumers {
    fn add_reads(&mut self, textures: &[ResourceUse], buffers: &[BufferUse]) {
        for usage in textures.iter().filter(|u| u.access != AccessMode::Write) {
            self.textures
                .entry(usage.view.allocation())
                .or_default()
                .push(usage.view.range().clone());
        }
        for usage in buffers.iter().filter(|u| u.access != AccessMode::Write) {
            self.buffers
                .entry(usage.view.allocation())
                .or_default()
                .push(usage.view.range());
        }
    }

    fn unused(
        &mut self,
        registry: &ResourceRegistry,
        external: &[AllocationKey],
        textures: &[ResourceUse],
        buffers: &[BufferUse],
    ) -> Result<bool, ContractError> {
        let (texture_writes, texture_observed) =
            self.observe_texture_writes(registry, external, textures)?;
        let (buffer_writes, buffer_observed) =
            self.observe_buffer_writes(registry, external, buffers)?;
        self.add_reads(textures, buffers);
        Ok((texture_writes || buffer_writes) && !(texture_observed || buffer_observed))
    }

    fn observe_texture_writes(
        &mut self,
        registry: &ResourceRegistry,
        external: &[AllocationKey],
        textures: &[ResourceUse],
    ) -> Result<(bool, bool), ContractError> {
        let mut writes = false;
        let mut observed = false;
        for usage in textures {
            let entry = registry.checked_view(&usage.view)?;
            if usage.access == AccessMode::Read {
                continue;
            }
            writes = true;
            observed |= entry.lifetime != ResourceLifetime::FrameLocal
                || external.contains(&entry.key)
                || entry.lease.is_some();
            let reads = self.textures.entry(entry.key).or_default();
            let range = usage.view.range();
            observed |= reads.iter().any(|other| range.overlaps(other));
            // A storage shader need not write every texel. Keep partially covered reads too.
            if usage.access == AccessMode::Write && usage.kind != UseKind::Storage {
                reads.retain(|other| !range.contains(other));
            }
        }
        Ok((writes, observed))
    }

    fn observe_buffer_writes(
        &mut self,
        registry: &ResourceRegistry,
        external: &[AllocationKey],
        buffers: &[BufferUse],
    ) -> Result<(bool, bool), ContractError> {
        let mut writes = false;
        let mut observed = false;
        for usage in buffers {
            registry.check_buffer(&usage.view)?;
            if usage.access == AccessMode::Read {
                continue;
            }
            writes = true;
            let entry = registry.buffer_allocation(usage.view.allocation())?;
            observed |=
                entry.lifetime != ResourceLifetime::FrameLocal || external.contains(&entry.key);
            let reads = self.buffers.entry(entry.key).or_default();
            let range = usage.view.range();
            observed |= reads
                .iter()
                .any(|other| range.start < other.end && other.start < range.end);
            if usage.access == AccessMode::Write && usage.kind == super::BufferUseKind::Copy {
                reads.retain(|other| other.start < range.start || other.end > range.end);
            }
        }
        Ok((writes, observed))
    }
}

fn collect_unused_candidate(
    operation: &TypedOperation,
    index: usize,
    consumers: &mut Consumers,
    registry: &ResourceRegistry,
    external: &[AllocationKey],
    compiled: &CompiledOperations,
) -> Result<Option<RasterId>, ContractError> {
    let Some((textures, buffers)) = compiled.operation_accesses(index) else {
        return Err(ContractError::Pipeline);
    };
    let unused = consumers.unused(registry, external, textures, buffers)?;
    Ok((unused
        && !matches!(
            operation.work,
            TypedWork::ReadbackBuffer { .. } | TypedWork::ReadbackTexture { .. }
        ))
    .then_some(operation.id))
}

impl CompiledOperations {
    /// Report direct unused results in authored order. Include every frame-local key
    /// observed outside this packet in the external slice. Any raw callback blocks
    /// analysis because its effects could reach any earlier write.
    pub fn unused_outputs(
        &self,
        registry: &ResourceRegistry,
        external: &[AllocationKey],
    ) -> Result<Vec<RasterId>, ContractError> {
        if self
            .operations()
            .iter()
            .any(|op| matches!(op.work, TypedWork::Raster(_)))
        {
            return Ok(Vec::new());
        }
        let mut consumers = Consumers::default();
        for read in self.trailing_reads() {
            registry.check_view(&read.view)?;
        }
        consumers.add_reads(self.trailing_reads(), &[]);
        let mut candidates = Vec::new();
        for (index, operation) in self.operations().iter().enumerate().rev() {
            if let Some(id) = collect_unused_candidate(
                operation,
                index,
                &mut consumers,
                registry,
                external,
                self,
            )? {
                candidates.push(id);
            }
        }
        candidates.reverse();
        Ok(candidates)
    }
}
#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::operations_tests::{buffer, id, upload};

    #[test]
    fn protects_persistent_and_consumed_buffer_ranges() {
        let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let mut r = ResourceRegistry::default();
        let [a, b] = [
            ResourceLifetime::FrameLocal,
            ResourceLifetime::PersistentMutable,
        ]
        .map(|life| {
            r.import_buffer(
                &buffer(
                    &device,
                    16,
                    wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                ),
                life,
                None,
            )
            .unwrap()
        });
        let mut unused = upload(r.buffer_view(a, 8..12, 1).unwrap(), &[1; 4]);
        unused.id = id("unused");
        let copy = TypedOperation::new(
            id("copy"),
            TypedWork::CopyBuffer {
                source: r.buffer_view(a, 0..4, 1).unwrap(),
                destination: r.buffer_view(b, 0..4, 1).unwrap(),
            },
        );
        let packet = r
            .compile_operations(
                &device,
                vec![
                    upload(r.buffer_view(a, 0..8, 1).unwrap(), &[0; 8]),
                    unused,
                    copy,
                ],
            )
            .unwrap();
        assert_eq!(packet.unused_outputs(&r, &[]).unwrap(), [id("unused")]);
        assert!(packet.unused_outputs(&r, &[a]).unwrap().is_empty());
    }
}
