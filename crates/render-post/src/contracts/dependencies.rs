//! Diagnostic conflicts for the existing ordered executor. No scheduling or reduction.
use super::{AccessMode, AllocationKey, CompiledOperations, RasterId, TextureRange};
use rustc_hash::FxHashMap;
use std::{collections::BTreeSet, ops::Range};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hazard {
    ReadAfterWrite,
    WriteAfterRead,
    WriteAfterWrite,
}

/// Zero-based positions. The trailing consumer, when present, has index `operations.len()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub allocation: AllocationKey,
    pub kind: Hazard,
}

#[derive(Debug)]
pub struct DependencyGraph {
    pub operations: Vec<RasterId>,
    pub trailing_reads: bool,
    pub hazards: BTreeSet<Edge>,
}
impl DependencyGraph {
    /// Consecutive operations remain ordered even without a resource conflict.
    pub fn order(&self) -> impl Iterator<Item = (usize, usize)> {
        (1..self.operations.len() + usize::from(self.trailing_reads)).map(|i| (i - 1, i))
    }

    /// Renders authored order and hazards between declared packet accesses as DOT.
    /// Accesses to leased resources can appear, but the graph has no registry or lease
    /// state and cannot validate leases. It does not show undeclared external reads
    /// or shader side effects.
    pub fn to_dot(&self) -> String {
        Dot(self).to_string()
    }
}

struct Dot<'a>(&'a DependencyGraph);

impl std::fmt::Display for Dot<'_> {
    fn fmt(&self, dot: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let graph = self.0;
        dot.write_str("digraph operations {\n")?;
        for (index, id) in graph.operations.iter().enumerate() {
            let label = format!("{}[{}] #{}", id.stage.name, id.stage.level, id.occurrence);
            writeln!(dot, "  n{index} [label={label:?}];")?;
        }
        if graph.trailing_reads {
            writeln!(
                dot,
                "  n{} [label=\"trailing reads\"];",
                graph.operations.len()
            )?;
        }
        for (a, b) in graph.order() {
            writeln!(dot, "  n{a} -> n{b} [style=dashed];")?;
        }
        for edge in &graph.hazards {
            writeln!(
                dot,
                "  n{} -> n{} [label=\"{:?} {}@{}\"];",
                edge.from,
                edge.to,
                edge.kind,
                edge.allocation.id(),
                edge.allocation.generation()
            )?;
        }
        dot.write_str("}\n")
    }
}

enum Region<'a> {
    Texture(&'a TextureRange),
    Buffer(Range<u64>),
}
impl Region<'_> {
    fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Texture(a), Self::Texture(b)) => a.overlaps(b),
            (Self::Buffer(a), Self::Buffer(b)) => a.start < b.end && b.start < a.end,
            _ => false,
        }
    }
}
struct Use<'a> {
    index: usize,
    region: Region<'a>,
    mode: AccessMode,
}

#[derive(Default)]
struct History<'a> {
    by_key: FxHashMap<AllocationKey, Vec<Use<'a>>>,
    hazards: BTreeSet<Edge>,
}

impl<'a> History<'a> {
    fn observe(&mut self, key: AllocationKey, current: Use<'a>) {
        let earlier = self.by_key.entry(key).or_default();
        for prior in earlier.iter() {
            if prior.index == current.index || !prior.region.overlaps(&current.region) {
                continue;
            }
            let mut emit = |kind| {
                self.hazards.insert(Edge {
                    from: prior.index,
                    to: current.index,
                    allocation: key,
                    kind,
                });
            };
            if prior.mode != AccessMode::Read && current.mode != AccessMode::Write {
                emit(Hazard::ReadAfterWrite);
            }
            if prior.mode != AccessMode::Write && current.mode != AccessMode::Read {
                emit(Hazard::WriteAfterRead);
            }
            if prior.mode != AccessMode::Read && current.mode != AccessMode::Read {
                emit(Hazard::WriteAfterWrite);
            }
        }
        earlier.push(current);
    }
}

impl CompiledOperations {
    /// All overlapping access conflicts, including transitive ones. A conflict is
    /// not necessarily a reaching definition. Never use these edges alone to cull work.
    pub fn dependency_graph(&self) -> DependencyGraph {
        let mut history = History::default();
        for index in 0..=self.operations().len() {
            let (textures, buffers) = self
                .operation_accesses(index)
                .unwrap_or((self.trailing_reads(), &[]));
            for usage in textures {
                history.observe(
                    usage.view.allocation(),
                    Use {
                        index,
                        region: Region::Texture(usage.view.range()),
                        mode: usage.access,
                    },
                );
            }
            for usage in buffers {
                history.observe(
                    usage.view.allocation(),
                    Use {
                        index,
                        region: Region::Buffer(usage.view.range()),
                        mode: usage.access,
                    },
                );
            }
        }
        DependencyGraph {
            operations: self.ids().collect(),
            trailing_reads: !self.trailing_reads().is_empty(),
            hazards: history.hazards,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{ResourceLifetime, ResourceRegistry, TypedOperation, TypedWork};
    use crate::operations_tests::{buffer, id, upload};

    #[test]
    fn overlapping_and_disjoint_buffer_ranges_preserve_authored_order() {
        let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let mut registry = ResourceRegistry::default();
        let mut make = || {
            registry
                .import_buffer(
                    &buffer(
                        &device,
                        16,
                        wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                    ),
                    ResourceLifetime::FrameLocal,
                    None,
                )
                .unwrap()
        };
        let a = make();
        let b = make();
        let view = |k, r, v| registry.buffer_view(k, r, v).unwrap();
        let write = |name, r, v| {
            let mut op = upload(view(a, r, v), &[0; 4]);
            op.id = id(name);
            op
        };
        let copy = TypedOperation::new(
            id("copy\"test"),
            TypedWork::CopyBuffer {
                source: view(a, 0..4, 1),
                destination: view(b, 0..4, 1),
            },
        );
        let packet = registry
            .compile_operations(
                &device,
                vec![
                    write("write", 0..4, 1),
                    copy,
                    write("separate", 4..8, 1),
                    write("replace", 0..4, 2),
                ],
            )
            .unwrap();
        let graph = packet.dependency_graph();
        assert_eq!(
            graph
                .hazards
                .iter()
                .map(|e| (e.from, e.to, e.kind))
                .collect::<Vec<_>>(),
            [
                (0, 1, Hazard::ReadAfterWrite),
                (0, 3, Hazard::WriteAfterWrite),
                (1, 3, Hazard::WriteAfterRead)
            ]
        );
        let dot = graph.to_dot();
        assert!(dot.contains("n1 -> n2 [style=dashed]"));
        assert!(dot.contains(r#"copy\"test"#));
    }
}
