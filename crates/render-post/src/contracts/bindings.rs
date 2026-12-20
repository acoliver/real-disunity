use std::sync::Arc;

use super::{
    AccessMode, CheckedView, ContractError, RasterPass, ResourceLifetime, ResourceRegistry,
    ResourceUse, Semantic, TextureRange, UseKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

/// Shares the layout, bind group and immutable descriptors across compiled work.
#[derive(Clone, Debug)]
pub struct CheckedBindings(pub(super) Arc<BindingMetadata>);

#[derive(Debug)]
pub(super) struct BindingMetadata {
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) group: wgpu::BindGroup,
    pub(super) entries: Vec<TextureBinding>,
    pub(super) buffers: Vec<super::BufferUse>,
    pub(super) offsets: Vec<u32>,
    pub(super) samplers: Vec<super::SamplerBinding>,
    pub(super) layout_entries: Vec<wgpu::BindGroupLayoutEntry>,
    /// The layout-limit counts of `layout_entries`, settled when the metadata is built.
    pub(super) counts: super::layout_limits::LayoutCounts,
}
impl CheckedBindings {
    pub(super) fn counts(&self) -> &super::layout_limits::LayoutCounts {
        &self.0.counts
    }
    pub fn build(
        device: &wgpu::Device,
        registry: &ResourceRegistry,
        entries: &[TextureBinding],
    ) -> Result<Self, ContractError> {
        Self::build_with_buffers(device, registry, entries, &[])
    }
    pub fn samplers(&self) -> &[super::SamplerBinding] {
        &self.0.samplers
    }
    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.0.layout
    }
    /// The entries the layout was created from. Equal entries make one layout object, so a
    /// pipeline built against these accepts every group whose layout has the same entries.
    pub fn layout_entries(&self) -> &[wgpu::BindGroupLayoutEntry] {
        &self.0.layout_entries
    }
    pub fn group(&self) -> &wgpu::BindGroup {
        &self.0.group
    }
    pub fn validate(
        &self,
        registry: &ResourceRegistry,
        pass: &RasterPass,
    ) -> Result<(), ContractError> {
        self.validate_uses(registry, &pass.uses)
    }
    /// Whether every bound texture view is still the registry's current backing.
    pub(super) fn check_fresh_views(
        &self,
        registry: &ResourceRegistry,
    ) -> Result<(), ContractError> {
        self.0
            .entries
            .iter()
            .try_for_each(|entry| registry.check_view(&entry.view))
    }
    pub(super) fn validate_uses(
        &self,
        registry: &ResourceRegistry,
        uses: &[ResourceUse],
    ) -> Result<(), ContractError> {
        for entry in &self.0.entries {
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
            if !covered(uses, &entry.view, kind, access) {
                return Err(ContractError::Binding(entry.view.allocation));
            }
        }
        Ok(())
    }
}

/// Whether the pass declares a use for every subresource of a bound view. The first cell's use
/// is at the view's version; other cells may each be at the version they were written at.
fn covered(uses: &[ResourceUse], view: &CheckedView, kind: UseKind, access: AccessMode) -> bool {
    let bound = &view.range;
    let mut coverage = None;
    for usage in uses {
        #[cfg(debug_assertions)]
        super::texture_validation_test_support::probe();
        let declared = &usage.view.range;
        if usage.view.allocation != view.allocation
            || usage.kind != kind
            || usage.access != access
            || (declared.aspect != bound.aspect && declared.aspect != wgpu::TextureAspect::All)
            || !declared.overlaps(bound)
        {
            continue;
        }
        let matches_base = usage.view.version == view.version;
        if matches_base && declared.contains(bound) {
            return true;
        }
        let cells =
            coverage.get_or_insert_with(|| vec![false; bound.mips.len() * bound.layers.len()]);
        mark_coverage(cells, bound, declared, matches_base);
    }
    coverage.is_some_and(|cells| {
        cells.into_iter().all(|covered| {
            #[cfg(debug_assertions)]
            super::texture_validation_test_support::probe();
            covered
        })
    })
}

/// Mark the clipped layer interval in each mip row. Only a matching version can cover cell zero.
fn mark_coverage(
    cells: &mut [bool],
    bound: &TextureRange,
    declared: &TextureRange,
    matches_base: bool,
) {
    let start = declared.layers.start.saturating_sub(bound.layers.start) as usize;
    let end = (declared.layers.end.min(bound.layers.end) - bound.layers.start) as usize;
    let mips = declared.mips.start.max(bound.mips.start)..declared.mips.end.min(bound.mips.end);
    for mip in mips {
        let row = (mip - bound.mips.start) as usize * bound.layers.len();
        let first = (row + start).max(usize::from(!matches_base));
        cells[first..row + end].fill(true);
    }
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
