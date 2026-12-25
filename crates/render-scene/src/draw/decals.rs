use super::{
    DrawError,
    visibility::{Bounds, Frustum},
};
use glam::{Mat4, Vec3};
use std::sync::Arc;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_plan::{
    RenderScene, SceneAlphaMode, SceneDecal, SceneDecalAxis, SceneDecalWriteMask, SceneReplacements,
};

mod channels;
mod coverage;
use channels::{CHANNELS, ChannelPlan};
pub(crate) use channels::{SHAPES_MARKER, extra_bindings, shader_source};
#[cfg(test)]
pub(crate) use coverage::EVERY_VOLUME as EVERY_DECAL_VOLUME;

const LIMIT: usize = 32;
const VOLUME_BYTES: usize = 16 + LIMIT * 160;
pub(crate) const BYTES: usize = VOLUME_BYTES + coverage::BYTES;

#[derive(Debug)]
struct Entry {
    id: u64,
    decal: SceneDecal,
    model: Mat4,
    bounds: Bounds,
    surface: [f32; 3],
}
/// The stock group's exact inputs. The frame and storage buffers are fixed by slot.
#[derive(Clone, Debug)]
pub(super) struct FrameBinding {
    pub group: wgpu::BindGroup,
    pub slot: usize,
    palette: Arc<Palette>,
}

#[derive(Debug)]
struct Palette {
    _empty_texture: Option<worldrunner_render_gpu::census::Tracked<wgpu::Texture>>,
    materials: Vec<u32>,
    views: Vec<wgpu::TextureView>,
    sampler: wgpu::Sampler,
}

impl Palette {
    fn empty(
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
    ) -> Result<Self, DrawError> {
        let texture = tracked_empty_texture(device, census)?;
        let view = array_view(&texture);
        Ok(Self {
            _empty_texture: Some(texture),
            materials: Vec::new(),
            views: vec![view; 3 + extra_bindings(&device.limits()).count()],
            sampler: decal_sampler(device),
        })
    }
}

#[derive(Debug)]
pub(super) struct Decals {
    scene: RenderScene,
    entries: Vec<Entry>,
    device: wgpu::Device,
    authority: SubmissionAuthority,
    layout: wgpu::BindGroupLayout,
    bindings: parking_lot::RwLock<Vec<FrameBinding>>,
    /// Every distinct material any placement names, ascending. The palette holds all of them, so
    /// a camera move that changes which decals are visible never changes the palette.
    materials: Vec<u32>,
    /// The channel arrays built for `materials`, shared by every frame slot's bind group. `None`
    /// once a texture in them is replaced, until the next frame builds them again.
    palette: parking_lot::RwLock<Option<Arc<Palette>>>,
    channels: [ChannelPlan; 3],
    pub buffers: Vec<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
    /// The previous-frame block of each frame slot, bound beside the frame uniform.
    previous: Vec<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
    local_lights: Vec<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
    _zero_lights: worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
    pub slot: usize,
}

/// The buffers one frame bind group binds, so a group is built from one value.
#[derive(Clone, Copy)]
struct FrameBuffers<'a> {
    frame: &'a wgpu::Buffer,
    decals: &'a wgpu::Buffer,
    previous: &'a wgpu::Buffer,
    local_lights: &'a wgpu::Buffer,
    histogram: Option<&'a wgpu::Buffer>,
}

/// Checks only referenced decal materials and borrowed texture descriptors/mip ranges.
/// No world geometry preparation or texture decoding is performed.
fn placed_materials(scene: &RenderScene) -> Vec<u32> {
    let mut materials: Vec<_> = scene.decals().iter().map(|d| d.material.raw()).collect();
    materials.sort_unstable();
    materials.dedup();
    materials
}

pub fn validate_decal_materials(scene: &RenderScene) -> Result<(), DrawError> {
    plan_channels(scene, &placed_materials(scene)).map(|_| ())
}

fn plan_channels(scene: &RenderScene, materials: &[u32]) -> Result<[ChannelPlan; 3], DrawError> {
    for &handle in materials {
        validate_material(&scene.resources().materials()[handle as usize])?;
    }
    let [albedo, normal, surface] = CHANNELS;
    Ok([
        albedo.plan(scene, materials)?,
        normal.plan(scene, materials)?,
        surface.plan(scene, materials)?,
    ])
}
fn validate_material(material: &worldrunner_render_plan::SceneMaterial) -> Result<(), DrawError> {
    if material.normal().is_some()
        && (material.normal_encoding()
            != worldrunner_render_plan::SceneNormalEncoding::TwoChannelXy
            || material.normal_y() != worldrunner_render_plan::SceneNormalY::Up
            || material.normal_scale_micro() != 1_000_000)
    {
        return Err(crate::frame::FrameError::UnsupportedEffect(
            "unsupported decal normal controls",
        )
        .into());
    }
    if material.features().is_some()
        || material.impostor().is_some()
        || material.self_illumination().is_some()
        || material.emission_color().is_some()
        || material.ambient_occlusion().is_some()
        || material.terrain_contact().is_some()
        || material.translucency_micro() != 0
        || material.surface_shading() != worldrunner_render_plan::SceneSurfaceShading::Standard
        || matches!(material.alpha_mode(), SceneAlphaMode::Blend(_))
    {
        return Err(crate::frame::FrameError::UnsupportedEffect(
            "unsupported decal material effect",
        )
        .into());
    }
    Ok(())
}

impl Decals {
    pub fn allocate(
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        prepared: &super::PreparedScene,
        layout: &wgpu::BindGroupLayout,
    ) -> Result<(Self, Vec<(wgpu::Buffer, wgpu::BindGroup)>), DrawError> {
        let census = authority.census();
        let (slots, zero_lights) = super::resources::allocate_frame_slots(device, census, layout)?;
        let buffers = slots
            .iter()
            .map(|_| empty_buffer(device, census))
            .collect::<Result<Vec<_>, _>>()?;
        let previous = slots
            .iter()
            .map(|_| previous_buffer(device, census))
            .collect::<Result<Vec<_>, _>>()?;
        let local_lights = slots
            .iter()
            .map(|_| super::local_lights::buffer(device, census))
            .collect::<Result<Vec<_>, _>>()?;
        let palette = Arc::new(Palette::empty(device, census)?);
        let bindings = slots
            .iter()
            .zip(buffers.iter().zip(&previous).zip(&local_lights))
            .enumerate()
            .map(
                |(slot, ((frame, _), ((decals, previous), local_lights)))| FrameBinding {
                    slot,
                    palette: palette.clone(),
                    group: group_with(
                        device,
                        layout,
                        FrameBuffers {
                            frame,
                            decals,
                            previous,
                            local_lights,
                            histogram: None,
                        },
                        &palette.views,
                        &palette.sampler,
                    ),
                },
            )
            .collect();
        let mut decals = Self {
            scene: prepared.scene.clone(),
            entries: Vec::new(),
            device: device.clone(),
            authority: authority.clone(),
            layout: layout.clone(),
            bindings: parking_lot::RwLock::new(bindings),
            materials: Vec::new(),
            palette: parking_lot::RwLock::new(Some(palette)),
            channels: Default::default(),
            buffers,
            previous,
            local_lights,
            _zero_lights: zero_lights,
            slot: 0,
        };
        decals.replace(
            prepared
                .scene
                .decals()
                .iter()
                .copied()
                .enumerate()
                .map(|(id, decal)| (id as u64, decal))
                .collect(),
        )?;
        Ok((decals, slots))
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }

    pub fn placements(&self) -> Vec<(u64, SceneDecal)> {
        self.entries.iter().map(|e| (e.id, e.decal)).collect()
    }

    pub fn replace(&mut self, placements: Vec<(u64, SceneDecal)>) -> Result<(), DrawError> {
        let scene = self
            .scene
            .with_decals(placements.iter().map(|p| p.1).collect())
            .map_err(|_| crate::frame::FrameError::UnsupportedEffect("invalid decal placement"))?;
        let materials = placed_materials(&scene);
        let channels = plan_channels(&scene, &materials)?;
        let limits = self.device.limits();
        for channel in &channels {
            channel.validate_device(&limits)?;
        }
        self.entries = placements
            .into_iter()
            .map(|(id, decal)| entry(&scene, id, decal))
            .collect();
        self.materials = materials;
        self.channels = channels;
        self.scene = scene;
        Ok(())
    }

    /// Makes appended materials and textures addressable by later placements.
    pub fn append(
        &mut self,
        source: &worldrunner_render_plan::SceneAppend,
    ) -> Result<(), DrawError> {
        self.scene.append_resources(source.clone()).map_err(|_| {
            crate::frame::FrameError::UnsupportedEffect("invalid appended resources")
        })?;
        Ok(())
    }

    /// Makes later placements show the new contents of textures no placed decal uses.
    pub fn replace_textures(&mut self, replaced: &SceneReplacements) -> Result<(), DrawError> {
        if replaced.is_empty() {
            return Ok(());
        }
        self.scene
            .replace_resources(replaced.clone())
            .map_err(|_| crate::frame::FrameError::UnsupportedEffect("invalid replaced texture"))?;
        // A removed decal's palette stays until a frame needs another one, and placing the same
        // material again would reuse it.
        let materials = self.scene.resources().materials();
        self.palette.get_mut().take_if(|palette| {
            palette.materials.iter().any(|&id| {
                CHANNELS
                    .iter()
                    .filter_map(|channel| channel.handle(&materials[id as usize]))
                    .any(|used| replaced.textures.iter().any(|(handle, _)| *handle == used))
            })
        });
        Ok(())
    }

    /// The previous-frame block buffer of the selected frame slot.
    pub fn previous_buffer(&self) -> &wgpu::Buffer {
        &self.previous[self.slot]
    }

    pub fn light_buffer(&self) -> &wgpu::Buffer {
        &self.local_lights[self.slot]
    }

    #[cfg(test)]
    pub fn group(&self) -> wgpu::BindGroup {
        self.binding().group
    }

    pub fn binding(&self) -> FrameBinding {
        self.bindings.read()[self.slot].clone()
    }

    pub fn prepare(&self, frame: &crate::frame::FrameUniform, buffer: &wgpu::Buffer) -> Vec<u8> {
        let selected = selected(
            &self.entries,
            frame.selection_view_projection(),
            frame.camera_position,
        );
        let mut bindings = self.bindings.write();
        let binding = &mut bindings[self.slot];
        let mut shared = self.palette.write();
        let current = shared
            .as_ref()
            .filter(|palette| palette.materials == self.materials)
            .cloned();
        let palette = current.unwrap_or_else(|| {
            shared
                .insert(Arc::new(Palette {
                    _empty_texture: None,
                    materials: self.materials.clone(),
                    views: self.palette_views(),
                    sampler: decal_sampler(&self.device),
                }))
                .clone()
        });
        // Equal materials do not mean equal contents: this slot may hold a palette from before
        // one of their textures was replaced.
        if !Arc::ptr_eq(&binding.palette, &palette) {
            binding.palette = palette;
            binding.group = self.frame_group(&self.layout, binding, buffer, None);
        }
        self.bytes(&selected)
    }

    pub(super) fn frame_group(
        &self,
        layout: &wgpu::BindGroupLayout,
        binding: &FrameBinding,
        frame: &wgpu::Buffer,
        histogram: Option<&wgpu::Buffer>,
    ) -> wgpu::BindGroup {
        let slot = binding.slot;
        group_with(
            &self.device,
            layout,
            FrameBuffers {
                frame,
                decals: &self.buffers[slot],
                previous: &self.previous[slot],
                local_lights: &self.local_lights[slot],
                histogram,
            },
            &binding.palette.views,
            &binding.palette.sampler,
        )
    }

    fn palette_views(&self) -> Vec<wgpu::TextureView> {
        let limits = self.device.limits();
        let count = if extra_bindings(&limits).next().is_some() {
            2
        } else {
            1
        };
        (0..count)
            .flat_map(|array| {
                self.channels
                    .iter()
                    .map(move |channel| channel.view(self, array))
            })
            .collect()
    }

    fn bytes(&self, selected: &[usize]) -> Vec<u8> {
        assert!(selected.len() <= LIMIT);
        let mut values = vec![
            f32::from_bits(u32::try_from(selected.len()).expect("bounded decals")),
            0.0,
            0.0,
            0.0,
        ];
        for &index in selected {
            let Entry {
                decal,
                model,
                surface,
                ..
            } = &self.entries[index];
            values.extend(model.inverse().to_cols_array());
            let axis = match decal.axis {
                SceneDecalAxis::X => Vec3::X,
                SceneDecalAxis::Y => Vec3::Y,
                SceneDecalAxis::Z => Vec3::Z,
            };
            values.extend(
                model
                    .inverse()
                    .transpose()
                    .transform_vector3(axis)
                    .normalize()
                    .to_array(),
            );
            values.push(unit(decal.edge_fade_micro));
            values.extend([
                surface[0],
                surface[1],
                unit(decal.angle_cutoff_micro),
                unit(decal.angle_fade_micro),
            ]);
            values.extend(selection(decal, &self.channels).map(f32::from_bits));
            mapping_values(&mut values, decal, surface[2]);
            values.extend(decal.color_modifier.rgb_scale_micro.map(unit));
            values.push(unit(decal.color_modifier.opacity_micro));
        }
        let mut bytes: Vec<_> = values.into_iter().flat_map(f32::to_le_bytes).collect();
        assert!(bytes.len() <= VOLUME_BYTES);
        bytes.resize(VOLUME_BYTES, 0);
        let bounds: Vec<_> = selected.iter().map(|&i| self.entries[i].bounds).collect();
        bytes.extend(coverage::bytes(&bounds));
        bytes
    }
}

fn selection(decal: &SceneDecal, channels: &[ChannelPlan; 3]) -> [u32; 4] {
    let [albedo, normal, surface] = channels
        .each_ref()
        .map(|channel| channel.slot(decal.material.raw()));
    [
        receiver_and_alpha_test(decal),
        albedo.layer,
        match decal.axis {
            SceneDecalAxis::X => 0,
            SceneDecalAxis::Y => 1,
            SceneDecalAxis::Z => 2,
        },
        normal.layer
            | (surface.layer << 8)
            | ((SceneDecalWriteMask::ALL.bits() ^ decal.write_mask.bits()) << 16)
            | normal_frame_bits(decal.mapping.normal_frame)
            | (u32::from(
                decal.color_modifier.alpha_mode
                    == worldrunner_render_plan::SceneDecalAlphaMode::OpacityEdge,
            ) << 20)
            | (albedo.array << 21)
            | (normal.array << 22)
            | (surface.array << 23),
    ]
}

// Each volume is 160 bytes, following the 16-byte list header.
// selection.x: receivers 0..1, alpha cutoff millionths 2..21, alpha-test enable 22.
// selection.w: normal layer 0..7, surface layer 8..15, inverted write mask 16..18,
// ReceiverWorld 19, OpacityEdge 20, albedo/normal/surface arrays 21..23.
fn receiver_and_alpha_test(decal: &SceneDecal) -> u32 {
    decal.receivers.bits()
        | decal
            .alpha_test_cutoff_micro
            .map_or(0, |cutoff| (1 << 22) | (cutoff << 2))
}

fn mapping_values(values: &mut Vec<f32>, decal: &SceneDecal, alpha: f32) {
    let (threshold, exponent) = match decal.mapping.angle {
        worldrunner_render_plan::SceneDecalAngle::Linear => (0.0, 0.0),
        worldrunner_render_plan::SceneDecalAngle::Power {
            threshold_micro,
            exponent_micro,
        } => (unit(threshold_micro), unit(exponent_micro)),
    };
    values.extend([
        alpha,
        threshold,
        exponent,
        if decal.mapping.double_sided { 1.0 } else { 0.0 },
    ]);
    values.extend(decal.mapping.uv_scale_micro.map(|x| {
        crate::view::meters_scalar(x.unsigned_abs()) / 1000.0 * if x < 0 { -1.0 } else { 1.0 }
    }));
    values.extend(decal.mapping.uv_offset_micro.map(|x| {
        crate::view::meters_scalar(x.unsigned_abs()) / 1000.0 * if x < 0 { -1.0 } else { 1.0 }
    }));
}

fn normal_frame_bits(frame: worldrunner_render_plan::SceneDecalNormalFrame) -> u32 {
    match frame {
        worldrunner_render_plan::SceneDecalNormalFrame::Projection => 0,
        worldrunner_render_plan::SceneDecalNormalFrame::ReceiverWorld => 1 << 19,
    }
}

fn entry(scene: &RenderScene, id: u64, decal: SceneDecal) -> Entry {
    let model = crate::geometry::model_matrix(&decal.transform)
        * Mat4::from_scale(Vec3::from_array(
            decal.dimensions_millimeters.map(crate::view::meters_scalar),
        ));
    let center = model.w_axis.truncate();
    let half = (model.x_axis.truncate().abs()
        + model.y_axis.truncate().abs()
        + model.z_axis.truncate().abs())
        * 0.5;
    let material = &scene.resources().materials()[decal.material.raw() as usize];
    Entry {
        id,
        decal,
        model,
        bounds: Bounds {
            min: center - half,
            max: center + half,
        },
        surface: [
            unit(material.roughness_micro()),
            unit(material.metalness_micro()),
            unit(material.alpha_factor_micro()),
        ],
    }
}
fn unit(value: u32) -> f32 {
    crate::view::meters_scalar(value) / 1000.0
}
fn empty_buffer(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>, DrawError> {
    Ok(census.create_buffer(
        device,
        "decal volumes",
        worldrunner_render_gpu::census::ResourceClass::Uniform,
        &wgpu::BufferDescriptor {
            label: Some("decal volumes"),
            size: BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        },
    )?)
}
fn previous_buffer(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>, DrawError> {
    Ok(census.create_buffer(
        device,
        "previous frame",
        worldrunner_render_gpu::census::ResourceClass::Uniform,
        &wgpu::BufferDescriptor {
            label: Some("previous frame"),
            size: crate::frame::temporal::PREVIOUS_FRAME_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        },
    )?)
}
fn tracked_empty_texture(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<worldrunner_render_gpu::census::Tracked<wgpu::Texture>, DrawError> {
    Ok(census.create_texture(
        device,
        "empty decal array",
        worldrunner_render_gpu::census::ResourceClass::Texture,
        &wgpu::TextureDescriptor {
            label: Some("empty decal array"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
    )?)
}
fn empty_texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("empty decal array"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}
fn array_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}
#[cfg(test)]
pub(crate) fn empty_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let zero_lights = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("immutable zero local lights test buffer"),
        size: super::local_lights::BYTES,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    empty_group_with_lights(device, layout, frame, &zero_lights)
}

pub(crate) fn empty_group_with_lights(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    zero_lights: &wgpu::Buffer,
) -> wgpu::BindGroup {
    empty_group_with(
        device,
        layout,
        FrameBuffers {
            frame,
            decals: &device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("decal volumes"),
                size: BYTES as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            previous: &device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("previous frame"),
                size: crate::frame::temporal::PREVIOUS_FRAME_BYTES as u64,
                usage: wgpu::BufferUsages::UNIFORM
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            local_lights: zero_lights,
            histogram: None,
        },
    )
}
fn empty_group_with(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffers: FrameBuffers<'_>,
) -> wgpu::BindGroup {
    let palette = Palette::empty(device, &worldrunner_render_gpu::census::MemoryCensus::new())
        .expect("test decal palette allocation");
    group_with(device, layout, buffers, &palette.views, &palette.sampler)
}

fn decal_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&crate::upload::material_sampler_descriptor(
        worldrunner_render_plan::TextureAnisotropy::default(),
    ))
}

fn group_with(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffers: FrameBuffers<'_>,
    views: &[wgpu::TextureView],
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let mut entries = vec![
        wgpu::BindGroupEntry {
            binding: 0,
            resource: buffers.frame.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: buffers.decals.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::Sampler(sampler),
        },
        wgpu::BindGroupEntry {
            binding: 6,
            resource: buffers.previous.as_entire_binding(),
        },
    ];
    entries.push(wgpu::BindGroupEntry {
        binding: super::local_lights::BINDING,
        resource: buffers.local_lights.as_entire_binding(),
    });
    if let Some(histogram) = buffers.histogram {
        entries.push(wgpu::BindGroupEntry {
            binding: super::local_light_diagnostics::HISTOGRAM_BINDING,
            resource: histogram.as_entire_binding(),
        });
    }
    let limits = device.limits();
    let bindings = [2, 4, 5]
        .into_iter()
        .chain(extra_bindings(&limits).map(|(binding, _)| binding));
    entries.extend(
        bindings
            .zip(views)
            .map(|(binding, view)| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            }),
    );
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("scene frame and decals"),
        layout,
        entries: &entries,
    })
}

fn selected(entries: &[Entry], matrix: Mat4, camera: Vec3) -> Vec<usize> {
    let frustum = Frustum::new(matrix);
    let mut selected: Vec<_> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| frustum.intersects(e.bounds))
        .map(|(i, _)| i)
        .collect();
    selected.sort_by(|&a, &b| {
        let a = &entries[a];
        let b = &entries[b];
        b.decal
            .priority
            .cmp(&a.decal.priority)
            .then_with(|| {
                a.model
                    .w_axis
                    .truncate()
                    .distance_squared(camera)
                    .total_cmp(&b.model.w_axis.truncate().distance_squared(camera))
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    selected.truncate(LIMIT);
    selected.sort_unstable();
    selected
}

#[cfg(test)]
mod tests;

pub(super) fn selected_count(bytes: &[u8]) -> usize {
    u32::from_le_bytes(bytes[..4].try_into().expect("decal header")) as usize
}
