//! On-demand physical allocation intervals in authored operation order.
use super::{AllocationKey, CompiledOperations, ContractError, ResourceLifetime, ResourceRegistry};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Buffer,
    Texture,
}

/// Inclusive operation indices. Detached reads share the position after the last operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub first: usize,
    pub last: usize,
    pub kind: Kind,
    pub lifetime: ResourceLifetime,
    /// The registry entry carried a live frame lease when this report was built.
    pub leased: bool,
}

impl Interval {
    fn is_unleased_local(&self) -> bool {
        self.lifetime == ResourceLifetime::FrameLocal && !self.leased
    }
}

#[derive(Debug, Default)]
pub struct Intervals {
    pub allocations: BTreeMap<AllocationKey, Interval>,
    /// Peak simultaneous first-to-last spans, including imports. This counts keys, not bytes.
    pub peak_live: usize,
}

impl Intervals {
    fn observe(
        &mut self,
        key: AllocationKey,
        kind: Kind,
        lifetime: ResourceLifetime,
        leased: bool,
        index: usize,
    ) {
        self.allocations
            .entry(key)
            .and_modify(|entry| entry.last = index)
            .or_insert(Interval {
                first: index,
                last: index,
                kind,
                lifetime,
                leased,
            });
    }

    /// Disjoint unleased frame-local pairs of the same kind, in key order. A lease
    /// protects its allocation beyond the declared span. The caller must still
    /// establish compatible descriptors, initialization, external uses and completion.
    pub fn disjoint_locals(&self) -> impl Iterator<Item = (AllocationKey, AllocationKey)> + '_ {
        use std::ops::Bound::{Excluded, Unbounded};
        self.allocations
            .iter()
            .filter(|(_, a)| a.is_unleased_local())
            .flat_map(|(&key, a)| {
                self.allocations
                    .range((Excluded(key), Unbounded))
                    .filter_map(move |(&other, b)| {
                        (b.is_unleased_local()
                            && a.kind == b.kind
                            && (a.last < b.first || b.last < a.first))
                            .then_some((key, other))
                    })
            })
    }
}

impl CompiledOperations {
    /// Summarize the current packet against its registry without retaining GPU handles.
    pub fn resource_intervals(
        &self,
        registry: &ResourceRegistry,
    ) -> Result<Intervals, ContractError> {
        let mut report = Intervals::default();
        let end = self.operations().len();
        for index in 0..=end {
            let (textures, buffers) = self
                .operation_accesses(index)
                .unwrap_or((self.trailing_reads(), &[]));
            for usage in textures {
                let entry = registry.checked_view(&usage.view)?;
                report.observe(
                    entry.key,
                    Kind::Texture,
                    entry.lifetime,
                    entry.lease.is_some(),
                    index,
                );
            }
            for usage in buffers {
                registry.check_buffer(&usage.view)?;
                let entry = registry.buffer_allocation(usage.view.allocation())?;
                report.observe(entry.key, Kind::Buffer, entry.lifetime, false, index);
            }
        }
        let mut events = vec![(0usize, 0usize); end + 1];
        for span in report.allocations.values() {
            events[span.first].0 += 1;
            events[span.last].1 += 1;
        }
        let mut live = 0;
        for (starts, ends) in events {
            live += starts;
            report.peak_live = report.peak_live.max(live);
            live -= ends;
        }
        Ok(report)
    }
}
#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::operations_tests::{buffer, id, upload};

    #[test]
    fn shared_endpoint_counts_both_and_only_local_gaps_are_candidates() {
        let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let mut registry = ResourceRegistry::default();
        let keys = [
            ResourceLifetime::FrameLocal,
            ResourceLifetime::PersistentMutable,
            ResourceLifetime::FrameLocal,
        ]
        .map(|life| {
            registry
                .import_buffer(
                    &buffer(
                        &device,
                        16,
                        wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                    ),
                    life,
                    None,
                )
                .unwrap()
        });
        let view = |i: usize| registry.buffer_view(keys[i], 0..4, 1).unwrap();
        let mut last = upload(view(2), &[0; 4]);
        last.id = id("last");
        let copy = TypedOperation::new(
            id("copy"),
            TypedWork::CopyBuffer {
                source: view(0),
                destination: view(1),
            },
        );
        let plan = registry
            .compile_operations(&device, vec![upload(view(0), &[0; 4]), copy, last])
            .unwrap();
        let report = plan.resource_intervals(&registry).unwrap();
        assert_eq!(report.peak_live, 2);
        assert_eq!(report.allocations[&keys[0]].last, 1);
        assert_eq!(
            report.disjoint_locals().collect::<Vec<_>>(),
            [(keys[0], keys[2])]
        );
        assert!(
            plan.resource_intervals(&ResourceRegistry::default())
                .is_err()
        );
    }
}
