use super::{Context, UnpackSlot, WeakContext, slot_offset};
use crate::draw::DrawError;
use std::collections::BTreeMap;

/// Set 3 by context, format and program choice.
type UnpackGroups = BTreeMap<(u64, u16, u16), (WeakContext, wgpu::BindGroup)>;

/// The aligned uniform slots and their scene-wide offsets.
#[derive(Debug)]
pub(crate) struct DeclaredUnpack {
    buffer: worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
    /// The offset and value of each declared level, by mesh and level.
    slots: Vec<Vec<Option<UnpackSlot>>>,
    pub(crate) groups: parking_lot::RwLock<UnpackGroups>,
}

impl DeclaredUnpack {
    pub(crate) fn new(
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        scene: &worldrunner_render_plan::RenderScene,
    ) -> Result<Self, DrawError> {
        let stride = 16_u32.next_multiple_of(device.limits().min_uniform_buffer_offset_alignment);
        let mut slots = Vec::new();
        let mut values = Vec::new();
        for mesh in scene.geometry().meshes() {
            let mut levels = Vec::new();
            for lod in mesh.lods() {
                let slot = lod
                    .declared_vertices()
                    .map(|vertices| {
                        let value = vertices.unpack.unwrap_or([1.0; 4]);
                        let offset = slot_offset(values.len(), stride)?;
                        values.push(value);
                        Ok::<_, DrawError>((offset, value))
                    })
                    .transpose()?;
                levels.push(slot);
            }
            slots.push(levels);
        }
        if values.is_empty() {
            values.push([1.0; 4]);
        }
        let mut bytes = Vec::new();
        for value in values {
            bytes.extend(value.into_iter().flat_map(f32::to_le_bytes));
            bytes.resize(bytes.len().next_multiple_of(stride as usize), 0);
        }
        let buffer = census.create_buffer_init(
            device,
            "declared level unpack",
            worldrunner_render_gpu::census::ResourceClass::Uniform,
            &wgpu::util::BufferInitDescriptor {
                label: Some("declared level unpack"),
                contents: &bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            },
        )?;
        Ok(Self {
            buffer,
            slots,
            groups: parking_lot::RwLock::default(),
        })
    }

    /// The offset and value of the slot of `level` of `mesh`, for a declared level.
    pub(crate) fn slot(&self, mesh: usize, level: usize) -> Option<UnpackSlot> {
        self.slots.get(mesh)?.get(level).copied().flatten()
    }

    pub(crate) fn group(
        &self,
        context: &Context,
        (format, choice): (u16, u16),
        instance_data: &wgpu::Buffer,
        layout: &wgpu::BindGroupLayout,
    ) -> wgpu::BindGroup {
        let key = (context.id(), format, choice);
        if let Some((_, group)) = self.groups.read().get(&key) {
            return group.clone();
        }
        let group = context
            .device()
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("declared level unpack"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.buffer,
                            offset: 0,
                            size: std::num::NonZeroU64::new(16),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: instance_data.as_entire_binding(),
                    },
                ],
            });
        self.groups
            .write()
            .insert(key, (context.downgrade(), group.clone()));
        group
    }
}
