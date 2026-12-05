//! Packs the shared scene and overlay streams. Overlay draws compare packed bytes before writing.
use super::{ExternalTexture, QuadBindings, QuadDraw};
use crate::dynamic::{DynamicQuad, gpu_work::upload_buffer, unlit::QuadResources};
use crate::geometry::{BILLBOARD_FIXED, pack_model_instance, push_f32, push_vec3};
use crate::pipeline::MATERIAL_UNIFORM_BYTES;
use crate::upload::material_group;
use glam::{Mat4, Quat, Vec3};
use std::{cell::OnceCell, sync::Arc};
use wgpu::{
    BindGroup, BindGroupLayout, Buffer, BufferUsages, Device, Queue, Sampler, Texture, TextureView,
    TextureViewDescriptor,
};

#[derive(Debug)]
pub(super) struct QuadBytes {
    vertices: Vec<u8>,
    instances: Vec<u8>,
    tints: Vec<u8>,
    corners: Option<Vec<u8>>,
}

impl QuadBytes {
    fn pack(group: &[&DynamicQuad], overlay: bool) -> Self {
        let quad = group[0];
        let vertices = pack_quad(quad);
        let mut instances = Vec::new();
        let mut tints = Vec::new();
        for quad in group {
            let model = Mat4::from_scale_rotation_translation(
                Vec3::from_array(quad.scale),
                Quat::from_array(quad.rotation).normalize(),
                Vec3::from_array(quad.position),
            );
            instances.extend_from_slice(&pack_model_instance(model));
            for channel in quad.tint {
                push_f32(&mut tints, channel);
            }
        }
        Self {
            vertices,
            instances,
            tints,
            corners: overlay.then(|| pack_corner_colors(quad)),
        }
    }
}

impl QuadDraw {
    pub(super) fn stage(
        device: &Device,
        queue: &Queue,
        bindings: &QuadBindings<'_>,
        group: &[&DynamicQuad],
        old: Option<&Self>,
    ) -> Self {
        let quad = group[0];
        let is_overlay = bindings.overlay.is_some();
        let bytes = QuadBytes::pack(group, is_overlay);
        let texture = bindings.texture(quad.texture);
        let upload = QuadUpload {
            device,
            queue,
            bindings,
            old,
        };
        let resources = upload.resources(quad, &bytes, &texture);
        let material = bindings
            .overlay
            .filter(|_| quad.stream_slot.is_none())
            .map(|overlay| upload.material_group(overlay.layout, &resources, &texture));
        let distance = is_overlay.then(|| upload.distance_group(quad));
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        let vertex_uv_bytes = project_vertex_uvs(&bytes.vertices);
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        let geometry_creation = bytes.corners.as_deref().map(|corners| {
            crate::compositor::overlay_trace::OverlayGeometryCreation::from_uploads(
                &bytes.vertices,
                &bytes.instances,
                &bytes.tints,
                corners,
            )
        });
        Self {
            resources: Arc::new(resources),
            bytes: is_overlay.then_some(bytes),
            external: texture.external,
            instance_count: u32::try_from(group.len()).expect("quad count was validated"),
            clip_rect: quad.clip_rect,
            stream_slot: quad.stream_slot,
            material,
            distance,
            depth_test: quad.depth_test,
            back_buffer: quad.back_buffer,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            texture_slot: quad.texture,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            sampler_creation: quad.texture.and_then(|index| {
                bindings
                    .geometry
                    .sampler_creations
                    .get(index)
                    .copied()
                    .flatten()
            }),
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            vertex_uv_bytes,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            geometry_creation,
        }
    }
}

struct TextureBinding<'a> {
    view: &'a OnceCell<TextureView>,
    texture: &'a Texture,
    sampler: &'a Sampler,
    external: bool,
}

impl QuadBindings<'_> {
    fn texture(&self, slot: Option<usize>) -> TextureBinding<'_> {
        let gpu = self.geometry;
        let Some(slot) = slot else {
            return TextureBinding {
                texture: self.placeholder,
                view: &self.fallback_view,
                sampler: self.sampler,
                external: false,
            };
        };
        if let Some(texture) = gpu.textures.get(slot) {
            let texture = if gpu.layer == Some(slot) {
                gpu.overlay_atlas.as_ref().unwrap_or(texture)
            } else {
                texture
            };
            return TextureBinding {
                texture,
                sampler: &gpu.samplers[slot],
                view: &self.views[slot],
                external: false,
            };
        }
        let ExternalTexture { texture, sampler } = &gpu.external[slot - gpu.textures.len()];
        TextureBinding {
            texture,
            sampler,
            external: true,
            view: &self.views[slot],
        }
    }
}

impl TextureBinding<'_> {
    fn view(&self) -> TextureView {
        self.view.get_or_init(|| self.create_view()).clone()
    }

    fn create_view(&self) -> TextureView {
        // A host render texture contributes only level zero of one layer.
        let descriptor = if self.external {
            TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                mip_level_count: Some(1),
                array_layer_count: Some(1),
                ..TextureViewDescriptor::default()
            }
        } else {
            TextureViewDescriptor::default()
        };
        self.texture.create_view(&descriptor)
    }
}

type StreamData<'a> = (&'a Buffer, &'a [u8]);

struct QuadUpload<'a> {
    device: &'a Device,
    queue: &'a Queue,
    bindings: &'a QuadBindings<'a>,
    old: Option<&'a QuadDraw>,
}

impl QuadUpload<'_> {
    fn resources(
        &self,
        quad: &DynamicQuad,
        bytes: &QuadBytes,
        source: &TextureBinding<'_>,
    ) -> QuadResources {
        let albedo_view = self
            .old
            .filter(|draw| {
                &draw.resources.albedo == source.texture && draw.external == source.external
            })
            .map_or_else(|| source.view(), |draw| draw.resources.albedo_view.clone());
        let material = self.material_uniform();
        QuadResources {
            vertices: self.vertex_buffer("dynamic quad", &bytes.vertices, |(r, b)| {
                Some((&r.vertices, &b.vertices))
            }),
            instance: self.vertex_buffer("dynamic instances", &bytes.instances, |(r, b)| {
                Some((&r.instance, &b.instances))
            }),
            tint: self.vertex_buffer("dynamic tints", &bytes.tints, |(r, b)| {
                Some((&r.tint, &b.tints))
            }),
            corner_colors: bytes.corners.as_deref().map(|corners| {
                self.vertex_buffer("overlay corner colours", corners, |(r, b)| {
                    Some((r.corner_colors.as_ref()?, b.corners.as_deref()?))
                })
            }),
            material,
            albedo: source.texture.clone(),
            albedo_view,
            sampler: source.sampler.clone(),
            indices: self.bindings.indices.clone(),
            index_count: if quad.triangle_uv.is_some() { 3 } else { 6 },
        }
    }

    fn vertex_buffer(
        &self,
        label: &str,
        bytes: &[u8],
        extract: for<'a> fn((&'a QuadResources, &'a QuadBytes)) -> Option<StreamData<'a>>,
    ) -> Buffer {
        let old = self
            .old
            .and_then(|draw| extract((draw.resources.as_ref(), draw.bytes.as_ref()?)));
        self.buffer(label, BufferUsages::VERTEX, bytes, old)
    }

    fn material_uniform(&self) -> Buffer {
        self.bindings
            .geometry
            .overlay_uniforms
            .as_ref()
            .map_or_else(
                || {
                    upload_buffer(
                        self.device,
                        self.queue,
                        "dynamic material",
                        BufferUsages::UNIFORM,
                        &[0; MATERIAL_UNIFORM_BYTES],
                    )
                },
                |uniforms| uniforms.material.clone(),
            )
    }

    fn buffer(
        &self,
        label: &str,
        usage: BufferUsages,
        bytes: &[u8],
        old: Option<(&Buffer, &[u8])>,
    ) -> Buffer {
        if let Some((buffer, old_bytes)) = old {
            if old_bytes.starts_with(bytes) {
                return buffer.clone();
            }
            let may_write = self
                .bindings
                .overlay
                .is_some_and(|overlay| overlay.write_in_place);
            if may_write && bytes.len() as u64 <= buffer.size() {
                self.queue.write_buffer(buffer, 0, bytes);
                #[cfg(all(test, feature = "test-support"))]
                super::super::gpu_work::observe(|work| work.buffer_writes += 1);
                return buffer.clone();
            }
        }
        upload_buffer(self.device, self.queue, label, usage, bytes)
    }

    fn material_group(
        &self,
        layout: &BindGroupLayout,
        resources: &QuadResources,
        source: &TextureBinding<'_>,
    ) -> BindGroup {
        let uniforms = self
            .bindings
            .geometry
            .overlay_uniforms
            .as_ref()
            .expect("overlay uniforms");
        if let Some(group) = self
            .old
            .filter(|old| {
                old.resources.albedo_view == resources.albedo_view
                    && &old.resources.sampler == source.sampler
            })
            .and_then(|old| old.material.as_ref())
        {
            return group.clone();
        }
        let mut bound = [&uniforms.placeholder; 5];
        bound[0] = &resources.albedo_view;
        #[cfg(all(test, feature = "test-support"))]
        super::super::gpu_work::observe(|work| work.material_bindings += 1);
        material_group(
            self.device,
            layout,
            &resources.material,
            &bound,
            source.sampler,
            &uniforms.heights,
        )
    }

    fn distance_group(&self, quad: &DynamicQuad) -> DistanceBinding {
        let uniforms = self
            .bindings
            .geometry
            .overlay_uniforms
            .as_ref()
            .expect("overlay uniforms");
        let premultiplied = quad.texture.is_some() && quad.texture == self.bindings.geometry.layer;
        let bytes = super::super::distance::pack(
            quad.distance_field,
            premultiplied,
            quad.desaturation,
            quad.gamma,
        );
        let old = self.old.and_then(|draw| draw.distance.as_ref());
        let uniform = self.buffer(
            "UI distance style",
            BufferUsages::UNIFORM,
            &bytes,
            old.map(|d| (&d.uniform, d.bytes.as_slice())),
        );
        let group = match old.filter(|d| d.uniform == uniform) {
            Some(old) => old.group.clone(),
            None => self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("UI distance style"),
                layout: &uniforms.distance_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                }],
            }),
        };
        DistanceBinding {
            uniform,
            group,
            bytes,
        }
    }
}

#[derive(Debug)]
pub(super) struct DistanceBinding {
    uniform: Buffer,
    pub(super) group: BindGroup,
    pub(super) bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub(super) struct OverlayUniforms {
    material: Buffer,
    heights: Buffer,
    placeholder: TextureView,
    distance_layout: BindGroupLayout,
}

impl OverlayUniforms {
    pub(super) fn new(device: &Device, queue: &Queue, placeholder: &Texture) -> Self {
        Self {
            material: upload_buffer(
                device,
                queue,
                "overlay material",
                BufferUsages::UNIFORM,
                &[0; MATERIAL_UNIFORM_BYTES],
            ),
            heights: upload_buffer(
                device,
                queue,
                "overlay contact heights",
                BufferUsages::STORAGE,
                &[0; 48],
            ),
            placeholder: placeholder.create_view(&TextureViewDescriptor::default()),
            distance_layout: super::super::distance::layout(device),
        }
    }
}

pub(super) fn pack_quad(quad: &DynamicQuad) -> Vec<u8> {
    let [left, bottom, right, top] = quad.rect;
    let [u0, v0, u1, v1] = quad.uv_rect;
    let mut bytes = Vec::with_capacity(4 * crate::geometry::VERTEX_BYTES);
    for (index, (x, z, u, v)) in [
        (left, bottom, u0, v1),
        (right, bottom, u1, v1),
        (right, top, u1, v0),
        (left, top, u0, v0),
    ]
    .into_iter()
    .enumerate()
    {
        if quad.triangle_uv.is_some() && index == 3 {
            break;
        }
        let [u, v] = quad.triangle_uv.map_or([u, v], |uv| uv[index]);
        let position = quad.corners.map_or(Vec3::new(x, 0., z), |corners| {
            Vec3::from_array(corners[index])
        });
        push_vec3(&mut bytes, position);
        push_vec3(&mut bytes, Vec3::NEG_Y);
        push_f32(&mut bytes, u);
        push_f32(&mut bytes, v);
        bytes.extend_from_slice(&BILLBOARD_FIXED.to_le_bytes());
        push_f32(&mut bytes, 1.0);
        bytes.extend_from_slice(&[0; 16]);
    }
    bytes
}

pub(super) fn pack_corner_colors(quad: &DynamicQuad) -> Vec<u8> {
    let count = if quad.triangle_uv.is_some() { 3 } else { 4 };
    quad.corner_colors.unwrap_or([[1.; 4]; 4])[..count]
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
pub(super) fn project_vertex_uvs(vertices: &[u8]) -> Vec<u8> {
    vertices
        .chunks_exact(crate::geometry::VERTEX_BYTES)
        .flat_map(|vertex| vertex[24..32].iter().copied())
        .collect()
}
