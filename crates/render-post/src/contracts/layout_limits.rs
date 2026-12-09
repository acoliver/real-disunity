use super::{CheckedBindings, ContractError, bindings::BindingMetadata};
use wgpu::{BindingType, BufferBindingType, ShaderStages};

const STAGES: [ShaderStages; 3] = [
    ShaderStages::VERTEX,
    ShaderStages::FRAGMENT,
    ShaderStages::COMPUTE,
];

/// A packet validates against summed layout limits, because a group that is within limits
/// alone can make a packet exceed them together. A group's own entries were already settled
/// against the same device limits when its metadata was built, so the packet check sums the
/// counts remembered on each group's metadata instead of recounting its entries.
pub(super) fn validate<'a>(
    device: &wgpu::Device,
    groups: impl ExactSizeIterator<Item = &'a CheckedBindings>,
) -> Result<(), ContractError> {
    if groups.len() > device.limits().max_bind_groups as usize {
        return Err(ContractError::Pipeline);
    }
    let mut totals = LayoutCounts::default();
    for group in groups {
        totals.merge(group.counts());
    }
    totals.validate(&device.limits())
}

impl BindingMetadata {
    /// The layout-limit counts of these immutable entries, settled when the metadata was
    /// built and remembered on it.
    pub(super) fn counts(&self) -> &LayoutCounts {
        &self.counts
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct LayoutCounts {
    dynamic: [u32; 2],
    stages: [[u32; 5]; STAGES.len()],
}

impl LayoutCounts {
    /// Counts one layout entry against these totals.
    pub(super) fn count(
        &mut self,
        entry: &wgpu::BindGroupLayoutEntry,
    ) -> Result<(), ContractError> {
        if let BindingType::Buffer {
            ty,
            has_dynamic_offset: true,
            ..
        } = entry.ty
        {
            self.dynamic[usize::from(ty != BufferBindingType::Uniform)] += 1;
        }
        if !STAGES.iter().any(|stage| entry.visibility.contains(*stage)) {
            return Ok(());
        }
        let kind = match entry.ty {
            BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                ..
            } => 0,
            BindingType::Buffer { .. } => 1,
            BindingType::Texture { .. } => 2,
            BindingType::StorageTexture { .. } => 3,
            BindingType::Sampler(_) => 4,
            _ => return Err(ContractError::Pipeline),
        };
        for (stage, counts) in STAGES.into_iter().zip(&mut self.stages) {
            counts[kind] += u32::from(entry.visibility.contains(stage));
        }
        Ok(())
    }

    fn merge(&mut self, other: &LayoutCounts) {
        for (total, count) in self.dynamic.iter_mut().zip(&other.dynamic) {
            *total += *count;
        }
        for (total, counts) in self.stages.iter_mut().zip(&other.stages) {
            for (total, count) in total.iter_mut().zip(counts) {
                *total += *count;
            }
        }
    }

    pub(super) fn validate(self, limits: &wgpu::Limits) -> Result<(), ContractError> {
        let maxima = [
            limits.max_uniform_buffers_per_shader_stage,
            limits.max_storage_buffers_per_shader_stage,
            limits.max_sampled_textures_per_shader_stage,
            limits.max_storage_textures_per_shader_stage,
            limits.max_samplers_per_shader_stage,
        ];
        if self.dynamic[0] > limits.max_dynamic_uniform_buffers_per_pipeline_layout
            || self.dynamic[1] > limits.max_dynamic_storage_buffers_per_pipeline_layout
            || self.stages.into_iter().any(|counts| {
                counts
                    .into_iter()
                    .zip(maxima)
                    .any(|(count, max)| count > max)
            })
        {
            return Err(ContractError::Pipeline);
        }
        Ok(())
    }
}
