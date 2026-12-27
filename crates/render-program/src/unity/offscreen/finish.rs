//! Turning planned steps into typed operations once the constants buffers exist: creating the
//! bind groups and the checked draws.

use rustc_hash::FxHashMap;

use worldrunner_render_post::contracts::{
    AccessMode, AllocationKey, BufferBinding, BufferBindingKind, BufferUse, BufferUseKind,
    CheckedBindings, CheckedDraw, ContractError, DrawGeometry, FullscreenVertices, RasterPass,
    SamplerBinding, TextureBinding, TypedOperation, TypedWork, VertexStream,
};

use crate::draw::VertexInput;
use crate::packet::{PipelineRequest, TargetSignature, VertexLayout, with_pipeline_descriptor};
use crate::primitive::Primitive;
use crate::program::GraphicsProgram;
use crate::runtime::ProgramRuntime;
use crate::state::{ColorState, RenderState};

use super::blit_steps::BlitStep;
use super::build_metrics::BuildMetrics;
use super::error::OffscreenError;
use super::finish_cache::{DrawKey, FinishCache, GroupKey, PipelineCacheKey, PipelineFingerprints};
use super::frame_draws::FrameDraws;
use super::plan::DrawPlan;
use super::resample::ResampleStep;
use super::steps::{BufferReads, CameraDraw, Step, push_buffer_use};
use super::tracker::Tracker;

/// The offscreen pipeline cache keeps a prototype for camera draws to rebind. Fullscreen passes
/// carry their checked bindings and geometry separately, so they retain just the GPU pipeline.
pub(super) enum CachedPipeline {
    Camera(Box<CheckedDraw>),
    Fullscreen(wgpu::RenderPipeline),
}

/// The state turning steps into operations needs, borrowed from the offscreen state.
pub(super) struct Finish<'a> {
    pub(super) metrics: Option<&'a BuildMetrics>,
    pub(super) runtime: &'a mut ProgramRuntime,
    pub(super) tracker: &'a mut Tracker,
    pub(super) pipelines: &'a mut FxHashMap<PipelineCacheKey, CachedPipeline>,
    pub(super) fingerprints: &'a mut PipelineFingerprints,
    pub(super) cache: &'a mut FinishCache,
    /// The constants buffers in the registry, one for each chunk of the frame's constants.
    pub(super) constants: Vec<AllocationKey>,
}

/// Reuse capacity within one operation list. Each set starts empty, including gaps.
#[derive(Default)]
struct BindingScratch {
    textures: Vec<TextureBinding>,
    samplers: Vec<SamplerBinding>,
    buffers: Vec<BufferBinding>,
    checked: Vec<CheckedBindings>,
    groups: Vec<wgpu::BindGroup>,
    group_key: GroupKey,
    reads: BufferReads,
}

impl Finish<'_> {
    pub(super) fn operations(
        &mut self,
        steps: Vec<Step>,
        frame: &FrameDraws,
        operations: &mut Vec<TypedOperation>,
    ) -> Result<(), OffscreenError> {
        let mut scratch = BindingScratch::default();
        for step in steps {
            operations.push(match step {
                Step::Ready(operation) => *operation,
                Step::Camera { id, pass, draws } => {
                    self.camera(id, *pass, frame, &frame.camera[draws], &mut scratch)?
                }
                Step::Blit(blit) => self.blit(blit, frame, &mut scratch)?,
                Step::Resample(resample) => self.resample(&resample, &mut scratch.group_key)?,
                Step::DepthCopy(copy) => self.depth_copy(*copy, &mut scratch.group_key)?,
                Step::Replay(replayed) => replayed.into_operation(),
            });
        }
        Ok(())
    }

    fn camera(
        &mut self,
        id: worldrunner_render_post::contracts::RasterId,
        pass: RasterPass,
        frame: &FrameDraws,
        draws: &[CameraDraw],
        scratch: &mut BindingScratch,
    ) -> Result<TypedOperation, OffscreenError> {
        let mut reads = std::mem::take(&mut scratch.reads);
        let mut checked = Vec::with_capacity(draws.len());
        for draw in draws {
            let plan = frame.plan(draw.plan);
            self.bind(frame, plan, scratch, |usage| reads.add(&usage))?;
            checked.push(self.checked_draw(
                draw,
                plan,
                &mut scratch.checked,
                &mut scratch.groups,
            )?);
            for usage in draw
                .geometry
                .vertices
                .uses
                .iter()
                .chain(&draw.geometry.index_use)
            {
                reads.add(usage);
            }
            if let Some(view) = &draw.indirect {
                reads.add(&BufferUse::read(view.clone(), BufferUseKind::Indirect));
            }
        }
        let mut operation = TypedOperation::new(
            id,
            TypedWork::Draws {
                pass,
                draws: checked.into(),
            },
        );
        operation.buffers = reads.finish(self.tracker)?.into();
        scratch.reads = reads;
        operation.recording = self.cache.recording(id);
        Ok(operation)
    }

    /// Emit binding reads in descriptor-set order. Cameras merge spans across draws, while
    /// material blits keep each binding range in the packet.
    fn bind(
        &mut self,
        frame: &FrameDraws,
        plan: &DrawPlan,
        scratch: &mut BindingScratch,
        mut record: impl FnMut(BufferUse),
    ) -> Result<(), OffscreenError> {
        let slots = plan.entry.program.layout().slots();
        let sets = slots.iter().map(|slot| slot.set + 1).max().unwrap_or(0);
        scratch.checked.clear();
        scratch.checked.reserve_exact(sets as usize);
        for set in 0..sets {
            scratch.textures.clear();
            scratch.samplers.clear();
            scratch.buffers.clear();
            scratch.textures.extend(
                frame.textures[plan.bindings.textures.clone()]
                    .iter()
                    .map(|&id| frame.sampled.binding(id))
                    .filter(|(s, _)| *s == set)
                    .map(|(_, binding)| binding.clone()),
            );
            scratch.samplers.extend(
                frame.samplers[plan.bindings.samplers.clone()]
                    .iter()
                    .filter(|(s, _)| *s == set)
                    .map(|(_, binding)| binding.clone()),
            );
            self.append_buffer_bindings(frame, plan, set, &mut scratch.buffers)?;
            for entry in &scratch.buffers {
                let kind = match entry.kind {
                    BufferBindingKind::Uniform => BufferUseKind::Uniform,
                    BufferBindingKind::Storage(_) => BufferUseKind::Storage,
                };
                record(BufferUse::read(entry.view.clone(), kind));
            }
            scratch.checked.push(self.checked_group(
                &scratch.textures,
                &scratch.buffers,
                &scratch.samplers,
                &mut scratch.group_key,
            )?);
        }
        Ok(())
    }

    fn append_buffer_bindings(
        &self,
        frame: &FrameDraws,
        plan: &DrawPlan,
        set: u32,
        bindings: &mut Vec<BufferBinding>,
    ) -> Result<(), OffscreenError> {
        for constant in frame.pending[plan.bindings.pending.clone()]
            .iter()
            .filter(|c| c.set == set)
        {
            let key = *self
                .constants
                .get(constant.chunk)
                .ok_or(ContractError::Pipeline)?;
            let view = self.tracker.buffer_view(
                key,
                constant.offset..constant.offset + constant.len,
                1,
            )?;
            bindings.push(BufferBinding {
                binding: constant.binding,
                visibility: constant.visibility,
                view,
                kind: BufferBindingKind::Uniform,
                dynamic_offset: None,
            });
        }
        for storage in frame.storage[plan.bindings.storage.clone()]
            .iter()
            .filter(|s| s.set == set)
        {
            bindings.push(BufferBinding {
                binding: storage.binding,
                visibility: storage.visibility,
                view: storage.view.clone(),
                kind: BufferBindingKind::Storage(AccessMode::Read),
                dynamic_offset: None,
            });
        }
        Ok(())
    }

    pub(super) fn checked_group(
        &mut self,
        textures: &[TextureBinding],
        buffers: &[BufferBinding],
        samplers: &[SamplerBinding],
        group_key: &mut GroupKey,
    ) -> Result<CheckedBindings, OffscreenError> {
        group_key.refill(self.tracker, textures, buffers, samplers);
        if let Some(group) = self.cache.groups().get(group_key) {
            self.runtime.counters.offscreen_group_hit();
            return Ok(group);
        }
        let device = self.runtime.device();
        let registry = &self.tracker.registry;
        let group = self.runtime.guarded(|| {
            CheckedBindings::build_with_resources(device, registry, textures, buffers, samplers)
        })??;
        self.runtime.counters.bind_group_built();

        group_key.shrink_to_fit();
        self.cache
            .groups()
            .insert(std::mem::take(group_key), &group);
        Ok(group)
    }

    /// A draw of the camera's program: a rebinding of the pipeline an earlier draw made when its
    /// layouts agree, else a new pipeline.
    ///
    /// The pipeline key is a fingerprint of the request's immutable inputs and the ordered layout
    /// entries of its groups, kept across frames: a request whose inputs are unchanged finds its
    /// key by verified equality instead of hashing the descriptors again. The fingerprint covers
    /// the program's identity, the whole state, the target signature, the effective colors, the
    /// vertex layouts and the primitive; the dynamic viewport, scissor, stencil reference and the
    /// resources stay checked live.
    ///
    /// The draw's stencil reference is its own: pipelines are keyed without it, and the draw sets
    /// it on the pass before it draws, so draws of one pipeline may each write another value.
    fn checked_draw(
        &mut self,
        draw: &CameraDraw,
        plan: &DrawPlan,
        bindings: &mut Vec<CheckedBindings>,
        group_handles: &mut Vec<wgpu::BindGroup>,
    ) -> Result<CheckedDraw, OffscreenError> {
        let program = &plan.entry.program;
        let (state, reference) = camera_state(draw, &plan.state);
        let layouts = vertex_layouts(&draw.geometry.vertices.inputs);
        let colors = draw_colors(draw.signature, &state, &plan.entry.color_outputs)?;
        let request = PipelineRequest {
            program,
            state: &state,
            layouts: &layouts,
            signature: draw.signature,
            colors: &colors,
            // Only a procedural draw names a topology other than a list, and it reads no indices.
            primitive: Primitive::new(draw.topology, None),
        };
        request.check_color_outputs()?;
        // The fingerprint stands for the request's immutable inputs and the ordered layout
        // entries of the groups: equal inputs find it without hashing again.
        let fingerprint = self
            .fingerprints
            .key_of("offscreen camera", &request, bindings);
        #[cfg(feature = "test-support")]
        if let Some(metrics) = self.metrics {
            metrics
                .pipeline_key_hashes
                .set(metrics.pipeline_key_hashes.get() + usize::from(fingerprint.hashed));
            metrics
                .pipeline_shapes_built
                .set(metrics.pipeline_shapes_built.get() + usize::from(fingerprint.shaped));
        }
        // A miss keeps both vectors in the cache. On a hit we can refill them for the next draw.
        group_handles.clear();
        group_handles.reserve_exact(bindings.len());
        group_handles.extend(bindings.iter().map(|group| group.group().clone()));
        let key = DrawKey {
            pipeline: fingerprint.key,
            groups: std::mem::take(group_handles),
            geometry: draw.geometry.clone(),
            instances: draw.instances.clone(),
            indirect: draw.indirect.clone(),
        };
        let checked = self.cached_draw(key, &request, &fingerprint, bindings, group_handles)?;
        // Dynamic commands always reflect the current draw.
        let checked = match reference {
            Some(reference) => checked.with_stencil_reference(reference),
            None => checked,
        };
        let checked = match draw.raster.viewport {
            Some(rect) => checked.with_viewport(rect),
            None => checked,
        };
        Ok(match draw.raster.scissor {
            Some(rect) => checked.with_scissor(rect),
            None => checked,
        })
    }

    fn cached_draw(
        &mut self,
        key: DrawKey,
        request: &PipelineRequest<'_>,
        fingerprint: &super::finish_cache::PipelineFingerprint,
        bindings: &mut Vec<CheckedBindings>,
        group_handles: &mut Vec<wgpu::BindGroup>,
    ) -> Result<CheckedDraw, OffscreenError> {
        if let Some(checked) = self.cache.draws().get(&key) {
            *group_handles = key.groups;
            self.runtime.counters.offscreen_draw_hit();
            return Ok(checked);
        }
        let geometry = key
            .geometry
            .with_indirect(key.instances.clone(), key.indirect.clone());
        #[cfg(feature = "test-support")]
        if let Some(metrics) = self.metrics {
            metrics
                .draw_geometry_clones
                .set(metrics.draw_geometry_clones.get() + 1);
        }
        let checked =
            self.pipeline_draw(request, fingerprint, &geometry, std::mem::take(bindings))?;
        self.runtime.counters.draw_prepared();
        self.cache.draws().insert(key, &checked);
        Ok(checked)
    }

    /// Reuses a prototype for this request and its exact checked bind-group layouts.
    fn pipeline_draw(
        &mut self,
        request: &PipelineRequest<'_>,
        fingerprint: &super::finish_cache::PipelineFingerprint,
        geometry: &DrawGeometry,
        bindings: Vec<CheckedBindings>,
    ) -> Result<CheckedDraw, OffscreenError> {
        let program = request.program;
        if let Some(CachedPipeline::Camera(prototype)) = self.pipelines.get(&fingerprint.key) {
            let rebound = prototype.rebind(bindings, geometry.clone())?;
            if let Some(metrics) = self.metrics {
                metrics
                    .pipeline_prototype_hits
                    .set(metrics.pipeline_prototype_hits.get() + 1);
            }
            self.runtime.counters.pipeline_hit();
            return Ok(rebound);
        }
        if let Some(metrics) = self.metrics {
            metrics
                .pipeline_prototype_misses
                .set(metrics.pipeline_prototype_misses.get() + 1);
        }
        let modules = self.runtime.program_modules(program)?;
        let device = self.runtime.device().clone();
        let started = self
            .runtime
            .counters
            .profiling_pipeline_cache()
            .then(std::time::Instant::now);
        let created =
            with_pipeline_descriptor(request, &modules, &program.gpu.pipeline, |descriptor| {
                self.runtime.guarded(|| {
                    CheckedDraw::with_geometry(&device, descriptor, bindings, geometry.clone())
                })
            })??;
        if let Some(started) = started {
            self.runtime.counters.pipeline_built(started.elapsed());
        }
        self.pipelines.insert(
            fingerprint.key,
            CachedPipeline::Camera(Box::new(created.clone())),
        );
        Ok(created)
    }

    /// The pipeline of a blit, whose layout is made of the bind groups the blit binds.
    fn blit_pipeline(
        &mut self,
        blit: &BlitStep,
        plan: &DrawPlan,
        bindings: &[CheckedBindings],
    ) -> Result<wgpu::RenderPipeline, OffscreenError> {
        let color = blit.colors[0]
            .as_ref()
            .map_or(wgpu::TextureFormat::Rgba8Unorm, |c| c.view.format());
        let state = plan.state.neutral(wgpu::FrontFace::Ccw);
        self.fullscreen_pipeline(
            &plan.entry.program,
            (&state, TargetSignature::new(&[color], None, 1)?),
            &blit.geometry.vertices.inputs,
            bindings,
        )
    }

    /// The pipeline for the attached targets, with a layout made of the bind groups it binds.
    pub(super) fn fullscreen_pipeline(
        &mut self,
        program: &GraphicsProgram,
        (state, signature): (&RenderState, TargetSignature),
        vertex_inputs: &[VertexInput],
        bindings: &[CheckedBindings],
    ) -> Result<wgpu::RenderPipeline, OffscreenError> {
        let layouts = vertex_layouts(vertex_inputs);
        let colors = colors_of(signature, state)?;
        let request = PipelineRequest {
            program,
            state,
            layouts: &layouts,
            signature,
            colors: &colors,
            primitive: Primitive::TRIANGLE_LIST,
        };
        request.check_color_outputs()?;
        let fingerprint = self
            .fingerprints
            .key_of("offscreen fullscreen", &request, bindings);
        #[cfg(feature = "test-support")]
        if let Some(metrics) = self.metrics {
            metrics
                .pipeline_key_hashes
                .set(metrics.pipeline_key_hashes.get() + usize::from(fingerprint.hashed));
            metrics
                .pipeline_shapes_built
                .set(metrics.pipeline_shapes_built.get() + usize::from(fingerprint.shaped));
        }
        let key = fingerprint.key;
        if let Some(CachedPipeline::Fullscreen(pipeline)) = self.pipelines.get(&key) {
            self.runtime.counters.pipeline_hit();
            return Ok(pipeline.clone());
        }
        let modules = self.runtime.program_modules(program)?;
        let device = self.runtime.device();
        let started = std::time::Instant::now();
        let pipeline = self.runtime.guarded(|| {
            let layouts: Vec<_> = bindings.iter().map(|group| Some(group.layout())).collect();
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                bind_group_layouts: &layouts,
                ..Default::default()
            });
            with_pipeline_descriptor(&request, &modules, &layout, |descriptor| {
                device.create_render_pipeline(descriptor)
            })
        })?;
        self.runtime.counters.pipeline_built(started.elapsed());
        self.pipelines
            .insert(key, CachedPipeline::Fullscreen(pipeline.clone()));
        Ok(pipeline)
    }

    /// The draw of a resample: the source bound as a texture and a sampler, three vertices from
    /// the shader and no buffers.
    fn resample(
        &mut self,
        step: &ResampleStep,
        group_key: &mut GroupKey,
    ) -> Result<TypedOperation, OffscreenError> {
        let bindings = vec![self.checked_group(
            std::slice::from_ref(&step.texture),
            &[],
            std::slice::from_ref(&step.sampler),
            group_key,
        )?];
        let state = RenderState::fullscreen();
        let color = step.color.view.format();
        let signature = TargetSignature::new(&[color], None, 1)?;
        let pipeline =
            self.fullscreen_pipeline(&step.program, (&state, signature), &[], &bindings)?;
        let pass = RasterPass {
            id: step.id,
            colors: vec![Some(step.color.clone())],
            depth: None,
            uses: step.uses.clone().into(),
            bindings,
        };
        Ok(TypedOperation::new(
            step.id,
            TypedWork::Fullscreen {
                pass,
                pipeline,
                vertices: None,
            },
        ))
    }

    fn blit(
        &mut self,
        blit: BlitStep,
        frame: &FrameDraws,
        scratch: &mut BindingScratch,
    ) -> Result<TypedOperation, OffscreenError> {
        let plan = frame.plan(blit.plan);
        let mut buffers = Vec::new();
        self.bind(frame, plan, scratch, |usage| buffers.push(usage))?;
        let bindings = std::mem::take(&mut scratch.checked);
        let pipeline = self.blit_pipeline(&blit, plan, &bindings)?;
        let vertices = &blit.geometry.vertices;
        let streams = vertices
            .views
            .iter()
            .zip(vertices.inputs.iter())
            .map(|(view, input)| VertexStream {
                view: view.clone(),
                stride: input.stride,
                extent: input.attributes[0].format.size(),
            })
            .collect();
        for usage in &vertices.uses {
            push_buffer_use(&mut buffers, usage.clone());
        }
        let pass = RasterPass {
            id: blit.id,
            colors: blit.colors,
            depth: None,
            uses: frame
                .sampled_uses(blit.plan)
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            bindings,
        };
        let mut operation = TypedOperation::new(
            blit.id,
            TypedWork::Fullscreen {
                pass,
                pipeline,
                vertices: Some(FullscreenVertices {
                    streams,
                    count: blit.geometry.draw.elements.end,
                }),
            },
        );
        operation.buffers = buffers.into();
        Ok(operation)
    }
}

fn camera_state(
    draw: &CameraDraw,
    state: &crate::unity::state::RenderState,
) -> (RenderState, Option<u32>) {
    let mut state = state.neutral_with_stencil(draw.front_face, draw.signature.has_stencil());
    if draw.raster.coverage_alpha {
        coverage_alpha(&mut state);
    }
    if draw.topology.is_triangles() {
        // A depth bias is drawn for triangles only, and the pass's own state has none.
        if let Some(depth) = state.depth.as_mut() {
            depth.bias = draw.raster.bias;
        }
    }
    let reference = state.stencil.as_ref().map(|stencil| stencil.reference);
    if let Some(stencil) = state.stencil.as_mut() {
        stencil.reference = 0;
    }
    (state, reference)
}

/// How the pipeline reads each vertex buffer of a draw.
fn vertex_layouts(inputs: &[VertexInput]) -> Vec<VertexLayout<'_>> {
    inputs
        .iter()
        .map(|input| VertexLayout {
            stride: input.stride,
            step: input.step,
            attributes: &input.attributes,
        })
        .collect()
}

/// The colour state of each colour attachment of `signature`: one for a colour pass, none for a
/// depth-only pass. The state may name stencil, which the pipeline checks against the pass.
fn colors_of(
    signature: TargetSignature,
    state: &RenderState,
) -> Result<Vec<ColorState>, OffscreenError> {
    if signature.color().is_none() {
        return Ok(Vec::new());
    }
    Ok(state.check_targets(1, signature.samples())?)
}

/// The colour state of each colour attachment of a draw whose fragment stage writes the colour
/// locations `outputs`: the pass's state for an attachment the stage writes, and an empty write
/// mask for one it does not. wgpu builds a pipeline whose written target has no fragment output at
/// its location and the attachment then gets undefined values, while an empty mask leaves it as it
/// was, which is what Unity does with a render target a shader has no output for. An output with
/// no attachment is dropped by wgpu. `PipelineRequest::check_color_outputs` holds the result to
/// that rule. The state may name stencil, which the pipeline checks against the pass.
fn draw_colors(
    signature: TargetSignature,
    state: &RenderState,
    outputs: &[u32],
) -> Result<Vec<ColorState>, OffscreenError> {
    let Some(written) = colors_of(signature, state)?.first().copied() else {
        return Ok(Vec::new());
    };
    let unwritten = ColorState {
        blend: None,
        write_mask: wgpu::ColorWrites::empty(),
    };
    Ok((0..)
        .zip(signature.colors())
        .map(|(location, _)| {
            if outputs.contains(&location) {
                written
            } else {
                unwritten
            }
        })
        .collect())
}

/// Adds coverage to RGB-only passes and fixes the shared source-alpha blend's squared alpha.
/// Explicit separate alpha blends still apply when the pass writes alpha.
fn coverage_alpha(state: &mut RenderState) {
    let over = wgpu::BlendState::ALPHA_BLENDING;
    for color in state.colors.iter_mut().flatten() {
        let mut blend = color.blend.unwrap_or(wgpu::BlendState {
            color: wgpu::BlendComponent::REPLACE,
            alpha: wgpu::BlendComponent::REPLACE,
        });
        if color.write_mask.is_empty() {
            continue;
        }
        let rgb_only = !color.write_mask.contains(wgpu::ColorWrites::ALPHA);
        let shared_alpha_blend = blend.color == over.color && blend.alpha == over.color;
        if rgb_only || shared_alpha_blend {
            color.write_mask |= wgpu::ColorWrites::ALPHA;
            blend.alpha = over.alpha;
            color.blend = Some(blend);
        }
    }
}
