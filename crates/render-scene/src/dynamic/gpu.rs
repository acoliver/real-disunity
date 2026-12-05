mod stream_images;
use stream_images::StreamPlaneSet;
pub(crate) use stream_images::StreamResidency;
mod textures;
pub(crate) use textures::OverlayImages;
use textures::OverlayTextureCache;

#[path = "gpu/helpers.rs"]
mod helpers;
use helpers::record_overlay_item;
mod quad_upload;
use quad_upload::{DistanceBinding, OverlayUniforms, QuadBytes};
#[cfg(test)]
use quad_upload::{pack_corner_colors, pack_quad};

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

use std::{cell::OnceCell, ops::Range, sync::Arc};
use worldrunner_world_simulation::ui::presentation::{UiBlur, UiDrawKind};

use wgpu::{
    BindGroup, BindGroupLayout, Buffer, BufferUsages, Device, Queue, RenderPass, Sampler, Texture,
    TextureView,
};
use worldrunner_render_plan::SceneTexture;
#[cfg(all(feature = "test-support", target_os = "linux"))]
use worldrunner_render_plan::{TextureFilter, TextureSampler, TextureWrap};
use worldrunner_render_program::runtime::{PreparedProgramDraw, TargetSignature};

use super::gpu_work::{upload_buffer, upload_texture};
pub(super) use super::overlay_scissor::scissor_rect;
use super::unlit::{QuadResources, RuntimeContext, UnlitRuntime, prepare_quads};
use super::validation::validate_quad;
use super::{DynamicError, DynamicQuad};
#[cfg(all(feature = "test-support", target_os = "linux"))]
use crate::compositor::overlay_trace::{Draw, PassWitness};
use crate::renderer::ScenePipelines;
use crate::texture::prepare_texture;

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
    Overlay(OverlayStaging<'a>),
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

pub(crate) struct OverlayStaging<'a> {
    pub layout: &'a BindGroupLayout,
    pub previous: Option<&'a DynamicGpu>,
    pub write_in_place: bool,
}

struct QuadBindings<'a> {
    placeholder: &'a Texture,
    sampler: &'a Sampler,
    indices: &'a Buffer,
    geometry: &'a DynamicGpu,
    views: Vec<OnceCell<TextureView>>,
    fallback_view: OnceCell<TextureView>,
    overlay: Option<&'a OverlayStaging<'a>>,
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
    distance: Option<DistanceBinding>,
    bytes: Option<QuadBytes>,
    external: bool,
    depth_test: bool,
    back_buffer: Option<UiDrawKind>,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    texture_slot: Option<usize>,
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    vertex_uv_bytes: Vec<u8>,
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
    overlay_atlas: Option<Texture>,
    overlay_texture_cache: OverlayTextureCache,
    stream_slots: Vec<std::rc::Rc<StreamPlaneSet>>,
    overlay_uniforms: Option<OverlayUniforms>,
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
            .map(|(index, texture)| prepare_dynamic_texture(device, index, texture))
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

    pub(crate) fn set_quads(
        &mut self,
        device: &Device,
        queue: &Queue,
        bindings: DynamicBindings<'_>,
        quads: &[DynamicQuad],
    ) -> Result<(), DynamicError> {
        let ordered = Self::preflight_quads(
            device,
            quads,
            self.textures.len() + self.external.len(),
            self.stream_slots.len(),
        )?;
        self.stage_quads(device, queue, bindings, &ordered)
    }

    pub(crate) fn stage_quads(
        &mut self,
        device: &Device,
        queue: &Queue,
        bindings: DynamicBindings<'_>,
        ordered: &[&DynamicQuad],
    ) -> Result<(), DynamicError> {
        let (stage, overlay) = match bindings.target {
            QuadTarget::Scene(stage) => (Some(stage), None),
            QuadTarget::Overlay(overlay) => (None, Some(overlay)),
        };
        let previous = overlay.as_ref().and_then(|overlay| overlay.previous);
        if let Some(previous) = previous {
            self.indices.clone_from(&previous.indices);
            self.overlay_uniforms.clone_from(&previous.overlay_uniforms);
        }
        if overlay.is_some() && self.overlay_uniforms.is_none() {
            self.overlay_uniforms = Some(OverlayUniforms::new(device, queue, bindings.placeholder));
        }
        let indices = self.quad_indices(device, queue);
        let bindings = QuadBindings {
            placeholder: bindings.placeholder,
            sampler: bindings.sampler,
            indices: &indices,
            geometry: self,
            views: vec![OnceCell::new(); self.textures.len() + self.external.len()],
            fallback_view: OnceCell::new(),
            overlay: overlay.as_ref(),
        };
        let draws: Vec<_> = ordered
            .chunk_by(|a, b| compatible(a, b))
            .enumerate()
            .map(|(index, group)| {
                let old = previous.and_then(|gpu| gpu.draws.get(index));
                QuadDraw::stage(device, queue, &bindings, group, old)
            })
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
        let distance_group = middle.distance.as_ref()?.group.clone();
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

    pub(crate) fn preflight_quads<'a>(
        device: &Device,
        quads: &'a [DynamicQuad],
        texture_count: usize,
        stream_count: usize,
    ) -> Result<Vec<&'a DynamicQuad>, DynamicError> {
        let count =
            u64::try_from(quads.len()).map_err(|_| DynamicError::DeviceLimit("quad count"))?;
        if count > u64::from(u32::MAX)
            || count.saturating_mul(crate::geometry::INSTANCE_STRIDE)
                > device.limits().max_buffer_size
        {
            return Err(DynamicError::DeviceLimit("instance buffer size"));
        }
        for (index, quad) in quads.iter().enumerate() {
            validate_quad(quad, index, texture_count)?;
            super::validation::validate_stream_quad(quad, index, stream_count)?;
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
        validate_back_buffer_order(&ordered)?;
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

    pub(crate) fn overlay_batches(
        &self,
    ) -> impl Iterator<Item = (Range<usize>, Option<UiBlur>)> + '_ {
        self.draws
            .chunk_by(|a, b| {
                matches!(
                    (a.back_buffer, b.back_buffer),
                    (None, None) | (Some(_), Some(UiDrawKind::BackBufferSlice))
                )
            })
            .scan(0, |start, batch| {
                let range = *start..*start + batch.len();
                *start = range.end;
                let filter = match batch[0].back_buffer {
                    None => None,
                    Some(UiDrawKind::BackBuffer(filter)) => Some(filter),
                    _ => unreachable!("validated back-buffer sequence"),
                };
                Some((range, filter))
            })
    }

    pub(crate) fn overlay_range(&self) -> Range<usize> {
        0..self.draws.len()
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
        range: Range<usize>,
        #[cfg(all(feature = "test-support", target_os = "linux"))] witness: Option<
            &PassWitness<'_>,
        >,
    ) -> (crate::draw::DrawCount, crate::draw::DrawCount) {
        let mut count = crate::draw::DrawCount::default();
        let mut tested = crate::draw::DrawCount::default();
        if range.is_empty() {
            return (count, tested);
        }
        pass.set_pipeline(pipeline);
        let index_buffer = self.indices.as_ref().expect("resident quads have indices");
        pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for draw in &self.draws[range] {
            let Some(depth_tested) = record_overlay_item(
                pass,
                draw,
                pipeline,
                viewport,
                depth_pipeline,
                #[cfg(all(feature = "test-support", target_os = "linux"))]
                witness,
            ) else {
                continue;
            };
            count.draw(u64::from(draw.instance_count));
            if depth_tested {
                tested.draw(u64::from(draw.instance_count));
            }
        }
        (count, tested)
    }
}

fn prepare_dynamic_texture<'a>(
    device: &Device,
    index: usize,
    texture: &'a SceneTexture,
) -> Result<crate::texture::PreparedTexture<'a>, DynamicError> {
    texture
        .validate()
        .map_err(|source| DynamicError::TextureDomain { index, source })?;
    let prepared =
        prepare_texture(texture).map_err(|source| DynamicError::Texture { index, source })?;
    super::validation::validate_texture(device, &prepared)?;
    Ok(prepared)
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

/// Clips the next draws to `clip`, a lower-left pixel rectangle, or to the whole target without
/// one. Returns the exact top-first rectangle applied, or `None` when it leaves nothing to draw.
fn set_scissor(
    pass: &mut RenderPass<'_>,
    clip: Option<[u32; 4]>,
    size: [u32; 2],
) -> Option<[u32; 4]> {
    let [x, y, width, height] = scissor_rect(clip, size)?;
    pass.set_scissor_rect(x, y, width, height);
    Some([x, y, width, height])
}

fn validate_back_buffer_order(quads: &[&DynamicQuad]) -> Result<(), DynamicError> {
    let mut capture = false;
    for (index, quad) in quads.iter().enumerate() {
        match quad.back_buffer {
            Some(UiDrawKind::BackBuffer(_)) => capture = true,
            Some(UiDrawKind::BackBufferSlice) if capture => (),
            None => capture = false,
            _ => {
                return Err(DynamicError::InvalidQuad {
                    index,
                    field: "back-buffer slice order",
                });
            }
        }
    }
    Ok(())
}

fn compatible(a: &DynamicQuad, b: &DynamicQuad) -> bool {
    a.back_buffer.is_none()
        && b.back_buffer.is_none()
        && a.depth_test == b.depth_test
        && a.clip_rect == b.clip_rect
        && a.texture == b.texture
        && a.corners == b.corners
        && a.triangle_uv == b.triangle_uv
        && a.corner_colors == b.corner_colors
        && a.distance_field == b.distance_field
        && a.rect.map(f32::to_bits) == b.rect.map(f32::to_bits)
        && a.uv_rect.map(f32::to_bits) == b.uv_rect.map(f32::to_bits)
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
mod evidence_tests {
    use super::quad_upload::project_vertex_uvs;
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
