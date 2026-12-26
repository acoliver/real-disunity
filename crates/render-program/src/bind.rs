//! Bind groups built from the resources a draw or dispatch names.

use std::sync::Arc;

use worldrunner_render_gpu::census::Tracked;
use worldrunner_render_post::PreparedWrite;
use worldrunner_render_post::contracts::TextureRange;

use crate::binding::{BindingAddress, BindingSource, EngineSemantic};
use crate::budget::Reservation;
use crate::error::{ProgramError, StorageImageError};
use crate::import::{Import, ImportedResource, whole_range};
use crate::layout::Slot;
use crate::program::{ComputeProgram, GpuLayout};
use crate::resources::{BoundResource, Resource};
use crate::runtime::ProgramRuntime;
use crate::set::{ImportTable, PreparedSet};

/// A constant buffer that belongs to one prepared draw rather than to a handle: the bytes a
/// material's properties packed when the draw was prepared.
#[derive(Clone)]
pub(crate) struct Snapshot {
    pub(crate) at: BindingAddress,
    pub(crate) buffer: Tracked<wgpu::Buffer>,
    pub(crate) len: u64,
    pub(crate) reservation: Arc<Reservation>,
}

impl ProgramRuntime {
    /// One bind group for each descriptor set the program uses, with the fixed sampler at
    /// every sampler binding and `snapshots` filling the buffer bindings they are at.
    ///
    /// # Errors
    /// Fails when a binding has no resource, a resource names no binding or the wrong kind of
    /// binding, or a buffer is smaller than the shader needs.
    pub(crate) fn bind_groups_with(
        &self,
        gpu: &GpuLayout,
        bound: &[BoundResource],
        snapshots: &[Snapshot],
    ) -> Result<Vec<(u32, wgpu::BindGroup)>, ProgramError> {
        self.bind_groups_importing(gpu, bound, snapshots, &[])
    }

    /// Like [`bind_groups_with`](Self::bind_groups_with), with `imports` filling the bindings
    /// the program sources from an engine semantic.
    ///
    /// # Errors
    /// Also fails when a binding that takes an import has none, when an import is given twice
    /// or names no binding, and when an import is not the kind of resource its binding is.
    pub(crate) fn bind_groups_importing(
        &self,
        gpu: &GpuLayout,
        bound: &[BoundResource],
        snapshots: &[Snapshot],
        imports: &[Import],
    ) -> Result<Vec<(u32, wgpu::BindGroup)>, ProgramError> {
        self.bind_groups_sharing(gpu, (bound, snapshots, imports), &[])
    }

    /// Like [`bind_groups_importing`](Self::bind_groups_importing), with the groups of `prepared`
    /// used for their sets instead of building one.
    ///
    /// # Errors
    /// Also fails when a prepared set is given twice, is for a set the pass owner binds, does not
    /// fit the program's layout at its set, or when the draw also gives that set resources.
    pub(crate) fn bind_groups_sharing(
        &self,
        gpu: &GpuLayout,
        (bound, snapshots, imports): (&[BoundResource], &[Snapshot], &[Import]),
        prepared: &[&PreparedSet],
    ) -> Result<Vec<(u32, wgpu::BindGroup)>, ProgramError> {
        check_prepared(gpu, prepared, self.registry.runtime())?;
        check_bound(gpu, bound, snapshots, prepared)?;
        check_imports(gpu, imports, prepared)?;
        self.check_aliasing(gpu, bound, imports)?;
        let sources = Sources {
            bound,
            snapshots,
            imports: Imports::List(imports),
        };
        let mut groups = Vec::new();
        for (set, layout) in (0..).zip(&gpu.groups) {
            let Some(layout) = layout else { continue };
            if gpu.is_external(set) {
                continue;
            }
            if let Some(ready) = prepared.iter().find(|ready| ready.set == set) {
                groups.push((set, ready.group.clone()));
                continue;
            }
            groups.push((set, self.build_group(gpu, (set, layout), sources)?));
        }
        Ok(groups)
    }

    /// The bind group for `set`, built from `sources`.
    pub(crate) fn build_group(
        &self,
        gpu: &GpuLayout,
        (set, layout): (u32, &wgpu::BindGroupLayout),
        sources: Sources<'_>,
    ) -> Result<wgpu::BindGroup, ProgramError> {
        let mut resolved = Vec::new();
        for slot in gpu.layout.slots().iter().filter(|s| s.set == set) {
            resolved.push((slot.binding, self.slot_resource(slot, sources)?));
        }
        let entries: Vec<_> = resolved
            .iter()
            .map(|(binding, resource)| wgpu::BindGroupEntry {
                binding: *binding,
                resource: resource.entry(),
            })
            .collect();
        let group = self.guarded(|| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-program bind group"),
                layout,
                entries: &entries,
            })
        })?;
        self.counters.bind_group_built();
        Ok(group)
    }

    fn slot_resource<'a>(
        &'a self,
        slot: &Slot,
        Sources {
            bound,
            snapshots,
            imports,
        }: Sources<'a>,
    ) -> Result<Resolved<'a>, ProgramError> {
        if let BindingSource::Engine(semantic) = &slot.source {
            let import = imports
                .find(semantic)
                .ok_or_else(|| ProgramError::MissingImport {
                    semantic: semantic.to_string(),
                    set: slot.set,
                    binding: slot.binding,
                })?;
            return imported_resource(&self.device, slot, import).map(Resolved::Borrowed);
        }
        if let wgpu::BindingType::Sampler(kind) = slot.ty {
            let sampler = if kind == wgpu::SamplerBindingType::NonFiltering {
                &self.non_filtering_sampler
            } else {
                &self.sampler
            };
            return Ok(Resolved::Borrowed(wgpu::BindingResource::Sampler(
                sampler.sampler(),
            )));
        }
        let address = BindingAddress {
            set: slot.set,
            binding: slot.binding,
        };
        if let Some(snapshot) = snapshots.iter().find(|snapshot| snapshot.at == address) {
            return snapshot_resource(slot, snapshot).map(Resolved::Borrowed);
        }
        let missing = ProgramError::MissingBinding {
            set: slot.set,
            binding: slot.binding,
        };
        let item = bound
            .iter()
            .find(|b| (b.set, b.binding) == (slot.set, slot.binding))
            .ok_or(missing)?;
        self.bound_resource(slot, item.resource)
    }

    fn bound_resource<'a>(
        &'a self,
        slot: &Slot,
        resource: Resource,
    ) -> Result<Resolved<'a>, ProgramError> {
        match (&slot.ty, resource) {
            (wgpu::BindingType::Buffer { .. }, Resource::Buffer(handle)) => {
                let entry = self.store.buffer(handle)?;
                if entry.len < slot.min_size {
                    return Err(ProgramError::BufferTooSmall {
                        set: slot.set,
                        binding: slot.binding,
                        needed: slot.min_size,
                        have: entry.len,
                    });
                }
                Ok(Resolved::Borrowed(entry.buffer.as_entire_binding()))
            }
            (wgpu::BindingType::Texture { .. }, Resource::Texture(handle)) => {
                let entry = self.store.texture(handle)?;
                check_texture(
                    slot,
                    &entry.texture,
                    entry.dimension,
                    self.device.features(),
                )?;
                Ok(Resolved::Borrowed(wgpu::BindingResource::TextureView(
                    &entry.view,
                )))
            }
            (
                wgpu::BindingType::StorageTexture { view_dimension, .. },
                Resource::Texture(handle),
            ) => {
                let entry = self.store.texture(handle)?;
                check_storage_image(slot, &entry.texture, None)?;
                // A storage binding takes one mip level, so the view is made for the slot.
                let view = self.guarded(|| {
                    entry.texture.create_view(&wgpu::TextureViewDescriptor {
                        label: Some("render-program storage view"),
                        dimension: Some(*view_dimension),
                        base_mip_level: 0,
                        mip_level_count: Some(1),
                        ..wgpu::TextureViewDescriptor::default()
                    })
                })?;
                Ok(Resolved::Owned(view))
            }
            (expected, found) => Err(ProgramError::WrongResource {
                set: slot.set,
                binding: slot.binding,
                expected: format!("{expected:?}"),
                found: format!("{found:?}"),
            }),
        }
    }
}

/// What a slot's bind group entry holds: a resource that outlives the group's construction, or a
/// view made for the slot, which does not.
enum Resolved<'a> {
    Borrowed(wgpu::BindingResource<'a>),
    Owned(wgpu::TextureView),
}

impl Resolved<'_> {
    fn entry(&self) -> wgpu::BindingResource<'_> {
        match self {
            Self::Borrowed(resource) => resource.clone(),
            Self::Owned(view) => wgpu::BindingResource::TextureView(view),
        }
    }
}

/// The imported resource as the binding's entry, when it is the kind of resource the binding is.
pub(crate) fn imported_resource<'a>(
    device: &wgpu::Device,
    slot: &Slot,
    resource: &'a ImportedResource,
) -> Result<wgpu::BindingResource<'a>, ProgramError> {
    match (&slot.ty, resource) {
        (wgpu::BindingType::Buffer { .. }, ImportedResource::Buffer(buffer)) => {
            if buffer.size() < slot.min_size {
                return Err(ProgramError::BufferTooSmall {
                    set: slot.set,
                    binding: slot.binding,
                    needed: slot.min_size,
                    have: buffer.size(),
                });
            }
            Ok(buffer.as_entire_binding())
        }
        (
            wgpu::BindingType::Buffer { ty, .. },
            ImportedResource::BufferRange {
                buffer,
                offset,
                size,
            },
        ) => buffer_range(device, (slot, *ty), (buffer, *offset, *size)),
        (wgpu::BindingType::Texture { .. }, ImportedResource::Texture(texture)) => {
            check_texture(slot, &texture.texture, texture.dimension, device.features())?;
            Ok(wgpu::BindingResource::TextureView(&texture.view))
        }
        (wgpu::BindingType::StorageTexture { .. }, ImportedResource::Texture(texture)) => {
            check_storage_image(slot, &texture.texture, Some(texture.dimension))?;
            Ok(wgpu::BindingResource::TextureView(&texture.view))
        }
        (wgpu::BindingType::Sampler(_), ImportedResource::Sampler(sampler)) => {
            Ok(wgpu::BindingResource::Sampler(sampler))
        }
        (expected, found) => Err(ProgramError::WrongResource {
            set: slot.set,
            binding: slot.binding,
            expected: format!("{expected:?}"),
            found: found.describe().to_owned(),
        }),
    }
}

/// `size` bytes of `buffer` from `offset` as the binding of a buffer slot, when the offset is a
/// multiple of the device's alignment for the slot's kind of buffer, the range lies within the
/// buffer and is at least as large as the slot needs. A range cannot be empty.
fn buffer_range<'a>(
    device: &wgpu::Device,
    (slot, ty): (&Slot, wgpu::BufferBindingType),
    (buffer, offset, size): (&'a wgpu::Buffer, u64, u64),
) -> Result<wgpu::BindingResource<'a>, ProgramError> {
    let limits = device.limits();
    let alignment = u64::from(match ty {
        wgpu::BufferBindingType::Uniform => limits.min_uniform_buffer_offset_alignment,
        wgpu::BufferBindingType::Storage { .. } => limits.min_storage_buffer_offset_alignment,
    });
    let (set, binding) = (slot.set, slot.binding);
    if !offset.is_multiple_of(alignment) {
        return Err(ProgramError::BufferRangeMisaligned {
            set,
            binding,
            offset,
            alignment,
        });
    }
    let len = buffer.size();
    if offset.checked_add(size).is_none_or(|end| end > len) {
        return Err(ProgramError::BufferRangePastBuffer {
            set,
            binding,
            offset,
            size,
            len,
        });
    }
    let needed = slot.min_size.max(1);
    let Some(bound) = std::num::NonZeroU64::new(size).filter(|size| size.get() >= needed) else {
        return Err(ProgramError::BufferTooSmall {
            set,
            binding,
            needed,
            have: size,
        });
    };
    Ok(wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer,
        offset,
        size: Some(bound),
    }))
}

/// Everything a bind group's slots are filled from.
#[derive(Clone, Copy)]
pub(crate) struct Sources<'a> {
    pub(crate) bound: &'a [BoundResource],
    pub(crate) snapshots: &'a [Snapshot],
    pub(crate) imports: Imports<'a>,
}

/// Where the imports of an engine semantic are looked up.
#[derive(Clone, Copy)]
pub(crate) enum Imports<'a> {
    /// A draw's list, which must hold each import once.
    List(&'a [Import]),
    /// A table, which may hold entries nothing takes.
    Table(&'a ImportTable),
}

impl<'a> Imports<'a> {
    fn find(self, semantic: &EngineSemantic) -> Option<&'a ImportedResource> {
        match self {
            Self::List(imports) => imports
                .iter()
                .find(|import| &import.semantic == semantic)
                .map(|import| &import.resource),
            Self::Table(table) => table.get(semantic),
        }
    }
}

/// The prepared sets are given once each, for sets the runtime builds, with the layout the
/// program has there, by the runtime that holds that layout.
fn check_prepared(
    gpu: &GpuLayout,
    prepared: &[&PreparedSet],
    runtime: u64,
) -> Result<(), ProgramError> {
    for (index, ready) in prepared.iter().enumerate() {
        let set = ready.set;
        if prepared[..index].iter().any(|other| other.set == set) {
            return Err(ProgramError::PreparedSetConflict { set });
        }
        if gpu.is_external(set) {
            return Err(ProgramError::ExternalSetConflict { set });
        }
        let key = usize::try_from(set)
            .ok()
            .and_then(|set| gpu.set_keys.get(set))
            .copied()
            .flatten();
        if ready.runtime != runtime || key != Some(ready.key) {
            return Err(ProgramError::SetLayoutMismatch { set });
        }
    }
    Ok(())
}

/// Every import is given once and is taken by a binding of the program that no prepared set
/// fills.
fn check_imports(
    gpu: &GpuLayout,
    imports: &[Import],
    prepared: &[&PreparedSet],
) -> Result<(), ProgramError> {
    for (index, import) in imports.iter().enumerate() {
        if imports[..index]
            .iter()
            .any(|other| other.semantic == import.semantic)
        {
            return Err(ProgramError::DuplicateImport {
                semantic: import.semantic.to_string(),
            });
        }
        let semantic = BindingSource::Engine(import.semantic.clone());
        if let Some(lent) = gpu
            .external
            .iter()
            .find(|lent| lent.bindings.bindings.iter().any(|b| b.source == semantic))
        {
            return Err(ProgramError::ExternalSetConflict { set: lent.set });
        }
        let Some(slot) = gpu
            .layout
            .slots()
            .iter()
            .find(|slot| slot.source == semantic)
        else {
            return Err(ProgramError::UnusedImport {
                semantic: import.semantic.to_string(),
            });
        };
        if prepared.iter().any(|ready| ready.set == slot.set) {
            return Err(ProgramError::PreparedSetConflict { set: slot.set });
        }
    }
    Ok(())
}

fn snapshot_resource<'a>(
    slot: &Slot,
    snapshot: &'a Snapshot,
) -> Result<wgpu::BindingResource<'a>, ProgramError> {
    if !matches!(slot.ty, wgpu::BindingType::Buffer { .. }) {
        return Err(ProgramError::WrongResource {
            set: slot.set,
            binding: slot.binding,
            expected: format!("{:?}", slot.ty),
            found: "a constant buffer".to_owned(),
        });
    }
    if snapshot.len < slot.min_size {
        return Err(ProgramError::BufferTooSmall {
            set: slot.set,
            binding: slot.binding,
            needed: slot.min_size,
            have: snapshot.len,
        });
    }
    Ok(snapshot.buffer.as_entire_binding())
}

/// Every bound resource names a distinct binding of the program that is neither a sampler, nor
/// sourced from an engine semantic, nor filled by a snapshot, and is not in a prepared set.
pub(crate) fn check_bound(
    gpu: &GpuLayout,
    bound: &[BoundResource],
    snapshots: &[Snapshot],
    prepared: &[&PreparedSet],
) -> Result<(), ProgramError> {
    for (index, item) in bound.iter().enumerate() {
        if gpu.is_external(item.set) {
            return Err(ProgramError::ExternalSetConflict { set: item.set });
        }
        if prepared.iter().any(|ready| ready.set == item.set) {
            return Err(ProgramError::PreparedSetConflict { set: item.set });
        }
        let known = gpu.layout.slot(item.set, item.binding).is_some_and(|slot| {
            !matches!(slot.ty, wgpu::BindingType::Sampler(_))
                && !matches!(slot.source, BindingSource::Engine(_))
        });
        let repeated = bound[..index]
            .iter()
            .any(|other| (other.set, other.binding) == (item.set, item.binding));
        let filled = snapshots
            .iter()
            .any(|snapshot| snapshot.at.set == item.set && snapshot.at.binding == item.binding);
        if !known || repeated || filled {
            return Err(ProgramError::UnexpectedBinding {
                set: item.set,
                binding: item.binding,
            });
        }
    }
    Ok(())
}

/// A bound texture suits the slot when its view has the slot's dimension, its sample count
/// agrees with the slot's multisampling and its format suits the shader's sample type on a
/// device with `features`: `R32Float` is filterable with `FLOAT32_FILTERABLE`, as wgpu has it.
pub(crate) fn check_texture(
    slot: &Slot,
    texture: &wgpu::Texture,
    dimension: wgpu::TextureViewDimension,
    features: wgpu::Features,
) -> Result<(), ProgramError> {
    let wgpu::BindingType::Texture {
        sample_type,
        view_dimension,
        multisampled,
    } = slot.ty
    else {
        return Ok(());
    };
    let format = texture.format();
    // A combined depth-stencil format has a sample type only per aspect; a sampled view of it
    // reads the depth.
    let aspect = format
        .has_depth_aspect()
        .then_some(wgpu::TextureAspect::DepthOnly);
    let format_type = format.sample_type(aspect, Some(features));
    let suits = match (sample_type, format_type) {
        (
            wgpu::TextureSampleType::Float { filterable },
            Some(wgpu::TextureSampleType::Float {
                filterable: format_filterable,
            }),
        ) => format_filterable || !filterable,
        // wgpu binds a depth texture to an unfilterable float binding, read without comparison.
        (
            wgpu::TextureSampleType::Float { filterable: false },
            Some(wgpu::TextureSampleType::Depth),
        ) => true,
        (wanted, Some(found)) => wanted == found,
        (_, None) => false,
    };
    let samples = texture.sample_count();
    if suits && view_dimension == dimension && multisampled == (samples > 1) {
        return Ok(());
    }
    Err(ProgramError::WrongResource {
        set: slot.set,
        binding: slot.binding,
        expected: format!("{sample_type:?} {view_dimension:?} multisampled={multisampled}"),
        found: format!(
            "{:?} {dimension:?} texture with {samples} samples",
            texture.format()
        ),
    })
}

impl ProgramRuntime {
    /// The textures a dispatch over `bound` and `imports` writes through the storage images of
    /// `gpu`: a runtime texture's base mip in every layer, which is the view the runtime makes for
    /// the slot, and the range of a lent texture's view, which its owner states.
    ///
    /// # Errors
    /// On a handle the runtime does not hold.
    pub(crate) fn storage_writes(
        &self,
        gpu: &GpuLayout,
        bound: &[BoundResource],
        imports: &[Import],
    ) -> Result<Vec<PreparedWrite>, ProgramError> {
        let mut written = Vec::new();
        for item in bound {
            if let (Some(slot), Resource::Texture(handle)) =
                (gpu.layout.slot(item.set, item.binding), item.resource)
                && writes(slot)
            {
                let texture = &self.store.texture(handle)?.texture;
                written.push(PreparedWrite {
                    texture: texture.resource(),
                    mips: 0..1,
                    layers: 0..array_layers(texture),
                });
            }
        }
        for import in imports {
            let semantic = BindingSource::Engine(import.semantic.clone());
            let slot = gpu.layout.slots().iter().find(|s| s.source == semantic);
            if let (Some(slot), ImportedResource::Texture(lent)) = (slot, &import.resource)
                && writes(slot)
            {
                written.push(PreparedWrite {
                    texture: lent.texture.clone(),
                    mips: lent.range.mips.clone(),
                    layers: lent.range.layers.clone(),
                });
            }
        }
        Ok(written)
    }
}

/// The array layers of a 2D texture; a texture of another dimension has one.
fn array_layers(texture: &wgpu::Texture) -> u32 {
    if texture.dimension() == wgpu::TextureDimension::D2 {
        texture.depth_or_array_layers()
    } else {
        1
    }
}

/// Whether the slot lets the shader write the texture.
fn writes(slot: &Slot) -> bool {
    matches!(
        slot.ty,
        wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly
                | wgpu::StorageTextureAccess::ReadWrite
                | wgpu::StorageTextureAccess::Atomic,
            ..
        }
    )
}

impl ProgramRuntime {
    /// Checks the storage images of a dispatch or draw without recording anything: every texture
    /// bound to a storage image slot suits it, and no texture a pass writes is bound twice.
    ///
    /// # Errors
    /// Fails with `StorageImage` for a texture that does not suit its slot, with
    /// `AliasedTexture` for a texture bound to two slots of which one writes it (a runtime
    /// texture's slots cover all of it), and on a handle
    /// the runtime does not hold.
    pub fn check_storage_images(
        &self,
        program: &ComputeProgram,
        bound: &[BoundResource],
    ) -> Result<(), ProgramError> {
        let gpu = &program.gpu;
        for item in bound {
            let Some(slot) = gpu.layout.slot(item.set, item.binding) else {
                continue;
            };
            if let (wgpu::BindingType::StorageTexture { .. }, Resource::Texture(handle)) =
                (slot.ty, item.resource)
            {
                check_storage_image(slot, &self.store.texture(handle)?.texture, None)?;
            }
        }
        self.check_aliasing(gpu, bound, &[])
    }

    /// A pass cannot use a subresource as a storage image it writes and as anything else, so the
    /// views bound to the program's slots must not overlap wherever one of the slots writes. wgpu
    /// tracks usage per mip and layer, so views of distinct mips or layers of one texture may be
    /// bound together. A runtime texture and a lent view that states no range cover the whole
    /// texture.
    fn check_aliasing(
        &self,
        gpu: &GpuLayout,
        bound: &[BoundResource],
        imports: &[Import],
    ) -> Result<(), ProgramError> {
        let mut uses: Vec<(&Slot, wgpu::Texture, TextureRange)> = Vec::new();
        for item in bound {
            if let (Some(slot), Resource::Texture(handle)) =
                (gpu.layout.slot(item.set, item.binding), item.resource)
            {
                let texture = &self.store.texture(handle)?.texture;
                uses.push((slot, texture.resource(), whole_range(texture)));
            }
        }
        for import in imports {
            let semantic = BindingSource::Engine(import.semantic.clone());
            let slot = gpu.layout.slots().iter().find(|s| s.source == semantic);
            if let (Some(slot), ImportedResource::Texture(lent)) = (slot, &import.resource) {
                uses.push((slot, lent.texture.clone(), lent.range.clone()));
            }
        }
        uses.sort_by_key(|(slot, _, _)| (slot.set, slot.binding));
        for (index, (first, texture, range)) in uses.iter().enumerate() {
            let clash = uses[index + 1..]
                .iter()
                .find(|(second, other, other_range)| {
                    other == texture
                        && range.overlaps(other_range)
                        && (writes(first) || writes(second))
                });
            if let Some((second, _, _)) = clash {
                return Err(ProgramError::AliasedTexture {
                    set: first.set,
                    binding: first.binding,
                    other_set: second.set,
                    other_binding: second.binding,
                });
            }
        }
        Ok(())
    }
}

/// A bound texture suits a storage image slot when its format is the one the shader names, it
/// allows storage binding, it has one sample per texel and its shape is the one the slot's view
/// dimension takes: a 2D slot a texture of one layer, or one layer of a 2D array lent through a
/// view stated as 2D, an array slot a 2D texture of any layers and a 3D slot a 3D texture.
/// `view` is how a lent texture's view was made, when the owner states it; it must be the slot's
/// dimension.
fn check_storage_image(
    slot: &Slot,
    texture: &wgpu::Texture,
    view: Option<wgpu::TextureViewDimension>,
) -> Result<(), ProgramError> {
    let wgpu::BindingType::StorageTexture {
        format,
        view_dimension,
        ..
    } = slot.ty
    else {
        return Ok(());
    };
    let refuse = |error| ProgramError::StorageImage {
        set: slot.set,
        binding: slot.binding,
        error,
    };
    if texture.format() != format {
        return Err(refuse(StorageImageError::Format {
            declared: format,
            found: texture.format(),
        }));
    }
    if !texture
        .usage()
        .contains(wgpu::TextureUsages::STORAGE_BINDING)
    {
        return Err(refuse(StorageImageError::Usage {
            usage: texture.usage(),
        }));
    }
    if texture.sample_count() > 1 {
        return Err(refuse(StorageImageError::Multisampled {
            samples: texture.sample_count(),
        }));
    }
    let layers = texture.depth_or_array_layers();
    let shape = match (view_dimension, texture.dimension()) {
        (wgpu::TextureViewDimension::D1, wgpu::TextureDimension::D1)
        | (wgpu::TextureViewDimension::D2Array, wgpu::TextureDimension::D2)
        | (wgpu::TextureViewDimension::D3, wgpu::TextureDimension::D3) => true,
        (wgpu::TextureViewDimension::D2, wgpu::TextureDimension::D2) => {
            layers == 1 || view == Some(wgpu::TextureViewDimension::D2)
        }
        _ => false,
    };
    if !shape || view.is_some_and(|made| made != view_dimension) {
        return Err(refuse(StorageImageError::Dimension {
            declared: view_dimension,
            found: texture.dimension(),
            layers,
        }));
    }
    Ok(())
}
