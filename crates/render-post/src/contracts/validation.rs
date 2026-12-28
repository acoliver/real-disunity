use super::registry::Allocation;
use super::{
    AccessMode, AllocationKey, CheckedView, CompiledRaster, ContractError, RasterPass,
    ResourceLifetime, ResourceRegistry, ResourceUse, UseKind,
};
use crate::AttachmentLoad;
use crate::plan_hash::PlanMap;

#[derive(Clone, Copy)]
pub(super) struct TextureAccess<'a> {
    pub view: &'a CheckedView,
    pub before: Option<u32>,
    pub access: AccessMode,
    pub kind: UseKind,
    pub store: bool,
}

impl<'a> From<&'a ResourceUse> for TextureAccess<'a> {
    fn from(usage: &'a ResourceUse) -> Self {
        Self {
            view: &usage.view,
            before: usage.before,
            access: usage.access,
            kind: usage.kind,
            store: usage.store,
        }
    }
}

impl TextureAccess<'_> {
    pub(super) fn into_owned(self) -> ResourceUse {
        ResourceUse {
            view: self.view.clone(),
            before: self.before,
            access: self.access,
            kind: self.kind,
            store: self.store,
        }
    }
}

pub(super) type Cell = (AllocationKey, u32, u32, u8);
#[derive(Default)]
pub(super) struct Versions(PlanMap<Cell, (Option<u32>, Option<u32>)>);

impl Versions {
    /// The readable and last versions of one cell: its imported contents until a write.
    pub(super) fn cell(&self, cell: Cell, initial: Option<u32>) -> (Option<u32>, Option<u32>) {
        self.0.get(&cell).copied().unwrap_or((initial, initial))
    }

    pub(super) fn set_cell(&mut self, cell: Cell, state: (Option<u32>, Option<u32>)) {
        self.0.insert(cell, state);
    }

    pub(super) fn versions_of(
        &self,
        registry: &ResourceRegistry,
        key: AllocationKey,
        mip: u32,
        layer: u32,
    ) -> Result<(Option<u32>, Option<u32>), ContractError> {
        let allocation = registry.allocation(key)?;
        let aspects = aspect_cells(allocation.texture.format(), wgpu::TextureAspect::All);
        let mut cells = aspects.iter().map(|aspect| {
            self.0
                .get(&(key, mip, layer, *aspect))
                .copied()
                .unwrap_or((allocation.initial, allocation.initial))
        });
        let (first, mut high) = cells.next().expect("texture has an aspect");
        let mut current = first;
        for (readable, version) in cells {
            if readable != first {
                current = None;
            }
            high = high.max(version);
        }
        Ok((current, high))
    }
}

impl ResourceRegistry {
    /// Checks all declarations before uploads or command encoding. Never sorts or culls.
    pub fn compile(
        &self,
        device: &wgpu::Device,
        passes: &[RasterPass],
    ) -> Result<CompiledRaster, ContractError> {
        self.validate_raster(device, passes)?;
        Ok(CompiledRaster {
            passes: passes.to_vec(),
            labels: passes
                .iter()
                .map(|pass| crate::PassId::Operation(pass.id).to_string())
                .collect(),
        })
    }
    pub(super) fn validate_raster(
        &self,
        device: &wgpu::Device,
        passes: &[RasterPass],
    ) -> Result<(), ContractError> {
        self.validate_raster_after(device, &[], passes)
    }
    /// As [`Self::validate_raster`], after `leading`: writes made before the first pass, such
    /// as a frame's prepared writes, whose versions the passes then read.
    pub(super) fn validate_raster_after(
        &self,
        device: &wgpu::Device,
        leading: &[ResourceUse],
        passes: &[RasterPass],
    ) -> Result<(), ContractError> {
        let mut versions = Versions::default();
        for usage in leading {
            validate_use(self, usage.into(), &mut versions)?;
        }
        for (index, pass) in passes.iter().enumerate() {
            if passes[..index].iter().any(|other| other.id == pass.id) {
                return Err(ContractError::Raster(pass.id));
            }
            for binding in &pass.bindings {
                binding.validate_buffers(self, &[])?;
            }
            self.validate_pass(device, pass, &mut versions)
                .map_err(|source| ContractError::Pass {
                    pass: pass.id,
                    source: Box::new(source),
                })?;
        }
        Ok(())
    }
    pub(super) fn validate_pass(
        &self,
        device: &wgpu::Device,
        pass: &RasterPass,
        versions: &mut Versions,
    ) -> Result<(), ContractError> {
        validate_attachments(self, device, pass)?;
        for usage in pass.uses.iter() {
            if matches!(usage.kind, UseKind::Copy | UseKind::Attachment) {
                return Err(ContractError::Binding(usage.view.allocation));
            }
        }
        for binding in &pass.bindings {
            binding.validate(self, pass)?;
        }
        self.validate_texture_uses(device, pass.accesses(), versions)
    }

    /// Checks what one pass samples and writes: each use against its view, and against the
    /// earlier uses of the pass that overlap it, then the versions it reads and makes.
    pub(super) fn validate_accesses(
        &self,
        device: &wgpu::Device,
        accesses: &[ResourceUse],
        versions: &mut Versions,
    ) -> Result<(), ContractError> {
        self.validate_texture_uses(device, accesses.iter().map(TextureAccess::from), versions)
    }

    fn validate_texture_uses<'a>(
        &self,
        device: &wgpu::Device,
        accesses: impl Iterator<Item = TextureAccess<'a>> + Clone,
        versions: &mut Versions,
    ) -> Result<(), ContractError> {
        let mut hazards = super::texture_hazards::TextureHazards::new(device, accesses.clone());
        self.validate_texture_sequence(accesses.map(Ok), |usage| hazards.check(usage), versions)
    }

    pub(super) fn validate_texture_sequence<'a>(
        &self,
        accesses: impl Iterator<Item = Result<TextureAccess<'a>, ContractError>>,
        mut check: impl FnMut(TextureAccess<'a>) -> Result<(), ContractError>,
        versions: &mut Versions,
    ) -> Result<(), ContractError> {
        // Finish all view, usage and hazard checks before checking any producer version.
        let mut checked = smallvec::SmallVec::<[_; 8]>::new();
        for usage in accesses {
            let usage = usage?;
            let allocation = self.checked_view(usage.view)?;
            validate_usage(allocation, usage)?;
            check(usage)?;
            checked.push((usage, allocation));
        }
        for (usage, allocation) in checked {
            validate_versions(allocation, usage, versions)?;
        }
        Ok(())
    }
}

pub(super) fn validate_use(
    registry: &ResourceRegistry,
    usage: TextureAccess<'_>,
    versions: &mut Versions,
) -> Result<(), ContractError> {
    let allocation = registry.checked_view(usage.view)?;
    validate_usage(allocation, usage)?;
    validate_versions(allocation, usage, versions)
}

pub(super) fn validate_usage(
    allocation: &Allocation,
    usage: TextureAccess<'_>,
) -> Result<(), ContractError> {
    let writes = usage.access != AccessMode::Read;
    if writes && allocation.lifetime == ResourceLifetime::ImportedReadOnly {
        return Err(ContractError::ReadOnly(allocation.key));
    }
    let required = match (usage.kind, usage.access) {
        (UseKind::Attachment, _) => wgpu::TextureUsages::RENDER_ATTACHMENT,
        (UseKind::Sampled, AccessMode::Read) => wgpu::TextureUsages::TEXTURE_BINDING,
        (UseKind::Storage, _) => wgpu::TextureUsages::STORAGE_BINDING,
        (UseKind::Copy, AccessMode::Read) => wgpu::TextureUsages::COPY_SRC,
        (UseKind::Copy, AccessMode::Write | AccessMode::ReadWrite) => wgpu::TextureUsages::COPY_DST,
        _ => return Err(ContractError::Binding(allocation.key)),
    };
    if !usage.view.usage().contains(required)
        || (usage.access == AccessMode::Write && usage.before.is_some())
        || (usage.access != AccessMode::Write && usage.before.is_none())
    {
        return Err(ContractError::Binding(allocation.key));
    }
    Ok(())
}

fn validate_versions(
    allocation: &Allocation,
    usage: TextureAccess<'_>,
    versions: &mut Versions,
) -> Result<(), ContractError> {
    let aspects = aspect_cells(allocation.texture.format(), usage.view.range.aspect);
    for mip in usage.view.range.mips.clone() {
        for layer in usage.view.range.layers.clone() {
            for &aspect in aspects {
                let cell = versions
                    .0
                    .entry((allocation.key, mip, layer, aspect))
                    .or_insert((allocation.initial, allocation.initial));
                validate_cell(allocation.key, usage, cell)?;
            }
        }
    }
    Ok(())
}
fn validate_cell(
    key: AllocationKey,
    usage: TextureAccess<'_>,
    cell: &mut (Option<u32>, Option<u32>),
) -> Result<(), ContractError> {
    if usage.access != AccessMode::Write && (cell.0.is_none() || cell.0 != usage.before) {
        return Err(ContractError::Producer(key));
    }
    let version = usage.view.version;
    if usage.access == AccessMode::Read {
        if usage.before != Some(version) {
            return Err(ContractError::Producer(key));
        }
    } else {
        if cell.1.is_some_and(|previous| version <= previous) {
            return Err(ContractError::Producer(key));
        }
        *cell = (usage.store.then_some(version), Some(version));
    }
    Ok(())
}
pub(super) fn aspect_cells(
    format: wgpu::TextureFormat,
    aspect: wgpu::TextureAspect,
) -> &'static [u8] {
    match aspect {
        wgpu::TextureAspect::DepthOnly => &[1],
        wgpu::TextureAspect::StencilOnly => &[2],
        _ if format.has_depth_aspect() && format.has_stencil_aspect() => &[1, 2],
        _ if format.has_depth_aspect() => &[1],
        _ if format.has_stencil_aspect() => &[2],
        _ => &[0],
    }
}

fn validate_attachments(
    registry: &ResourceRegistry,
    device: &wgpu::Device,
    pass: &RasterPass,
) -> Result<(), ContractError> {
    let limits = device.limits();
    if (pass.colors.iter().all(Option::is_none) && pass.depth.is_none())
        || pass.colors.len() > limits.max_color_attachments as usize
        || pass.bindings.len() > limits.max_bind_groups as usize
    {
        return Err(ContractError::Raster(pass.id));
    }
    let mut shape = None;
    let mut total_bytes: u32 = 0;
    for color in pass.colors.iter().flatten() {
        let actual = attachment_shape(registry, device, &color.view, false)?;
        let format = color.view.format();
        let alignment = format
            .target_component_alignment()
            .expect("validated color format");
        total_bytes = total_bytes.next_multiple_of(alignment)
            + format
                .target_pixel_byte_cost()
                .expect("validated color format");
        if shape.is_some_and(|expected| expected != actual) || !valid_color_load(color.load) {
            return Err(ContractError::Raster(pass.id));
        }
        shape = Some(actual);
        validate_load(color.load, color.before, pass)?;
        if let Some(resolve) = &color.resolve {
            validate_resolve(registry, device, &color.view, resolve, pass)?;
        }
    }
    let limit = limits.max_color_attachment_bytes_per_sample;
    if total_bytes > limit {
        return Err(ContractError::ColorAttachmentBytes {
            total: total_bytes,
            limit,
        });
    }
    if let Some(depth) = &pass.depth {
        let actual = attachment_shape(registry, device, &depth.view, true)?;
        if shape.is_some_and(|expected| expected != actual)
            || !matches!(
                depth.load,
                AttachmentLoad::Load | AttachmentLoad::ClearDepth(_)
            )
            || matches!(depth.load, AttachmentLoad::ClearDepth(value) if !value.is_finite() || !(0.0..=1.0).contains(&value))
            || (depth.read_only
                && (depth.load != AttachmentLoad::Load || depth.store != wgpu::StoreOp::Store))
        {
            return Err(ContractError::Raster(pass.id));
        }
        validate_load(depth.load, depth.before, pass)?;
    }
    Ok(())
}
fn valid_color_load(load: AttachmentLoad) -> bool {
    match load {
        AttachmentLoad::Load => true,
        AttachmentLoad::ClearColor(color) => [color.r, color.g, color.b, color.a]
            .iter()
            .all(|value| value.is_finite()),
        AttachmentLoad::ClearDepth(_) => false,
    }
}
fn validate_load(
    load: AttachmentLoad,
    before: Option<u32>,
    pass: &RasterPass,
) -> Result<(), ContractError> {
    if (load == AttachmentLoad::Load) != before.is_some() {
        return Err(ContractError::Raster(pass.id));
    }
    Ok(())
}
fn attachment_shape(
    registry: &ResourceRegistry,
    device: &wgpu::Device,
    view: &CheckedView,
    depth: bool,
) -> Result<([u32; 2], u32), ContractError> {
    let texture = &registry.checked_view(view)?.texture;
    let format = view.format();
    let device_features = device.features();
    let features = format.guaranteed_format_features(device_features);
    if view.range.mips.len() != 1
        || view.range.layers.len() != 1
        || format.is_depth_stencil_format() != depth
        || (depth
            && (!format.has_depth_aspect()
                || view.range.aspect == wgpu::TextureAspect::StencilOnly))
        || !features
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
        || !crate::frame::sample_count_admissible(
            format,
            texture.sample_count(),
            device_features.contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES),
        )
    {
        return Err(ContractError::Binding(view.allocation));
    }
    Ok((
        [
            (texture.width() >> view.range.mips.start).max(1),
            (texture.height() >> view.range.mips.start).max(1),
        ],
        texture.sample_count(),
    ))
}
pub(super) fn validate_resolve(
    registry: &ResourceRegistry,
    device: &wgpu::Device,
    source: &CheckedView,
    target: &CheckedView,
    pass: &RasterPass,
) -> Result<(), ContractError> {
    let (source_size, samples) = attachment_shape(registry, device, source, false)?;
    let (target_size, target_samples) = attachment_shape(registry, device, target, false)?;
    let source_allocation = registry.allocation(source.allocation)?;
    let target_allocation = registry.allocation(target.allocation)?;
    if samples == 1
        || target_samples != 1
        || source_size != target_size
        || source.format() != target.format()
        || source_allocation.semantic != target_allocation.semantic
        || !source
            .format()
            .guaranteed_format_features(device.features())
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
    {
        return Err(ContractError::Raster(pass.id));
    }
    Ok(())
}

pub(super) fn validate_resolves(
    registry: &ResourceRegistry,
    device: &wgpu::Device,
    pass: &RasterPass,
) -> Result<(), ContractError> {
    for color in pass.colors.iter().flatten() {
        if let Some(target) = &color.resolve {
            validate_resolve(registry, device, &color.view, target, pass)?;
        }
    }
    Ok(())
}
