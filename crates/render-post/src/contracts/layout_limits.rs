use super::{CheckedBindings, ContractError};
use wgpu::{BindingType, BufferBindingType, ShaderStages};

const STAGES: [ShaderStages; 3] = [
    ShaderStages::VERTEX,
    ShaderStages::FRAGMENT,
    ShaderStages::COMPUTE,
];

/// Layout limits are checked before pipeline-layout creation, per packet.
pub(super) fn validate<'a>(
    device: &wgpu::Device,
    groups: impl ExactSizeIterator<Item = &'a CheckedBindings>,
) -> Result<(), ContractError> {
    let limits = device.limits();
    if groups.len() > limits.max_bind_groups as usize {
        return Err(ContractError::Pipeline);
    }
    let mut counts = LayoutCounts::default();
    for entry in groups.flat_map(CheckedBindings::layout_entries) {
        counts.count(entry)?;
    }
    counts.validate(&limits)
}

#[derive(Default)]
struct LayoutCounts {
    dynamic: [u32; 2],
    stages: [[u32; 5]; STAGES.len()],
}

impl LayoutCounts {
    fn count(&mut self, entry: &wgpu::BindGroupLayoutEntry) -> Result<(), ContractError> {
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

    fn validate(self, limits: &wgpu::Limits) -> Result<(), ContractError> {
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
