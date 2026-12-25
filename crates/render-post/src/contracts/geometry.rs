use std::ops::Range;

use super::{AccessMode, BufferUse, BufferUseKind, BufferView, ContractError, ResourceRegistry};

/// Index format and byte slice are retained together, never supplied at encoding time.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct IndexBinding {
    pub view: BufferView,
    pub format: wgpu::IndexFormat,
}

/// Vertex slots correspond exactly to the pipeline's registered vertex layouts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DrawGeometry {
    pub vertex_buffers: Vec<BufferView>,
    pub index: Option<IndexBinding>,
    pub elements: Range<u32>,
    pub base_vertex: i32,
    pub instances: Range<u32>,
    /// Draw args (index count, instance count, first index, base vertex, first instance) a
    /// dispatch or copy wrote. The instance count is then unknown, so `instances` only keeps the
    /// shape checks satisfied.
    pub indirect: Option<BufferView>,
}

/// An indexed indirect draw reads five 32-bit words.
const INDIRECT_ARGS_BYTES: u64 = 20;

#[derive(Clone, Debug)]
pub(super) struct VertexAbi {
    stride: u64,
    step: wgpu::VertexStepMode,
    end: u64,
}
impl DrawGeometry {
    /// A draw reads at least one element of one instance, and only an indexed draw has a base vertex.
    pub(super) fn check_shape(&self, slots: usize) -> Result<(), ContractError> {
        if self.elements.is_empty()
            || self.instances.is_empty()
            || self.vertex_buffers.len() != slots
            || (self.index.is_none() && self.base_vertex != 0)
            || (self.indirect.is_some() && self.index.is_none())
        {
            return Err(ContractError::Pipeline);
        }
        Ok(())
    }
    pub(super) fn register(
        &self,
        device: &wgpu::Device,
        layouts: &[Option<wgpu::VertexBufferLayout<'_>>],
    ) -> Result<Vec<VertexAbi>, ContractError> {
        self.check_shape(layouts.len())?;
        if layouts.len() > device.limits().max_vertex_buffers as usize {
            return Err(ContractError::Pipeline);
        }
        let mut locations = Vec::new();
        let abi = layouts
            .iter()
            .map(|layout| {
                let layout = layout.as_ref().ok_or(ContractError::Pipeline)?;
                let mut end = 0;
                if layout.array_stride > u64::from(device.limits().max_vertex_buffer_array_stride)
                    || !layout.array_stride.is_multiple_of(4)
                {
                    return Err(ContractError::Pipeline);
                }
                for attribute in layout.attributes {
                    if locations.contains(&attribute.shader_location)
                        || attribute.shader_location >= device.limits().max_vertex_attributes
                        || !attribute
                            .offset
                            .is_multiple_of(attribute.format.size().min(4))
                    {
                        return Err(ContractError::Pipeline);
                    }
                    locations.push(attribute.shader_location);
                    end = end.max(
                        attribute
                            .offset
                            .checked_add(attribute.format.size())
                            .ok_or(ContractError::Pipeline)?,
                    );
                }
                if end > u64::from(device.limits().max_vertex_buffer_array_stride)
                    || (layout.array_stride != 0 && end > layout.array_stride)
                {
                    return Err(ContractError::Pipeline);
                }
                Ok(VertexAbi {
                    stride: layout.array_stride,
                    step: layout.step_mode,
                    end,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.check_ranges(&abi)?;
        Ok(abi)
    }
    pub(super) fn check_ranges(&self, abi: &[VertexAbi]) -> Result<(), ContractError> {
        for (view, slot) in self.vertex_buffers.iter().zip(abi) {
            let count = match slot.step {
                wgpu::VertexStepMode::Instance if self.indirect.is_some() => {
                    return Err(ContractError::Pipeline);
                }
                wgpu::VertexStepMode::Instance => self.instances.end,
                wgpu::VertexStepMode::Vertex if self.index.is_none() => self.elements.end,
                wgpu::VertexStepMode::Vertex => 1,
            };
            let required = u64::from(count - 1)
                .checked_mul(slot.stride)
                .and_then(|offset| offset.checked_add(slot.end))
                .ok_or(ContractError::Range(view.allocation))?;
            check_slice(view, 4, wgpu::BufferUsages::VERTEX)?;
            if required > view.range.end - view.range.start {
                return Err(ContractError::Range(view.allocation));
            }
        }
        if let Some(index) = &self.index {
            let size = match index.format {
                wgpu::IndexFormat::Uint16 => 2,
                wgpu::IndexFormat::Uint32 => 4,
            };
            check_slice(&index.view, size, wgpu::BufferUsages::INDEX)?;
            if u64::from(self.elements.end) * size > index.view.range.end - index.view.range.start {
                return Err(ContractError::Range(index.view.allocation));
            }
        }
        if let Some(args) = &self.indirect {
            check_slice(args, 4, wgpu::BufferUsages::INDIRECT)?;
            if args.range.end - args.range.start != INDIRECT_ARGS_BYTES {
                return Err(ContractError::Range(args.allocation));
            }
        }
        Ok(())
    }
    /// The views the draw reads and the kind each is read as, vertex streams before the index.
    fn reads(&self) -> impl Iterator<Item = (&BufferView, BufferUseKind)> {
        self.vertex_buffers
            .iter()
            .map(|view| (view, BufferUseKind::Vertex))
            .chain(
                self.index
                    .iter()
                    .map(|index| (&index.view, BufferUseKind::Index)),
            )
            .chain(
                self.indirect
                    .iter()
                    .map(|view| (view, BufferUseKind::Indirect)),
            )
    }
    /// Whether every stream is still the registry's current backing.
    pub(super) fn check_fresh(&self, registry: &ResourceRegistry) -> Result<(), ContractError> {
        self.reads()
            .try_for_each(|(view, _)| registry.check_buffer(view))
    }
    pub(super) fn validate(
        &self,
        registry: &ResourceRegistry,
        declared: &[BufferUse],
    ) -> Result<(), ContractError> {
        for (expected, kind) in self.reads() {
            registry.check_buffer(expected)?;
            if !declared.iter().any(|usage| {
                usage.view.allocation == expected.allocation
                    && usage.view.version == expected.version
                    && usage.view.range.start <= expected.range.start
                    && usage.view.range.end >= expected.range.end
                    && usage.kind == kind
                    && usage.access == AccessMode::Read
            }) {
                return Err(ContractError::Binding(expected.allocation));
            }
        }
        Ok(())
    }
    pub(super) fn encode_bundle<'a>(&'a self, bundle: &mut wgpu::RenderBundleEncoder<'a>) {
        for (slot, view) in self.vertex_buffers.iter().enumerate() {
            bundle.set_vertex_buffer(
                u32::try_from(slot).expect("checked vertex slot"),
                view.buffer.slice(view.range.clone()),
            );
        }
        if let Some(index) = &self.index {
            bundle.set_index_buffer(
                index.view.buffer.slice(index.view.range.clone()),
                index.format,
            );
            if let Some(args) = &self.indirect {
                bundle.draw_indexed_indirect(&args.buffer, args.range.start);
            } else {
                bundle.draw_indexed(
                    self.elements.clone(),
                    self.base_vertex,
                    self.instances.clone(),
                );
            }
        } else {
            bundle.draw(self.elements.clone(), self.instances.clone());
        }
    }
    pub(super) fn encode(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        state: &mut super::pass_state::PassState,
    ) {
        for (slot, view) in self.vertex_buffers.iter().enumerate() {
            state.set_vertex_buffer(
                pass,
                u32::try_from(slot).expect("checked vertex slot"),
                view,
            );
        }
        if let Some(index) = &self.index {
            state.set_index_buffer(pass, index);
            if let Some(args) = &self.indirect {
                pass.draw_indexed_indirect(&args.buffer, args.range.start);
            } else {
                pass.draw_indexed(
                    self.elements.clone(),
                    self.base_vertex,
                    self.instances.clone(),
                );
            }
        } else {
            pass.draw(self.elements.clone(), self.instances.clone());
        }
    }
}
pub(super) fn check_slice(
    view: &BufferView,
    alignment: u64,
    usage: wgpu::BufferUsages,
) -> Result<(), ContractError> {
    if !view.range.start.is_multiple_of(alignment)
        || !view.range.end.is_multiple_of(alignment)
        || view.range.start >= view.range.end
        || view.range.end > view.buffer.size()
        || !view.buffer.usage().contains(usage)
    {
        return Err(ContractError::Binding(view.allocation));
    }
    Ok(())
}
