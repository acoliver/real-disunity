#[cfg(all(test, feature = "test-support"))]
#[path = "../compositor/overlay/indexed.rs"]
mod overlay_indexed;
#[cfg(all(test, feature = "test-support", target_os = "linux"))]
#[path = "owner_snapshot_tests.rs"]
mod owner_snapshot_tests;

#[cfg(test)]
mod test_hooks;
#[cfg(test)]
#[path = "gpu_tests.rs"]
mod tests;

use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};
use wgpu::{
    BindGroup, BindGroupLayout, Buffer, BufferUsages, Device, Queue, RenderPass, Sampler, Texture,
    TextureView, TextureViewDescriptor,
};
use worldrunner_render_plan::SceneTexture;
#[cfg(all(feature = "test-support", target_os = "linux"))]
use worldrunner_render_plan::{TextureFilter, TextureSampler, TextureWrap};
use worldrunner_render_program::runtime::{PreparedProgramDraw, TargetSignature};

pub(super) use super::overlay_scissor::scissor_rect;
use super::unlit::{QuadResources, RuntimeContext, UnlitRuntime, prepare_quads};
use super::validation::validate_quad;
use super::{DynamicError, DynamicQuad};
#[cfg(all(feature = "test-support", target_os = "linux"))]
use crate::compositor::overlay_trace::{Draw, PassWitness};
use crate::geometry::{BILLBOARD_FIXED, pack_model_instance, push_f32, push_vec3};
use crate::pipeline::MATERIAL_UNIFORM_BYTES;
use crate::renderer::ScenePipelines;
use crate::texture::prepare_texture;
use crate::upload::{MATERIAL_GROUP, material_group, upload_texture};
use worldrunner_render_gpu::resource::upload_buffer;

/// What staging quads needs besides the quads: the scene's placeholder texture and sampler, and
/// where the quads are drawn.
pub(crate) struct DynamicBindings<'a> {
    pub placeholder: &'a Texture,
    pub sampler: &'a Sampler,
    pub target: QuadTarget<'a>,
}

/// Where staged quads are drawn.
pub(crate) enum QuadTarget<'a> {
    /// The scene's main pass, through the program runtime.
    Scene(SceneStaging<'a>),
    /// The retained-UI overlay, which keeps its own fixed pipeline over the material layout that
    /// pipeline was built with.
    Overlay(&'a BindGroupLayout),
}

/// What staging quads for the scene's main pass needs: the pipelines whose pass the first
/// preparation is for, the frame uniform of each frame slot and the runtime that prepares the
/// draws.
pub(crate) struct SceneStaging<'a> {
    pub pipelines: &'a ScenePipelines,
    pub frames: Vec<Buffer>,
    pub runtime: &'a mut UnlitRuntime,
    pub authority: &'a worldrunner_render_gpu::submission::SubmissionAuthority,
}

/// A texture and its default view.
#[derive(Clone, Copy)]
struct ViewedTexture<'a> {
    texture: &'a Texture,
    view: &'a TextureView,
}

/// The textures quads sample and the default view of each, entry for entry.
#[derive(Clone, Copy)]
struct TextureTable<'a> {
    textures: &'a [Texture],
    views: &'a [TextureView],
}

struct QuadBindings<'a> {
    placeholder: ViewedTexture<'a>,
    textures: TextureTable<'a>,
    samplers: &'a [Sampler],
    sampler: &'a Sampler,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    sampler_creations: &'a [Option<crate::compositor::overlay_trace::SamplerCreation>],
    indices: &'a Buffer,
    overlay_layout: Option<&'a BindGroupLayout>,
    /// The entry of `textures` that holds the host's layer atlas, whose colour is premultiplied.
    layer: Option<usize>,
}

/// One instanced draw of adjacent compatible quads: what it draws with, and how many instances.
/// The scene's pass clips nothing, so the clip rectangle only keeps quads with different ones in
/// different draws; the overlay scissors each draw to it and binds `material`.
#[derive(Debug)]
struct QuadDraw {
    resources: Arc<QuadResources>,
    instance_count: u32,
    clip_rect: Option<[u32; 4]>,
    material: Option<BindGroup>,
    distance: Option<BindGroup>,
    depth_test: bool,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    texture_slot: Option<usize>,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    vertex_uv_bytes: Vec<u8>,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    distance_uniform_bytes: Vec<u8>,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    sampler_creation: Option<crate::compositor::overlay_trace::SamplerCreation>,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    geometry_creation: Option<crate::compositor::overlay_trace::OverlayGeometryCreation>,
}

/// The draws prepared for the pass a signature describes, a draw of each quad group for each
/// frame slot.
#[derive(Debug)]
struct Prepared {
    signature: TargetSignature,
    draws: Vec<Vec<PreparedProgramDraw>>,
}

/// A texture the quads sample that the caller owns, as the host's render texture a UI draw reads.
#[derive(Clone, Debug)]
pub(crate) struct ExternalTexture {
    pub texture: Texture,
    pub sampler: Sampler,
}

#[derive(Debug, Default)]
pub(crate) struct DynamicGpu {
    textures: Vec<Texture>,
    samplers: Vec<Sampler>,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    sampler_creations: Vec<Option<crate::compositor::overlay_trace::SamplerCreation>>,
    /// Sampled after `textures`: a quad's texture index counts past the owned ones.
    external: Vec<ExternalTexture>,
    draws: Vec<QuadDraw>,
    indices: Option<Buffer>,
    frames: Vec<Buffer>,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    stand_in: Option<StandInProvenance>,
    prepared: Vec<Prepared>,
    /// The entry of `textures` that is a host's layer atlas.
    layer: Option<usize>,
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
pub(crate) struct StagedOverlayRoles {
    pub(crate) texture_slot: usize,
    pub(crate) original_atlas: bool,
    pub(crate) stand_in: Option<StandInProvenance>,
    pub(crate) fallbacks: [(Texture, TextureView, Sampler); 2],
    pub(crate) middle: (
        Texture,
        TextureView,
        Sampler,
        crate::compositor::overlay_trace::SamplerCreation,
    ),
    pub(crate) material_group: BindGroup,
    pub(crate) distance_group: BindGroup,
    pub(crate) index_buffer: Buffer,
}
#[cfg(all(feature = "test-support", target_os = "linux"))]
#[derive(Clone, Debug)]
pub struct StandInProvenance {
    pub slot: usize,
    pub source: SceneTexture,
    pub uploaded_backing: Texture,
}

impl DynamicGpu {
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    pub(crate) fn capture_overlay_layer_stand_in(
        &mut self,
        overlay: &crate::simulation::UiOverlay,
    ) {
        self.stand_in = overlay.layer_stand_in_source().and_then(|(slot, source)| {
            self.textures
                .get(slot)
                .cloned()
                .map(|uploaded_backing| StandInProvenance {
                    slot,
                    source: source.clone(),
                    uploaded_backing,
                })
        });
    }

    pub(crate) fn set_textures(
        &mut self,
        device: &Device,
        queue: &Queue,
        textures: &[SceneTexture],
    ) -> Result<(), DynamicError> {
        let prepared = textures
            .iter()
            .enumerate()
            .map(|(index, texture)| {
                texture
                    .validate()
                    .map_err(|source| DynamicError::TextureDomain { index, source })?;
                let prepared = prepare_texture(texture)
                    .map_err(|source| DynamicError::Texture { index, source })?;
                super::validation::validate_texture(device, &prepared)?;
                Ok(prepared)
            })
            .collect::<Result<Vec<_>, DynamicError>>()?;
        let uploaded = prepared
            .iter()
            .map(|texture| upload_texture(device, queue, texture))
            .collect::<Result<Vec<_>, _>>()?;
        self.samplers = textures
            .iter()
            .map(|t| super::sampling::create_sampler(device, t.sampler()))
            .collect();
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        {
            self.sampler_creations = textures
                .iter()
                .map(|texture| Some(sampler_creation(texture.sampler())))
                .collect();
        }
        self.textures = uploaded;
        self.layer = None;
        self.draws.clear();
        self.prepared.clear();
        Ok(())
    }

    /// Puts the layer atlas a host owns in the place of entry `index` of the table, which an upload
    /// made as its stand-in. The atlas holds colour multiplied by its alpha, which the overlay
    /// composites as such. The quads are staged again afterwards, as after `set_textures`.
    pub(crate) fn replace_texture(&mut self, index: usize, texture: Texture) {
        self.textures[index] = texture;
        self.layer = Some(index);
        self.draws.clear();
        self.prepared.clear();
    }

    /// Sets the textures the quads sample beyond the ones the caller made with `set_textures`,
    /// which come after them in the quads' texture indices. Call it after `set_textures` and
    /// before `set_quads`.
    pub(crate) fn set_external(&mut self, external: Vec<ExternalTexture>) {
        self.external = external;
        self.draws.clear();
        self.prepared.clear();
    }

    pub(crate) fn set_quads(
        &mut self,
        device: &Device,
        queue: &Queue,
        bindings: DynamicBindings<'_>,
        quads: &[DynamicQuad],
    ) -> Result<(), DynamicError> {
        let ordered = self.painter_order(device, quads)?;
        let placeholder = bindings
            .placeholder
            .create_view(&TextureViewDescriptor::default());
        let mut textures = self.textures.clone();
        let mut samplers = self.samplers.clone();
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        let mut sampler_creations = self.sampler_creations.clone();
        let mut views: Vec<_> = self
            .textures
            .iter()
            .map(|texture| texture.create_view(&TextureViewDescriptor::default()))
            .collect();
        for external in &self.external {
            textures.push(external.texture.clone());
            samplers.push(external.sampler.clone());
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            sampler_creations.push(None);
            // Level 0 of one layer, whatever the host made: nothing generates the smaller levels
            // of a render texture the UI shows.
            views.push(external.texture.create_view(&TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                mip_level_count: Some(1),
                array_layer_count: Some(1),
                ..TextureViewDescriptor::default()
            }));
        }
        let indices = self.quad_indices(device, queue);
        let (stage, overlay_layout) = match bindings.target {
            QuadTarget::Scene(stage) => (Some(stage), None),
            QuadTarget::Overlay(layout) => (None, Some(layout)),
        };
        let material_bindings = QuadBindings {
            placeholder: ViewedTexture {
                texture: bindings.placeholder,
                view: &placeholder,
            },
            textures: TextureTable {
                textures: &textures,
                views: &views,
            },
            samplers: &samplers,
            sampler: bindings.sampler,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            sampler_creations: &sampler_creations,
            indices: &indices,
            overlay_layout,
            layer: self.layer,
        };
        let draws: Vec<_> = ordered
            .chunk_by(|a, b| compatible(a, b))
            .map(|group| QuadDraw::upload(device, queue, &material_bindings, group))
            .collect();
        let (frames, prepared) = prepare_stage(device, stage, &draws)?;
        self.draws = draws;
        self.frames = frames;
        self.prepared = prepared;
        Ok(())
    }

    /// Captures the exact staged three-role fixture resources before overlay encoding.
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    pub(crate) fn staged_overlay_roles(&self, layer_slot: usize) -> Option<StagedOverlayRoles> {
        let [red, middle, yellow] = self.draws.as_slice() else {
            return None;
        };
        if overlay_role_slots(
            &[red.texture_slot, middle.texture_slot, yellow.texture_slot],
            layer_slot,
        )? != [0, 1, 2]
            || red.depth_test
            || middle.depth_test
            || yellow.depth_test
        {
            return None;
        }
        let sampler_creation = middle.sampler_creation?;
        let material_group = middle.material.as_ref()?.clone();
        let distance_group = middle.distance.as_ref()?.clone();
        let index_buffer = self.indices.as_ref()?.clone();
        let texture_slot = middle.texture_slot?;
        Some(StagedOverlayRoles {
            texture_slot,
            original_atlas: self.layer == Some(texture_slot),
            stand_in: self.stand_in.clone(),
            fallbacks: [
                (
                    red.resources.albedo.clone(),
                    red.resources.albedo_view.clone(),
                    red.resources.sampler.clone(),
                ),
                (
                    yellow.resources.albedo.clone(),
                    yellow.resources.albedo_view.clone(),
                    yellow.resources.sampler.clone(),
                ),
            ],
            middle: (
                middle.resources.albedo.clone(),
                middle.resources.albedo_view.clone(),
                middle.resources.sampler.clone(),
                sampler_creation,
            ),
            material_group,
            distance_group,
            index_buffer,
        })
    }

    fn painter_order<'q>(
        &self,
        device: &Device,
        quads: &'q [DynamicQuad],
    ) -> Result<Vec<&'q DynamicQuad>, DynamicError> {
        let count =
            u64::try_from(quads.len()).map_err(|_| DynamicError::DeviceLimit("quad count"))?;
        if count > u64::from(u32::MAX)
            || count.saturating_mul(crate::geometry::INSTANCE_STRIDE)
                > device.limits().max_buffer_size
        {
            return Err(DynamicError::DeviceLimit("instance buffer size"));
        }
        for (index, quad) in quads.iter().enumerate() {
            validate_quad(quad, index, self.textures.len() + self.external.len())?;
        }
        let mut ordered: Vec<_> = quads.iter().collect();
        ordered.sort_by_key(|quad| {
            (
                quad.overlay,
                quad.sorting_layer,
                quad.sorting_order,
                quad.hierarchy_order,
            )
        });
        Ok(ordered)
    }

    /// The index buffer of two triangles over a quad's four corners, made once and shared.
    fn quad_indices(&mut self, device: &Device, queue: &Queue) -> Buffer {
        self.indices
            .get_or_insert_with(|| {
                let indices: Vec<_> = [0u32, 1, 2, 0, 2, 3]
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect();
                upload_buffer(
                    device,
                    queue,
                    "dynamic quad indices",
                    BufferUsages::INDEX,
                    &indices,
                )
            })
            .clone()
    }

    /// Prepares the quads for the pass `pipelines` describe, if they are not yet, so the frame
    /// that draws into it records only state. Does nothing when there are no quads.
    ///
    /// # Errors
    /// Fails when the runtime refuses a draw for that pass.
    pub(crate) fn prepare_for(
        &mut self,
        runtime: &mut UnlitRuntime,
        pipelines: &ScenePipelines,
    ) -> Result<(), DynamicError> {
        if self.draws.is_empty() {
            return Ok(());
        }
        let signature = pipelines.unlit_signature()?;
        if self.prepared.iter().any(|set| set.signature == signature) {
            return Ok(());
        }
        let set = prepare_signature(
            None,
            runtime,
            pipelines,
            signature,
            &self.frames,
            &self.draws,
        )?;
        self.prepared.push(set);
        Ok(())
    }

    fn prepared_for(&self, signature: TargetSignature) -> Option<&Prepared> {
        self.prepared.iter().find(|set| set.signature == signature)
    }

    /// Makes the frame `encoder` records hold every prepared draw for the pass `pipelines`
    /// describe, and so their owners, until the frame is cancelled, dropped or completed on
    /// the GPU. A draw of each frame slot is held, since which slot a frame draws with is not
    /// settled until its transaction commits.
    ///
    /// # Errors
    /// Fails when the quads are not prepared for the pass, or the encoder is not a frame being
    /// recorded by the draws' authority.
    pub(crate) fn retain(
        &self,
        encoder: &wgpu::CommandEncoder,
        pipelines: &ScenePipelines,
    ) -> Result<(), DynamicError> {
        if self.draws.is_empty() {
            return Ok(());
        }
        let prepared = pipelines
            .unlit_signature()
            .ok()
            .and_then(|signature| self.prepared_for(signature))
            .ok_or(DynamicError::NotPrepared)?;
        for draw in prepared.draws.iter().flatten() {
            draw.retain(encoder)?;
        }
        Ok(())
    }

    /// Checks the raw pass restriction before any scene in the pass records draws.
    pub(crate) fn validate_draw(&self, pipelines: &ScenePipelines) {
        assert!(
            self.draws.is_empty()
                || pipelines
                    .unlit_signature()
                    .ok()
                    .and_then(|signature| self.prepared_for(signature))
                    .is_some(),
            "dynamic quads are prepared for the pass they draw into"
        );
    }

    /// Records the prepared draws for `slot`'s frame uniform into `pass`.
    ///
    /// # Panics
    /// Panics when the quads were not prepared for the pass `pipelines` describe. Staging them
    /// prepares them for the pipelines it is given, and the frame entry points prepare or refuse
    /// before they open a pass.
    pub(crate) fn draw(&self, pass: &mut RenderPass<'_>, slot: usize, pipelines: &ScenePipelines) {
        if self.draws.is_empty() {
            return;
        }
        let prepared = pipelines
            .unlit_signature()
            .ok()
            .and_then(|signature| self.prepared_for(signature))
            .expect("dynamic quads are prepared for the pass they draw into");
        for draw in &prepared.draws {
            draw[slot].record(pass);
        }
    }

    /// Draws the quads into the overlay's pass with its own fixed `pipeline`, or with
    /// `depth_pipeline` for depth-tested annotations, each draw clipped to its rectangle, or to
    /// the whole `viewport` without one, and not at all when the rectangle leaves nothing of it.
    /// Returns the draw calls and instances recorded, all of them and the depth-tested ones.
    ///
    /// # Panics
    /// Panics when the quads were not staged for the overlay, or a depth-tested draw has no
    /// `depth_pipeline`.
    pub(crate) fn draw_overlay(
        &self,
        pass: &mut RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        viewport: [u32; 2],
        depth_pipeline: Option<&wgpu::RenderPipeline>,
        #[cfg(all(feature = "test-support", target_os = "linux"))] witness: Option<
            &PassWitness<'_>,
        >,
    ) -> (crate::draw::DrawCount, crate::draw::DrawCount) {
        let mut count = crate::draw::DrawCount::default();
        let mut tested = crate::draw::DrawCount::default();
        if self.draws.is_empty() {
            return (count, tested);
        }
        pass.set_pipeline(pipeline);
        let index_buffer = self.indices.as_ref().expect("resident quads have indices");
        let index_format = wgpu::IndexFormat::Uint32;
        pass.set_index_buffer(index_buffer.slice(..), index_format);
        for draw in &self.draws {
            let Some(_effective_scissor) = set_scissor(pass, draw.clip_rect, viewport) else {
                continue;
            };
            let selected_pipeline = if draw.depth_test {
                depth_pipeline.expect("prepared depth-tested overlay pipeline")
            } else {
                pipeline
            };
            pass.set_pipeline(selected_pipeline);
            let material = draw
                .material
                .as_ref()
                .expect("overlay quads carry a material group");
            pass.set_bind_group(MATERIAL_GROUP, material, &[]);
            let distance = draw.distance.as_ref().expect("overlay distance group");
            pass.set_bind_group(2, distance, &[]);
            let resources = &draw.resources;
            let corners = resources
                .corner_colors
                .as_ref()
                .expect("overlay quads carry corner colours");
            pass.set_vertex_buffer(0, resources.vertices.slice(..));
            pass.set_vertex_buffer(1, resources.instance.slice(..));
            pass.set_vertex_buffer(2, resources.tint.slice(..));
            pass.set_vertex_buffer(3, corners.slice(..));
            let (first_index, end_index) = (0, resources.index_count);
            let base_vertex = 0;
            let (first_instance, end_instance) = (0, draw.instance_count);
            pass.draw_indexed(
                first_index..end_index,
                base_vertex,
                first_instance..end_instance,
            );
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            let chronology_token = witness.and_then(PassWitness::draw_token);
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            if let (Some(witness), Some(chronology_token)) = (witness, chronology_token) {
                witness.draw(Draw {
                    pipeline: selected_pipeline.clone(),
                    depth_tested: draw.depth_test,
                    viewport_extent: viewport,
                    authored_clip: draw.clip_rect,
                    scissor: _effective_scissor,
                    index_buffer: index_buffer.clone(),
                    index_format,
                    indices: first_index..end_index,
                    base_vertex,
                    instances: first_instance..end_instance,
                    material_group: material.clone(),
                    distance_group: distance.clone(),
                    texture: resources.albedo.clone(),
                    texture_view: resources.albedo_view.clone(),
                    sampler: resources.sampler.clone(),
                    streams: [
                        resources.vertices.clone(),
                        resources.instance.clone(),
                        resources.tint.clone(),
                        corners.clone(),
                    ],
                    vertex_uv_bytes: draw.vertex_uv_bytes.clone(),
                    distance_uniform_bytes: draw.distance_uniform_bytes.clone(),
                    sampler_creation: draw.sampler_creation,
                    geometry_creation: draw
                        .geometry_creation
                        .clone()
                        .expect("overlay draws carry geometry creation evidence"),
                    chronology_token,
                });
            }
            #[cfg(all(test, feature = "test-support"))]
            overlay_indexed::record(overlay_indexed::IndexedCommand {
                depth_tested: draw.depth_test,
                scissor: _effective_scissor,
                index_count: draw.resources.index_count,
                instances: draw.instance_count,
            });
            count.draw(u64::from(draw.instance_count));
            if draw.depth_test {
                tested.draw(u64::from(draw.instance_count));
            }
        }
        (count, tested)
    }
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
fn overlay_role_slots(texture_slots: &[Option<usize>], layer_slot: usize) -> Option<[usize; 3]> {
    let [red, middle, yellow] = texture_slots else {
        return None;
    };
    (red.is_none() && *middle == Some(layer_slot) && yellow.is_none()).then_some([0, 1, 2])
}

/// The frame uniforms of the scene's slots and the draws prepared for the pass its pipelines
/// describe, when the quads are for the scene's pass and there are any. The overlay has neither.
fn prepare_stage(
    device: &Device,
    stage: Option<SceneStaging<'_>>,
    draws: &[QuadDraw],
) -> Result<(Vec<Buffer>, Vec<Prepared>), DynamicError> {
    let Some(stage) = stage else {
        return Ok((Vec::new(), Vec::new()));
    };
    if draws.is_empty() {
        return Ok((stage.frames, Vec::new()));
    }
    let signature = stage.pipelines.unlit_signature()?;
    let set = prepare_signature(
        Some(RuntimeContext {
            device,
            authority: stage.authority,
        }),
        stage.runtime,
        stage.pipelines,
        signature,
        &stage.frames,
        draws,
    )?;
    Ok((stage.frames, vec![set]))
}

/// A prepared draw of every quad group for each frame slot, for the pass `signature` describes.
fn prepare_signature(
    context: Option<RuntimeContext<'_>>,
    runtime: &mut UnlitRuntime,
    pipelines: &ScenePipelines,
    signature: TargetSignature,
    frames: &[Buffer],
    draws: &[QuadDraw],
) -> Result<Prepared, DynamicError> {
    let (runtime, program) = runtime.program(context, pipelines.unlit_source())?;
    let draws = draws
        .iter()
        .map(|draw| {
            prepare_quads(
                runtime,
                &program,
                signature,
                frames,
                &draw.resources,
                draw.instance_count,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Prepared { signature, draws })
}

impl QuadDraw {
    fn upload(
        device: &Device,
        queue: &Queue,
        bindings: &QuadBindings<'_>,
        group: &[&DynamicQuad],
    ) -> Self {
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
        let corner_color_bytes = bindings.overlay_layout.map(|_| pack_corner_colors(quad));
        let ViewedTexture {
            texture: albedo,
            view: albedo_view,
        } = quad
            .texture
            .map_or(bindings.placeholder, |index| ViewedTexture {
                texture: &bindings.textures.textures[index],
                view: &bindings.textures.views[index],
            });
        let sampler = quad
            .texture
            .map_or(bindings.sampler, |index| &bindings.samplers[index]);
        let resources = QuadResources {
            vertices: upload_buffer(
                device,
                queue,
                "dynamic quad",
                BufferUsages::VERTEX,
                &vertices,
            ),
            instance: upload_buffer(
                device,
                queue,
                "dynamic instances",
                BufferUsages::VERTEX,
                &instances,
            ),
            tint: upload_buffer(device, queue, "dynamic tints", BufferUsages::VERTEX, &tints),
            corner_colors: bindings.overlay_layout.map(|_| {
                upload_buffer(
                    device,
                    queue,
                    "overlay corner colours",
                    BufferUsages::VERTEX,
                    corner_color_bytes.as_deref().expect("overlay corner bytes"),
                )
            }),
            material: upload_buffer(
                device,
                queue,
                "dynamic material",
                BufferUsages::UNIFORM,
                &[0u8; MATERIAL_UNIFORM_BYTES],
            ),
            albedo: albedo.clone(),
            albedo_view: albedo_view.clone(),
            sampler: sampler.clone(),
            indices: bindings.indices.clone(),
            index_count: if quad.triangle_uv.is_some() { 3 } else { 6 },
        };
        let material = bindings.overlay_layout.map(|layout| {
            overlay_material(device, queue, layout, &resources, bindings.placeholder.view)
        });
        let distance_upload = bindings.overlay_layout.map(|_| {
            let premultiplied = quad.texture.is_some() && quad.texture == bindings.layer;
            super::distance::upload(device, queue, quad.distance_field, premultiplied)
        });
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        let vertex_uv_bytes = project_vertex_uvs(&vertices);
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        let sampler_creation = quad
            .texture
            .and_then(|index| bindings.sampler_creations.get(index).copied().flatten());
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        let geometry_creation = corner_color_bytes.as_deref().map(|corners| {
            crate::compositor::overlay_trace::OverlayGeometryCreation::from_uploads(
                &vertices, &instances, &tints, corners,
            )
        });
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        let (distance, distance_uniform_bytes) = match distance_upload {
            Some((group, bytes)) => (Some(group), bytes),
            None => (None, Vec::new()),
        };
        #[cfg(not(all(feature = "test-support", target_os = "linux")))]
        let distance = distance_upload.map(|(group, _)| group);
        Self {
            resources: Arc::new(resources),
            instance_count: u32::try_from(group.len()).expect("quad count was validated"),
            clip_rect: quad.clip_rect,
            material,
            distance,
            depth_test: quad.depth_test,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            texture_slot: quad.texture,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            vertex_uv_bytes,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            distance_uniform_bytes,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            sampler_creation,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            geometry_creation,
        }
    }
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
fn project_vertex_uvs(vertices: &[u8]) -> Vec<u8> {
    vertices
        .chunks_exact(crate::geometry::VERTEX_BYTES)
        .flat_map(|vertex| vertex[24..32].iter().copied())
        .collect()
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
fn sampler_creation(source: TextureSampler) -> crate::compositor::overlay_trace::SamplerCreation {
    use crate::compositor::overlay_trace::SamplerCreation;
    let filter = match source.filter {
        TextureFilter::Point => wgpu::FilterMode::Nearest,
        TextureFilter::Bilinear | TextureFilter::Trilinear => wgpu::FilterMode::Linear,
    };
    let address = |wrap| match wrap {
        TextureWrap::Repeat => wgpu::AddressMode::Repeat,
        TextureWrap::Clamp => wgpu::AddressMode::ClampToEdge,
        TextureWrap::Mirror => wgpu::AddressMode::MirrorRepeat,
    };
    SamplerCreation {
        source,
        address_u: address(source.wrap_u),
        address_v: address(source.wrap_v),
        address_w: wgpu::AddressMode::Repeat,
        mag_filter: filter,
        min_filter: filter,
        mipmap_filter: match source.filter {
            TextureFilter::Point | TextureFilter::Bilinear => wgpu::MipmapFilterMode::Nearest,
            TextureFilter::Trilinear => wgpu::MipmapFilterMode::Linear,
        },
    }
}

fn pack_quad(quad: &DynamicQuad) -> Vec<u8> {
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

/// The overlay's material group for one draw: the draw's texture and sampler over the shared
/// zero material block and the placeholder in the slots the unlit shader does not read.
fn overlay_material(
    device: &Device,
    queue: &Queue,
    layout: &BindGroupLayout,
    resources: &QuadResources,
    placeholder: &TextureView,
) -> BindGroup {
    let mut bound = [placeholder; 5];
    bound[0] = &resources.albedo_view;
    let heights = upload_buffer(
        device,
        queue,
        "dynamic contact heights",
        BufferUsages::STORAGE,
        &[0u8; 48],
    );
    material_group(
        device,
        layout,
        &resources.material,
        &bound,
        &resources.sampler,
        &heights,
    )
}

/// Clips the next draws to `clip`, a lower-left pixel rectangle, or to the whole target without
/// one. Returns the exact top-first rectangle applied, or `None` when it leaves nothing to draw.
fn set_scissor(
    pass: &mut RenderPass<'_>,
    clip: Option<[u32; 4]>,
    size: [u32; 2],
) -> Option<[u32; 4]> {
    let Some([x, y, width, height]) = scissor_rect(clip, size) else {
        return None;
    };
    pass.set_scissor_rect(x, y, width, height);
    Some([x, y, width, height])
}

fn compatible(a: &DynamicQuad, b: &DynamicQuad) -> bool {
    a.depth_test == b.depth_test
        && a.clip_rect == b.clip_rect
        && a.texture == b.texture
        && a.corners == b.corners
        && a.triangle_uv == b.triangle_uv
        && a.corner_colors == b.corner_colors
        && a.distance_field == b.distance_field
        && a.rect.map(f32::to_bits) == b.rect.map(f32::to_bits)
        && a.uv_rect.map(f32::to_bits) == b.uv_rect.map(f32::to_bits)
}

fn pack_corner_colors(quad: &DynamicQuad) -> Vec<u8> {
    let count = if quad.triangle_uv.is_some() { 3 } else { 4 };
    quad.corner_colors.unwrap_or([[1.; 4]; 4])[..count]
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
mod evidence_tests {
    use super::*;

    #[test]
    fn uv_projection_is_from_the_packed_56_byte_vertex_stream() {
        let quad = DynamicQuad {
            uv_rect: [0.125, 0.25, 0.75, 0.875],
            ..DynamicQuad::default()
        };
        let packed = pack_quad(&quad);
        assert_eq!(packed.len(), 4 * 56);
        let projected = project_vertex_uvs(&packed);
        let expected = [
            [0.125_f32, 0.875],
            [0.75, 0.875],
            [0.75, 0.25],
            [0.125, 0.25],
        ]
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
        assert_eq!(projected, expected);
    }

    #[test]
    fn point_clamp_sampler_provenance_resolves_to_created_descriptor_facts() {
        let source = TextureSampler {
            filter: TextureFilter::Point,
            wrap_u: TextureWrap::Clamp,
            wrap_v: TextureWrap::Clamp,
        };
        let facts = sampler_creation(source);
        assert_eq!(facts.source, source);
        assert_eq!(facts.address_u, wgpu::AddressMode::ClampToEdge);
        assert_eq!(facts.address_v, wgpu::AddressMode::ClampToEdge);
        assert_eq!(facts.address_w, wgpu::AddressMode::Repeat);
        assert_eq!(facts.mag_filter, wgpu::FilterMode::Nearest);
        assert_eq!(facts.min_filter, wgpu::FilterMode::Nearest);
        assert_eq!(facts.mipmap_filter, wgpu::MipmapFilterMode::Nearest);
    }
}
