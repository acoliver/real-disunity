//! Plane residency shared by an overlay's scene lineage.
use crate::dynamic::DynamicError;
use glam::UVec2;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
    sync::{Arc, Weak},
};
use wgpu as gpu;
use worldrunner_render_gpu::census::{CensusEntry, ResourceClass, texture_bytes};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_world_simulation::ui::{UiStreamFrame, UiStreamImageId};

#[derive(Debug)]
pub(crate) struct StreamResidency {
    device: gpu::Device,
    authority: SubmissionAuthority,
    bindings: Option<PlaneBindings>,
    entries: BTreeMap<UiStreamImageId, StreamEntry>,
}

#[derive(Debug)]
struct StreamEntry {
    size: UVec2,
    slots: [Option<StreamSlot>; 2],
}

#[derive(Debug)]
struct StreamSlot {
    planes: Arc<StreamPlaneSet>,
    revision: NonZeroU64,
    source: [Weak<Vec<u8>>; 3],
    first_submit_after_write: u64,
    retire_after: Option<u64>,
}

#[derive(Debug)]
pub(super) struct StreamPlaneSet {
    textures: [gpu::Texture; 3],
    pub(super) group: gpu::BindGroup,
    _counted: [CensusEntry; 3],
}

#[derive(Debug)]
struct PlaneBindings {
    layout: gpu::BindGroupLayout,
    sampler: gpu::Sampler,
}

pub(super) struct StreamPlan<'a> {
    frames: &'a [UiStreamFrame],
    slots: Vec<SlotChoice>,
}

#[derive(Clone, Copy)]
enum SlotChoice {
    Exact(usize),
    Write(usize),
}

impl StreamResidency {
    pub(crate) fn new(device: &gpu::Device, authority: &SubmissionAuthority) -> Self {
        Self {
            device: device.clone(),
            authority: authority.clone(),
            bindings: None,
            entries: BTreeMap::new(),
        }
    }

    pub(crate) fn check_owner(
        &self,
        device: &gpu::Device,
        authority: &SubmissionAuthority,
    ) -> Result<(), DynamicError> {
        if &self.device != device || !self.authority.same_authority(authority) {
            return Err(DynamicError::StreamImagesAuthority);
        }
        Ok(authority.check_device()?)
    }

    pub(crate) fn layout(&self) -> Option<&gpu::BindGroupLayout> {
        self.bindings.as_ref().map(|bindings| &bindings.layout)
    }

    pub(crate) fn has_slots(&self) -> bool {
        !self.entries.is_empty()
    }

    pub(super) fn validate(&self, frames: &[UiStreamFrame]) -> Result<bool, DynamicError> {
        let mut ids = BTreeSet::new();
        let mut writes = false;
        for frame in frames {
            let id = frame.key().id;
            if !ids.insert(id) {
                return Err(invalid(id, "duplicate stream slot"));
            }
            validate_planes(frame, self.device.limits().max_texture_dimension_2d)?;
            let exact = if let Some(entry) = self.entries.get(&id) {
                if entry.size != frame.size() {
                    return Err(invalid(id, "encoded dimensions changed"));
                }
                let exact = entry.exact(frame);
                if let Some(index) = exact {
                    let slot = entry.slots[index].as_ref().expect("exact stream slot");
                    if !slot
                        .source
                        .iter()
                        .zip(frame.planes())
                        .all(|(old, new)| old.as_ptr() == Arc::as_ptr(new))
                    {
                        return Err(invalid(id, "revision names different plane storage"));
                    }
                }
                exact.is_some()
            } else {
                false
            };
            writes |= !exact;
        }
        Ok(writes)
    }

    // Called after preflight and before the replacement guard; `stage` writes planes under it.
    pub(super) fn plan<'a>(
        &self,
        frames: &'a [UiStreamFrame],
        exclusive: Option<&[Arc<StreamPlaneSet>]>,
    ) -> Result<StreamPlan<'a>, DynamicError> {
        let slots = frames
            .iter()
            .map(|frame| {
                self.entries
                    .get(&frame.key().id)
                    .map_or(Ok(SlotChoice::Write(0)), |entry| {
                        entry.select(frame, exclusive.unwrap_or_default())
                    })
            })
            .collect::<Result<_, _>>()?;
        Ok(StreamPlan { frames, slots })
    }

    pub(super) fn stage(&mut self, plan: StreamPlan<'_>) -> Vec<Arc<StreamPlaneSet>> {
        if plan.slots.is_empty() {
            return Vec::new();
        }
        let bindings = self
            .bindings
            .get_or_insert_with(|| PlaneBindings::new(&self.device));
        plan.frames
            .iter()
            .zip(plan.slots)
            .map(|(frame, choice)| {
                let entry = self
                    .entries
                    .entry(frame.key().id)
                    .or_insert_with(|| StreamEntry {
                        size: frame.size(),
                        slots: [None, None],
                    });
                let slot = match choice {
                    SlotChoice::Exact(index) => {
                        entry.slots[index].as_mut().expect("planned stream slot")
                    }
                    SlotChoice::Write(index) => {
                        let cell = &mut entry.slots[index];
                        let planes = cell.take().map_or_else(
                            || {
                                Arc::new(bindings.allocate(
                                    &self.device,
                                    self.authority.census(),
                                    frame.size(),
                                ))
                            },
                            |old| old.planes,
                        );
                        planes.write(&self.authority, frame);
                        cell.insert(StreamSlot {
                            planes,
                            revision: frame.key().revision,
                            source: frame.planes().each_ref().map(Arc::downgrade),
                            first_submit_after_write: self
                                .authority
                                .submitted_serial()
                                .checked_add(1)
                                .expect("submission serial exhausted"),
                            retire_after: None,
                        })
                    }
                };
                slot.retire_after = None;
                slot.planes.clone()
            })
            .collect()
    }

    /// Only under replacement exclusion. An unsubmitted write counts as outstanding even when
    /// the authority has no unsettled submissions yet.
    pub(crate) fn collect(&mut self, authority: &SubmissionAuthority) {
        if !self.authority.same_authority(authority) {
            return;
        }
        let submitted = authority.submitted_serial();
        self.entries.retain(|_, entry| {
            let installed = entry
                .slots
                .iter()
                .flatten()
                .any(|slot| Arc::strong_count(&slot.planes) > 1);
            for cell in &mut entry.slots {
                if let Some(slot) = cell {
                    if installed {
                        slot.retire_after = None;
                        continue;
                    }
                    let threshold = *slot
                        .retire_after
                        .get_or_insert_with(|| submitted.max(slot.first_submit_after_write));
                    if submitted >= threshold && authority.settled_through(threshold) {
                        *cell = None;
                    }
                }
            }
            entry.slots.iter().any(Option::is_some)
        });
    }
}

impl StreamEntry {
    fn exact(&self, frame: &UiStreamFrame) -> Option<usize> {
        self.slots.iter().position(|slot| {
            slot.as_ref()
                .is_some_and(|slot| slot.revision == frame.key().revision)
        })
    }

    fn select(
        &self,
        frame: &UiStreamFrame,
        exclusive: &[Arc<StreamPlaneSet>],
    ) -> Result<SlotChoice, DynamicError> {
        if let Some(index) = self.exact(frame) {
            return Ok(SlotChoice::Exact(index));
        }
        let current = self.slots.iter().position(|slot| {
            slot.as_ref().is_some_and(|slot| {
                Arc::strong_count(&slot.planes) == 2
                    && exclusive.iter().any(|set| Arc::ptr_eq(set, &slot.planes))
            })
        });
        let spare = || {
            self.slots.iter().position(|slot| {
                slot.as_ref()
                    .is_some_and(|slot| Arc::strong_count(&slot.planes) == 1)
            })
        };
        current
            .or_else(spare)
            .or_else(|| self.slots.iter().position(Option::is_none))
            .map(SlotChoice::Write)
            .ok_or(DynamicError::StreamImagesBusy)
    }
}

fn invalid(id: UiStreamImageId, reason: &'static str) -> DynamicError {
    DynamicError::InvalidStreamImage { id: id.0, reason }
}

fn plane_sizes(size: UVec2) -> [UVec2; 3] {
    let chroma = UVec2::new(size.x.div_ceil(2), size.y.div_ceil(2));
    [size, chroma, chroma]
}

fn validate_planes(frame: &UiStreamFrame, limit: u32) -> Result<(), DynamicError> {
    if frame.size().max_element() > limit {
        return Err(DynamicError::DeviceLimit("stream dimension"));
    }
    for (size, bytes) in plane_sizes(frame.size()).into_iter().zip(frame.planes()) {
        let count = usize::try_from(u64::from(size.x) * u64::from(size.y));
        if count != Ok(bytes.len()) || size.min_element() == 0 {
            return Err(invalid(frame.key().id, "invalid plane length"));
        }
    }
    Ok(())
}

fn extent(size: UVec2) -> gpu::Extent3d {
    gpu::Extent3d {
        width: size.x,
        height: size.y,
        depth_or_array_layers: 1,
    }
}

impl PlaneBindings {
    fn new(device: &gpu::Device) -> Self {
        let sample = gpu::BindingType::Texture {
            sample_type: gpu::TextureSampleType::Float { filterable: true },
            view_dimension: gpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let entries = [sample; 3]
            .into_iter()
            .chain([gpu::BindingType::Sampler(
                gpu::SamplerBindingType::Filtering,
            )])
            .zip(0..)
            .map(|(ty, binding)| gpu::BindGroupLayoutEntry {
                binding,
                visibility: gpu::ShaderStages::FRAGMENT,
                ty,
                count: None,
            })
            .collect::<Vec<_>>();
        let layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("UI stream planes"),
            entries: &entries,
        });
        let sampler = device.create_sampler(&gpu::SamplerDescriptor {
            label: Some("UI stream linear clamp"),
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });
        Self { layout, sampler }
    }

    fn allocate(
        &self,
        device: &gpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        size: UVec2,
    ) -> StreamPlaneSet {
        let textures = plane_sizes(size).map(|size| {
            device.create_texture(&gpu::TextureDescriptor {
                label: Some("UI stream plane"),
                size: extent(size),
                mip_level_count: 1,
                sample_count: 1,
                dimension: gpu::TextureDimension::D2,
                format: gpu::TextureFormat::R8Unorm,
                usage: gpu::TextureUsages::COPY_DST | gpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        });
        let counted = textures.each_ref().map(|texture| {
            census.track_owned(
                ResourceClass::Texture,
                "UI stream plane",
                texture_bytes(texture),
            )
        });
        let views = textures
            .each_ref()
            .map(|texture| texture.create_view(&gpu::TextureViewDescriptor::default()));
        let entries = views
            .iter()
            .map(gpu::BindingResource::TextureView)
            .chain([gpu::BindingResource::Sampler(&self.sampler)])
            .zip(0..)
            .map(|(resource, binding)| gpu::BindGroupEntry { binding, resource })
            .collect::<Vec<_>>();
        let group = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("UI stream planes"),
            layout: &self.layout,
            entries: &entries,
        });
        #[cfg(all(test, feature = "test-support"))]
        super::super::gpu_work::observe(|work| work.plane_allocations += 3);
        StreamPlaneSet {
            textures,
            group,
            _counted: counted,
        }
    }
}

impl StreamPlaneSet {
    fn write(&self, writer: &SubmissionAuthority, frame: &UiStreamFrame) {
        for ((texture, size), bytes) in self
            .textures
            .iter()
            .zip(plane_sizes(frame.size()))
            .zip(frame.planes())
        {
            writer.write_texture(
                texture.as_image_copy(),
                bytes,
                gpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size.x),
                    rows_per_image: Some(size.y),
                },
                extent(size),
            );
        }
        #[cfg(all(test, feature = "test-support"))]
        super::super::gpu_work::observe(|work| work.plane_writes += 3);
    }
}
