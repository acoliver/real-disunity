//! Converts the runtime's reflected compute slots to checked native bindings and accesses.

use worldrunner_render_post::StageId;
use worldrunner_render_post::contracts::{
    AccessMode, BufferBinding, BufferBindingKind, BufferUse, BufferUseKind, CheckedBindings,
    CheckedView, ContractError, RasterId, ReflectedBindings, ResourceLifetime, ResourceUse,
    SamplerBinding, Semantic, TextureBinding, TextureBindingKind, TextureRange, TypedOperation,
    TypedWork, UseKind,
};

use crate::bind::{check_bound, check_texture};
use crate::error::ProgramError;
use crate::layout::Slot;
use crate::resources::Resource;
use crate::runtime::{DispatchRequest, ProgramRuntime};

use super::{OffscreenError, OffscreenOperations, tracker::Tracker};

impl OffscreenOperations {
    /// Appends a checked dispatch to the current texture and buffer version timeline.
    pub fn dispatch(
        &mut self,
        runtime: &mut ProgramRuntime,
        request: DispatchRequest<'_>,
        ordinal: u32,
    ) -> Result<(), OffscreenError> {
        runtime.check_workgroups(request.groups)?;
        runtime.check_storage_images(request.program, request.bindings)?;
        let gpu = &request.program.gpu;
        check_bound(gpu, request.bindings, &[], &[])?;
        let pipeline = runtime.compute_pipeline(request.program)?;
        let mut lowered = DispatchBindings::default();
        let mut bindings = Vec::new();
        for (set, layout) in (0..).zip(&gpu.groups) {
            let Some(layout) = layout else { continue };
            let mut group = Group::default();
            for slot in gpu.layout.slots().iter().filter(|slot| slot.set == set) {
                group.add(runtime, &mut self.tracker, request, slot, &mut lowered)?;
            }
            let checked = runtime.guarded(|| group.build(runtime, &self.tracker, layout))??;
            runtime.counters.bind_group_built();
            bindings.push((set, checked));
        }
        self.shares
            .extend(runtime.binding_shares(request.bindings)?);
        self.append_tail(TypedOperation {
            id: RasterId::new(StageId::new("flush dispatch", 0), ordinal),
            textures: lowered.textures.into(),
            buffers: lowered.buffers.into(),
            work: TypedWork::Compute {
                pipeline,
                bindings,
                workgroups: request.groups,
            },
            recording: worldrunner_render_post::contracts::DrawRecording::default(),
        });
        Ok(())
    }
}

#[derive(Default)]
struct DispatchBindings {
    textures: Vec<ResourceUse>,
    buffers: Vec<BufferUse>,
}

#[derive(Default)]
struct Group {
    slots: Vec<wgpu::BindGroupLayoutEntry>,
    textures: Vec<TextureBinding>,
    buffers: Vec<BufferBinding>,
    samplers: Vec<SamplerBinding>,
}

impl Group {
    fn add(
        &mut self,
        runtime: &ProgramRuntime,
        tracker: &mut Tracker,
        request: DispatchRequest<'_>,
        slot: &Slot,
        uses: &mut DispatchBindings,
    ) -> Result<(), OffscreenError> {
        self.slots.push(wgpu::BindGroupLayoutEntry {
            binding: slot.binding,
            visibility: slot.visibility,
            ty: slot.ty,
            count: None,
        });
        if let wgpu::BindingType::Sampler(kind) = slot.ty {
            let sampler = if kind == wgpu::SamplerBindingType::NonFiltering {
                &runtime.non_filtering_sampler
            } else {
                &runtime.sampler
            };
            self.samplers.push(SamplerBinding {
                binding: slot.binding,
                visibility: slot.visibility,
                sampler: sampler.clone(),
            });
            return Ok(());
        }
        let resource = request
            .bindings
            .iter()
            .find(|item| (item.set, item.binding) == (slot.set, slot.binding))
            .ok_or(ProgramError::MissingBinding {
                set: slot.set,
                binding: slot.binding,
            })?
            .resource;
        self.add_resource(runtime, tracker, slot, resource, uses)
    }

    fn add_resource(
        &mut self,
        runtime: &ProgramRuntime,
        tracker: &mut Tracker,
        slot: &Slot,
        resource: Resource,
        uses: &mut DispatchBindings,
    ) -> Result<(), OffscreenError> {
        match (slot.ty, resource) {
            (wgpu::BindingType::Buffer { ty, .. }, Resource::Buffer(handle)) => {
                let entry = runtime.store.buffer(handle)?;
                if entry.len < slot.min_size {
                    return Err(ProgramError::BufferTooSmall {
                        set: slot.set,
                        binding: slot.binding,
                        needed: slot.min_size,
                        have: entry.len,
                    }
                    .into());
                }
                self.buffers.push(buffer_binding(
                    tracker,
                    slot,
                    ty,
                    &entry.buffer,
                    &mut uses.buffers,
                )?);
            }
            (
                wgpu::BindingType::Texture { .. } | wgpu::BindingType::StorageTexture { .. },
                Resource::Texture(handle),
            ) => {
                let entry = runtime.store.texture(handle)?;
                self.textures.push(texture_binding(
                    runtime,
                    tracker,
                    slot,
                    (&entry.texture, entry.dimension),
                    &mut uses.textures,
                )?);
            }
            (expected, found) => {
                return Err(ProgramError::WrongResource {
                    set: slot.set,
                    binding: slot.binding,
                    expected: format!("{expected:?}"),
                    found: format!("{found:?}"),
                }
                .into());
            }
        }
        Ok(())
    }

    fn build(
        &self,
        runtime: &ProgramRuntime,
        tracker: &Tracker,
        layout: &wgpu::BindGroupLayout,
    ) -> Result<CheckedBindings, ContractError> {
        CheckedBindings::build_reflected(&ReflectedBindings {
            device: runtime.device(),
            registry: &tracker.registry,
            textures: &self.textures,
            buffers: &self.buffers,
            samplers: &self.samplers,
            layout,
            entries: &self.slots,
        })
    }
}

fn buffer_binding(
    tracker: &mut Tracker,
    slot: &Slot,
    ty: wgpu::BufferBindingType,
    buffer: &wgpu::Buffer,
    uses: &mut Vec<BufferUse>,
) -> Result<BufferBinding, ContractError> {
    let key = tracker.import_buffer(buffer, ResourceLifetime::PersistentMutable, Some(0))?;
    let before = tracker.buffer_version(key);
    let (kind, usage, writes) = match ty {
        wgpu::BufferBindingType::Uniform => {
            (BufferBindingKind::Uniform, BufferUseKind::Uniform, false)
        }
        wgpu::BufferBindingType::Storage { read_only } => (
            BufferBindingKind::Storage(if read_only {
                AccessMode::Read
            } else {
                AccessMode::ReadWrite
            }),
            BufferUseKind::Storage,
            !read_only,
        ),
    };
    let existing = uses.iter().find(|entry| {
        entry.view.allocation() == key
            && entry.kind == usage
            && (entry.access != AccessMode::Read) == writes
    });
    let view = if let Some(held) = existing {
        held.view.clone()
    } else {
        let view = tracker.buffer_view(key, 0..buffer.size(), before + u32::from(writes))?;
        if writes {
            tracker.write_buffer(key, before + 1);
            uses.push(BufferUse::read_write(view.clone(), before, usage));
        } else {
            uses.push(BufferUse::read(view.clone(), usage));
        }
        view
    };
    Ok(BufferBinding {
        binding: slot.binding,
        visibility: slot.visibility,
        view,
        kind,
        dynamic_offset: None,
    })
}

fn texture_binding(
    runtime: &ProgramRuntime,
    tracker: &mut Tracker,
    slot: &Slot,
    (texture, dimension): (&wgpu::Texture, wgpu::TextureViewDimension),
    uses: &mut Vec<ResourceUse>,
) -> Result<TextureBinding, OffscreenError> {
    let (bound_dimension, mips, kind, access, usage) = match slot.ty {
        wgpu::BindingType::Texture { sample_type, .. } => {
            check_texture(slot, texture, dimension, runtime.device().features())?;
            (
                dimension,
                texture.mip_level_count(),
                TextureBindingKind::Sampled(sample_type),
                AccessMode::Read,
                UseKind::Sampled,
            )
        }
        wgpu::BindingType::StorageTexture {
            view_dimension,
            access,
            ..
        } => {
            let mode = match access {
                wgpu::StorageTextureAccess::ReadOnly => AccessMode::Read,
                wgpu::StorageTextureAccess::WriteOnly => AccessMode::Write,
                _ => AccessMode::ReadWrite,
            };
            (
                view_dimension,
                1,
                TextureBindingKind::Storage(access),
                mode,
                UseKind::Storage,
            )
        }
        _ => return Err(ContractError::Pipeline.into()),
    };
    let key = tracker.import_backing(texture)?;
    let layers = if texture.dimension() == wgpu::TextureDimension::D2 {
        texture.depth_or_array_layers()
    } else {
        1
    };
    let range = TextureRange {
        mips: 0..mips,
        layers: 0..layers,
        aspect: wgpu::TextureAspect::All,
    };
    let base = tracker.cell(key, 0, 0);
    let version = if access == AccessMode::Read {
        base
    } else {
        tracker.write_level(key, 0, layers)
    };
    let view = tracker.shared_view(key, range, version, Some(bound_dimension))?;
    append_texture_uses(tracker, &view, (access, usage), base, uses)?;
    Ok(TextureBinding {
        binding: slot.binding,
        visibility: slot.visibility,
        samples: texture.sample_count(),
        semantic: Semantic::Unspecified,
        kind,
        view,
    })
}

fn append_texture_uses(
    tracker: &Tracker,
    view: &CheckedView,
    (access, usage): (AccessMode, UseKind),
    before: u32,
    uses: &mut Vec<ResourceUse>,
) -> Result<(), ContractError> {
    let key = view.allocation();
    match access {
        AccessMode::Write => uses.push(ResourceUse::write(view.clone(), usage)),
        AccessMode::ReadWrite => uses.push(ResourceUse::read_write(view.clone(), before, usage)),
        AccessMode::Read => append_read_uses(tracker, view, usage, key, uses)?,
    }
    Ok(())
}

fn append_read_uses(
    tracker: &Tracker,
    view: &CheckedView,
    usage: UseKind,
    key: worldrunner_render_post::contracts::AllocationKey,
    uses: &mut Vec<ResourceUse>,
) -> Result<(), ContractError> {
    for (range, version) in read_runs(tracker, view) {
        let subresource = if &range == view.range() {
            view.clone()
        } else {
            let dimension = read_dimension(&range, view);
            tracker.shared_view(key, range, version, Some(dimension))?
        };
        uses.push(ResourceUse::read(subresource, usage));
    }
    Ok(())
}

fn read_dimension(range: &TextureRange, view: &CheckedView) -> wgpu::TextureViewDimension {
    if range.layers == view.range().layers {
        view.dimension()
    } else if range.layers.len() == 1 {
        wgpu::TextureViewDimension::D2
    } else {
        wgpu::TextureViewDimension::D2Array
    }
}

/// Partition the binding into layer runs, coalescing consecutive whole levels of one version.
/// The shader still binds the original whole view, including for cubes with split face versions.
fn read_runs(tracker: &Tracker, view: &CheckedView) -> Vec<(TextureRange, u32)> {
    let bound = view.range();
    let mut runs: Vec<(TextureRange, u32)> = Vec::new();
    for mip in bound.mips.clone() {
        let mut layer = bound.layers.start;
        while layer < bound.layers.end {
            let start = layer;
            let version = tracker.cell(view.allocation(), mip, layer);
            layer += 1;
            while layer < bound.layers.end && tracker.cell(view.allocation(), mip, layer) == version
            {
                layer += 1;
            }
            let layers = start..layer;
            if let Some((previous, previous_version)) = runs.last_mut()
                && layers == bound.layers
                && previous.layers == layers
                && previous.mips.end == mip
                && *previous_version == version
            {
                previous.mips.end += 1;
            } else {
                runs.push((
                    TextureRange {
                        mips: mip..mip + 1,
                        layers,
                        aspect: bound.aspect,
                    },
                    version,
                ));
            }
        }
    }
    runs
}
