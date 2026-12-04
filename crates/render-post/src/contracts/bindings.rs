use super::{
    AccessMode, CheckedView, ContractError, RasterPass, ResourceLifetime, ResourceRegistry,
    ResourceUse, Semantic, UseKind,
};

#[derive(Clone, Copy, Debug)]
pub enum TextureBindingKind {
    Sampled(wgpu::TextureSampleType),
    Storage(wgpu::StorageTextureAccess),
}
#[derive(Clone, Debug)]
pub struct TextureBinding {
    pub binding: u32,
    pub visibility: wgpu::ShaderStages,
    pub view: CheckedView,
    pub samples: u32,
    pub semantic: Semantic,
    pub kind: TextureBindingKind,
}

/// Owns the actual layout, bind group and entries used to create them.
#[derive(Clone, Debug)]
pub struct CheckedBindings {
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) group: wgpu::BindGroup,
    pub(super) entries: Vec<TextureBinding>,
    pub(super) buffers: Vec<super::BufferBinding>,
    pub(super) offsets: Vec<u32>,
    pub(super) samplers: Vec<super::SamplerBinding>,
    pub(super) layout_entries: Vec<wgpu::BindGroupLayoutEntry>,
}
impl CheckedBindings {
    pub fn build(
        device: &wgpu::Device,
        registry: &ResourceRegistry,
        entries: &[TextureBinding],
    ) -> Result<Self, ContractError> {
        Self::build_with_buffers(device, registry, entries, &[])
    }
    pub fn samplers(&self) -> &[super::SamplerBinding] {
        &self.samplers
    }
    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }
    /// The entries the layout was created from. Equal entries make one layout object, so a
    /// pipeline built against these accepts every group whose layout has the same entries.
    pub fn layout_entries(&self) -> &[wgpu::BindGroupLayoutEntry] {
        &self.layout_entries
    }
    pub fn group(&self) -> &wgpu::BindGroup {
        &self.group
    }
    pub fn validate(
        &self,
        registry: &ResourceRegistry,
        pass: &RasterPass,
    ) -> Result<(), ContractError> {
        for entry in &self.entries {
            registry.check_view(&entry.view)?;
            let (kind, access) = match entry.kind {
                TextureBindingKind::Sampled(_) => (UseKind::Sampled, AccessMode::Read),
                TextureBindingKind::Storage(wgpu::StorageTextureAccess::ReadOnly) => {
                    (UseKind::Storage, AccessMode::Read)
                }
                TextureBindingKind::Storage(wgpu::StorageTextureAccess::WriteOnly) => {
                    (UseKind::Storage, AccessMode::Write)
                }
                TextureBindingKind::Storage(_) => (UseKind::Storage, AccessMode::ReadWrite),
            };
            if !covered(&pass.uses, &entry.view, kind, access) {
                return Err(ContractError::Binding(entry.view.allocation));
            }
        }
        Ok(())
    }
}

/// Whether the pass declares a use for every level of a bound view. The base level's use is at
/// the view's version; each later level may be covered by a use at the version that level was
/// written at, so a mip chain whose levels were written one at a time binds as one view. The
/// versions themselves are checked against the frame's writes with the uses.
fn covered(uses: &[ResourceUse], view: &CheckedView, kind: UseKind, access: AccessMode) -> bool {
    let matches = |usage: &&ResourceUse, mip: u32| {
        let mut level = view.range.clone();
        level.mips = mip..mip + 1;
        usage.view.allocation == view.allocation
            && level.contains(&usage.view.range)
            && usage.view.range.layers.len() == 1
            && usage.kind == kind
            && usage.access == access
    };
    let base = view.range.mips.start;
    view.range.mips.clone().all(|mip| {
        view.range.layers.clone().all(|layer| {
            uses.iter().any(|usage| {
                matches(&usage, mip)
                    && usage.view.range.layers.start == layer
                    && (mip != base
                        || layer != view.range.layers.start
                        || usage.view.version == view.version)
            })
        })
    })
}

pub(super) fn check_layout(
    device: &wgpu::Device,
    entries: &[TextureBinding],
    index: usize,
) -> Result<(), ContractError> {
    let entry = &entries[index];
    let limits = device.limits();
    if entry.binding >= limits.max_bindings_per_bind_group
        || wgpu::ShaderStages::from_bits(entry.visibility.bits()).is_none()
        || entries[..index]
            .iter()
            .any(|other| other.binding == entry.binding)
    {
        return Err(ContractError::BindingLayout(entry.view.allocation));
    }
    for stage in [
        wgpu::ShaderStages::VERTEX,
        wgpu::ShaderStages::FRAGMENT,
        wgpu::ShaderStages::COMPUTE,
    ] {
        let visible = entries
            .iter()
            .filter(|entry| entry.visibility.contains(stage));
        let sampled = visible
            .clone()
            .filter(|entry| matches!(entry.kind, TextureBindingKind::Sampled(_)))
            .count();
        let storage = visible
            .filter(|entry| matches!(entry.kind, TextureBindingKind::Storage(_)))
            .count();
        if sampled > limits.max_sampled_textures_per_shader_stage as usize
            || storage > limits.max_storage_textures_per_shader_stage as usize
        {
            return Err(ContractError::BindingLayout(entry.view.allocation));
        }
    }
    Ok(())
}

pub(super) fn check_entry(
    device: &wgpu::Device,
    registry: &ResourceRegistry,
    entry: &TextureBinding,
) -> Result<(), ContractError> {
    registry.check_view(&entry.view)?;
    let allocation = registry.allocation(entry.view.allocation)?;
    let texture = &allocation.texture;
    let usage = match entry.kind {
        TextureBindingKind::Sampled(sample_type) => {
            check_sample_type(device, entry, sample_type)?;
            wgpu::TextureUsages::TEXTURE_BINDING
        }
        TextureBindingKind::Storage(access) => {
            check_storage(device, entry, access)?;
            if access != wgpu::StorageTextureAccess::ReadOnly
                && allocation.lifetime == ResourceLifetime::ImportedReadOnly
            {
                return Err(ContractError::ReadOnly(allocation.key));
            }
            wgpu::TextureUsages::STORAGE_BINDING
        }
    };
    if entry.samples != texture.sample_count()
        || entry.semantic != allocation.semantic
        || !entry.view.usage().contains(usage)
    {
        return Err(ContractError::Binding(allocation.key));
    }
    Ok(())
}

fn check_sample_type(
    device: &wgpu::Device,
    entry: &TextureBinding,
    sample_type: wgpu::TextureSampleType,
) -> Result<(), ContractError> {
    use wgpu::TextureSampleType as Type;
    let actual = entry
        .view
        .format()
        .sample_type(Some(entry.view.range.aspect), Some(device.features()));
    let compatible = actual == Some(sample_type)
        || matches!(
            (actual, sample_type),
            (
                Some(Type::Float { .. } | Type::Depth),
                Type::Float { filterable: false }
            )
        );
    if !compatible
        || (entry.samples > 1
            && (entry.view.range.layers.len() != 1
                || sample_type == Type::Float { filterable: true }))
    {
        return Err(ContractError::SampleType(entry.view.allocation));
    }
    Ok(())
}

fn check_storage(
    device: &wgpu::Device,
    entry: &TextureBinding,
    access: wgpu::StorageTextureAccess,
) -> Result<(), ContractError> {
    use wgpu::{StorageTextureAccess as Access, TextureFormatFeatureFlags as Flags};
    let required = match access {
        Access::ReadOnly => Flags::STORAGE_READ_ONLY,
        Access::WriteOnly => Flags::STORAGE_WRITE_ONLY,
        Access::ReadWrite => Flags::STORAGE_READ_WRITE,
        Access::Atomic => Flags::STORAGE_ATOMIC,
    };
    let features = device.features();
    if matches!(
        entry.view.dimension,
        wgpu::TextureViewDimension::Cube | wgpu::TextureViewDimension::CubeArray
    ) || entry.samples != 1
        || entry.view.range.mips.len() != 1
        || !entry
            .view
            .format()
            .guaranteed_format_features(features)
            .flags
            .contains(required)
        || (access == Access::Atomic
            && (!features.contains(wgpu::Features::TEXTURE_ATOMIC)
                || !entry
                    .view
                    .usage()
                    .contains(wgpu::TextureUsages::STORAGE_ATOMIC)))
        || (access != Access::ReadOnly
            && entry.visibility.contains(wgpu::ShaderStages::VERTEX)
            && !features.contains(wgpu::Features::VERTEX_WRITABLE_STORAGE))
    {
        return Err(ContractError::StorageAccess {
            allocation: entry.view.allocation,
            format: entry.view.format(),
            access,
        });
    }
    Ok(())
}

pub(super) fn binding_type(
    entry: &TextureBinding,
    registry: &ResourceRegistry,
) -> Result<wgpu::BindingType, ContractError> {
    registry.check_view(&entry.view)?;
    let view_dimension = entry.view.dimension;
    Ok(match entry.kind {
        TextureBindingKind::Sampled(sample_type) => wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: entry.samples > 1,
        },
        TextureBindingKind::Storage(access) => wgpu::BindingType::StorageTexture {
            access,
            format: entry.view.format(),
            view_dimension,
        },
    })
}
