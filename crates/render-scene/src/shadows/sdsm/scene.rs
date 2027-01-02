//! Stock geometry uses the shared metadata shaders before depth-driven fitting.
use super::{
    AdoptedFit, AdoptionPolicy, CaptureInput, DepthFitting, DepthRange, FittedFrame, HostFrame,
    PendingReduction, ReductionSources, SdsmError, SdsmSettings,
};
use crate::{
    compositor::ColorDepth,
    device::GpuContext,
    frame::{FrameUniform, metadata::FrameProduct},
    shadows::{CascadeFitting, ShadowError, ShadowedScene, frame::FitInput},
    view::SceneView,
};
use worldrunner_render_gpu::submission::capture::CaptureWrites;
use worldrunner_render_post::AttachmentView;

#[derive(Debug)]
pub(crate) struct SceneDepthFitting {
    settings: SdsmSettings,
    metadata: Option<crate::scene_metadata::SceneMetadata>,
    /// Keeps the reducer's bound inputs counted after `metadata` is replaced, until a rebind.
    bound_charge: Option<worldrunner_render_gpu::census::CensusEntry>,
    fitting: Option<DepthFitting>,
    pending: Vec<PendingReduction>,
    current: Option<AdoptedFit>,
    opaque_current: Option<AdoptedFit>,
    pub next_frame: u64,
    last_time: Option<std::time::Duration>,
}
impl ShadowedScene {
    /// Discards camera-dependent depth evidence and scene history after a camera cut.
    /// Frame identities remain monotonic; the next view gathers new fitting evidence.
    /// The host resets its own renderer's temporal history.
    pub fn reset_camera_history(&mut self) {
        self.gpu.reset_velocity_history();
        self.refresh.write().invalidate();
        if let Some(state) = &mut self.depth_fitting {
            state.reset_history();
        }
    }

    pub fn set_scene_depth_fitting(
        &mut self,
        context: &GpuContext,
        settings: Option<&worldrunner_render_plan::SceneDepthFitting>,
    ) -> Result<(), ShadowError> {
        let settings = authored_fitting(settings)?;
        if settings != self.depth_fitting_settings() {
            self.set_depth_fitting(context, settings)?;
        }
        Ok(())
    }

    /// Commits effects and depth fitting only after the host replaces its scheduler.
    /// The callback runs once, after resident checks and before any resident change.
    pub fn reconfigure_effects<E: From<ShadowError>>(
        &mut self,
        effects: &worldrunner_render_plan::SceneEffects,
        replace_scheduler: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        self.validate_effects_update(effects)?;
        let settings = authored_fitting(effects.depth_fitting())?;
        let change = (settings != self.depth_fitting_settings())
            .then(|| settings.map(SceneDepthFitting::new).transpose())
            .transpose()
            .map_err(ShadowError::from)?;
        replace_scheduler()?;
        self.install_effects(effects);
        if let Some(next) = change {
            self.depth_fitting = next;
        }
        Ok(())
    }

    /// Opt in to stock metadata-driven shadows. None keeps the original pass plan.
    pub fn set_depth_fitting(
        &mut self,
        _context: &GpuContext,
        settings: Option<SdsmSettings>,
    ) -> Result<(), ShadowError> {
        self.depth_fitting = settings.map(SceneDepthFitting::new).transpose()?;
        Ok(())
    }

    pub fn last_depth_fit(&self) -> Option<AdoptedFit> {
        self.depth_fitting.as_ref().and_then(|state| state.current)
    }

    pub fn depth_fitting_settings(&self) -> Option<SdsmSettings> {
        self.depth_fitting.as_ref().map(|state| state.settings)
    }

    /// Fits with a host's retained stock frame profile, including HDR and screen effects,
    /// replaying requested opaque terms in the fitted frame's drawing transaction.
    /// Same-frame capture submits only metadata and reduction before refitting.
    /// Interactive mode polls completed evidence without waiting for the GPU.
    pub fn render_depth_fitted_host(
        &mut self,
        context: &GpuContext,
        view: &SceneView,
        attachments: ColorDepth<'_>,
        frame: HostFrame<'_>,
        scheduler: &mut crate::compositor::FrameRenderer,
    ) -> Result<FittedFrame, ShadowError> {
        scheduler.validate_scene_mesh_alpha(&self.gpu)?;
        scheduler.check_fitted_route(
            &self.gpu,
            attachments.color.size(),
            attachments.samples(self.pipelines.samples),
        )?;
        check_retained_depth_fallback(
            self.gpu.uses_frame_depth(),
            self.depth_fitting
                .as_ref()
                .and_then(|state| state.metadata.as_ref()),
            attachments.color.size(),
        )?;
        let mut state = self
            .depth_fitting
            .take()
            .ok_or(ShadowError::UnsupportedFeature("depth fitting is disabled"))?;
        let policy = state.settings.policy;
        if frame.same_frame_capture {
            state.settings.policy = AdoptionPolicy::SameFrameCapture;
        }
        let work = FrameWork {
            source_frame: frame.source_frame.unwrap_or(state.next_frame),
            terms: frame.terms,
            scheduler: &mut *scheduler,
        };
        let result = self.render_sdsm(context, view, attachments, work, &mut state);
        scheduler.clear_capture_resources();
        self.gpu.clear_capture_pages();
        state.settings.policy = policy;
        self.depth_fitting = Some(state);
        result
    }

    fn select_route_metadata(
        &mut self,
        context: &GpuContext,
        attachments: ColorDepth<'_>,
        source_frame: u64,
        state: &mut SceneDepthFitting,
        scheduler: &mut crate::compositor::FrameRenderer,
    ) -> Result<crate::scene_metadata::SceneMetadata, ShadowError> {
        let shared = self.gpu.uses_frame_depth();
        if shared {
            scheduler.check_fitted_route(
                &self.gpu,
                attachments.color.size(),
                attachments.samples(self.pipelines.samples),
            )?;
        } else {
            self.prepare_sdsm_producers(
                context,
                attachments.depth,
                source_frame,
                state,
                scheduler,
            )?;
            self.gpu
                .prepare_route_targets(context.device(), attachments.color.size())?;
        }
        let selected = state.select_metadata(context, scheduler, attachments.color.size())?;
        if shared {
            let checked = crate::draw::GbufferFrame::from_metadata(selected.size, &selected)?;
            self.gpu
                .prepare_shared_route_targets(context.device(), &checked)?;
            let source = worldrunner_render_post::AttachmentView::new(
                selected.depth_resource(),
                &selected.depth,
            )?;
            scheduler.route_depth_resource(attachments.depth, Some(&source))?;
            self.prepare_sdsm_producers(
                context,
                attachments.depth,
                source_frame,
                state,
                scheduler,
            )?;
            // The producers install the receiver targets that the prefix and the suffix both list.
            return state.select_metadata(context, scheduler, attachments.color.size());
        }
        Ok(selected)
    }

    fn render_sdsm(
        &mut self,
        context: &GpuContext,
        view: &SceneView,
        attachments: ColorDepth<'_>,
        work: FrameWork<'_>,
        state: &mut SceneDepthFitting,
    ) -> Result<FittedFrame, ShadowError> {
        let FrameWork {
            source_frame,
            terms,
            scheduler,
        } = work;
        let selected =
            self.select_route_metadata(context, attachments, source_frame, state, scheduler)?;
        let metadata = state.bind(context, selected)?;
        let frame = scheduler.prepare_uniform(FrameUniform::new(view, Some(&self.effects))?)?;
        let clip = view.clip_distances_meters();
        let blend_depth = blend_depth(&self.gpu, state, &frame, clip)?;
        let input = RenderInput {
            context,
            view,
            attachments,
            source_frame,
            frame,
            metadata,
            blend_depth,
            terms,
        };
        let mut fitting = state.fitting.take().expect("fitting installed");
        fitting.set_timing(scheduler.timing_state());
        let result = match state.settings.policy {
            AdoptionPolicy::SameFrameCapture => {
                let result = self.render_capture(&input, state, &fitting, scheduler);
                fitting.invalidate_pending();
                state.pending.clear();
                result
            }
            AdoptionPolicy::Interactive { .. } | AdoptionPolicy::QuantizedPerBound { .. } => {
                self.render_interactive(&input, state, &mut fitting, scheduler)
            }
        };
        if result.is_err() {
            fitting.invalidate();
            state.pending.clear();
            state.current = None;
            state.opaque_current = None;
        }
        state.fitting = Some(fitting);
        if let Ok(rendered) = &result {
            state.current = rendered.fit;
            state.next_frame = source_frame
                .checked_add(1)
                .ok_or(SdsmError::FrameIdentity)?;
        }
        result
    }

    fn prepare_sdsm_producers(
        &mut self,
        context: &GpuContext,
        depth: &AttachmentView,
        source_frame: u64,
        state: &mut SceneDepthFitting,
        scheduler: &mut crate::compositor::FrameRenderer,
    ) -> Result<(), ShadowError> {
        if source_frame < state.next_frame {
            return Err(SdsmError::FrameIdentity.into());
        }
        let requested = u32::try_from(self.effects.shadows().extents_millimeters().len())
            .expect("four cascades");
        if requested != self.map.depth.layers() {
            return Err(SdsmError::CascadeLayers {
                allocated: self.map.depth.layers(),
                requested,
            }
            .into());
        }
        state.select_time(scheduler.selected_time);
        scheduler.prepare_receiver_gradients(
            context.device(),
            &self.gpu,
            self.settings.normal_bias_meters,
        )?;
        scheduler.prepare_scene_inputs(context.device(), &self.gpu)?;
        let depth = scheduler.forward_depth(&self.gpu, depth);
        let selected = scheduler.receiver_pipelines(&self.pipelines, depth);
        let velocity = selected.writes_velocity();
        self.gpu.track_previous_transforms(velocity);
        Ok(())
    }

    fn capture_contract(
        &mut self,
        input: &RenderInput<'_>,
        capture: &mut crate::compositor::SceneCapture<'_>,
        key: worldrunner_render_gpu::submission::capture::WriteKey,
    ) -> Result<CaptureWrites, ShadowError> {
        let captured_keys = capture.keys().to_vec();
        let scheduler = capture.renderer();
        let scene_keys = self.gpu.capture_write_keys(input.context.device())?;
        let mut prefix = Self::capture_prefix_keys(scheduler, scene_keys.clone())?;
        let mut suffix = scene_keys;
        suffix.push(self.gpu.instance_history_key());
        suffix.push(crate::compositor::publication::key(&self.refresh));
        suffix.extend(scheduler.capture_write_keys());
        suffix.extend(captured_keys);
        suffix.extend(scheduler.capture_contour_keys(
            input.context.device(),
            &self.gpu,
            input.attachments.depth,
        )?);
        let celestial = self
            .gpu
            .capture_celestial_textures(input.context.device(), input.attachments.color.size())?;
        suffix.extend(scheduler.capture_texture_keys(&celestial.iter().collect::<Vec<_>>())?);
        suffix.extend(scheduler.capture_texture_keys(&[
            input.attachments.color.texture(),
            input.attachments.depth.texture(),
            self.map.depth.texture(),
        ])?);
        let gbuffer = self.gpu.gbuffer_textures();
        if !gbuffer.is_empty() {
            let keys = scheduler.capture_texture_keys(&gbuffer.iter().collect::<Vec<_>>())?;
            partition_route_keys(self.gpu.uses_frame_depth(), keys, &mut prefix, &mut suffix);
            if self.gpu.uses_frame_depth() {
                suffix.extend(scheduler.capture_borrowed_route_keys()?);
            }
        }
        for term in input.terms {
            suffix.extend(scheduler.capture_texture_keys(&term.textures())?);
        }
        let metadata = Self::capture_metadata_keys(input, scheduler)?;
        let scene_depth = scheduler.capture_texture_keys(&[input.attachments.depth.texture()])?[0];
        Ok(capture_writes(prefix, suffix, metadata, scene_depth, key).map_err(SdsmError::from)?)
    }

    fn capture_prefix_keys(
        scheduler: &mut crate::compositor::FrameRenderer,
        keys: Vec<worldrunner_render_gpu::submission::capture::WriteKey>,
    ) -> Result<Vec<worldrunner_render_gpu::submission::capture::WriteKey>, ShadowError> {
        let mut prefix = keys;
        prefix.extend(scheduler.capture_prefix_game_keys()?);
        Ok(prefix)
    }

    fn capture_metadata_keys(
        input: &RenderInput<'_>,
        scheduler: &mut crate::compositor::FrameRenderer,
    ) -> Result<Vec<worldrunner_render_gpu::submission::capture::WriteKey>, ShadowError> {
        // With reflections installed the prefix prepass also writes the reflection material.
        let material = scheduler
            .ssr
            .as_ref()
            .map(|ssr| ssr.material_target().clone());
        let mut written = vec![
            &input.metadata.normals,
            &input.metadata.depth,
            input.metadata.passes.depth_levels()[0],
        ];
        written.extend(material.as_ref());
        if let Some(receiver) = &input.metadata.receiver {
            written.extend(receiver.textures.iter());
        }
        Ok(scheduler.capture_texture_keys(&written)?)
    }

    fn encode_fitted_prefix(
        &mut self,
        input: &RenderInput<'_>,
        scheduler: &mut crate::compositor::FrameRenderer,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), ShadowError> {
        scheduler
            .begin_timing(input.source_frame)
            .map_err(worldrunner_render_post::FrameError::from)?;
        scheduler.encode_depth_prefix(
            input.context.device(),
            encoder,
            crate::compositor::PrefixScene {
                gpu: &mut self.gpu,
                pipelines: &self.pipelines,
            },
            &input.frame,
            &input.metadata,
        )?;
        Ok(())
    }

    fn capture_setup<'a>(
        &mut self,
        input: &RenderInput<'_>,
        fitting: &DepthFitting,
        scheduler: &'a mut crate::compositor::FrameRenderer,
    ) -> Result<
        (
            crate::compositor::SceneCapture<'a>,
            CaptureWrites,
            worldrunner_render_gpu::submission::capture::WriteKey,
        ),
        ShadowError,
    > {
        self.request_shadow_capture();
        drain_capture(input.context)?;
        let key = fitting.reducer().write_key();
        scheduler.prepare_scene_inputs(input.context.device(), &self.gpu)?;
        let mut capture = scheduler.scene_capture(input.context.device(), &self.gpu, &[])?;
        let contract = self.capture_contract(input, &mut capture, key)?;
        Ok((capture, contract, key))
    }

    fn render_capture(
        &mut self,
        input: &RenderInput<'_>,
        state: &mut SceneDepthFitting,
        fitting: &DepthFitting,
        scheduler: &mut crate::compositor::FrameRenderer,
    ) -> Result<FittedFrame, ShadowError> {
        let context = input.context;
        let (mut capture, contract, key) = self.capture_setup(input, fitting, scheduler)?;
        let prefix = fitting
            .reducer()
            .begin_capture(
                context,
                contract,
                key,
                CaptureInput {
                    frame: *input.view,
                    source_frame: input.source_frame,
                    clip_meters: input.view.resolved_view().clip_distances_meters(),
                    range: state.settings.range,
                },
                fitting.ticket(input.source_frame),
                |encoder, _, _| {
                    self.encode_fitted_prefix(input, capture.renderer(), encoder)?;
                    Ok::<_, ShadowError>(())
                },
            )
            .map_err(capture_error)?;
        let continuation = prefix.submit().map_err(capture_error)?;
        let scene = continuation.continuation.prefix_submission().clone();
        let mut adopted = None;
        let mut opaque = None;
        let suffix = continuation
            .resume(context.device(), |encoder, _, frozen, mut fit| {
                opaque = Some(fit);
                fit.depth = receiver_union(fit.depth, input.blend_depth);
                let scheduler = capture.renderer();
                let fitted = FitInput {
                    scheduler,
                    fitting: Some(CascadeFitting {
                        range: fit.depth,
                        fit: state.settings.range,
                    }),
                };
                self.encode_fitted(context, frozen, input.attachments, encoder, fitted)?;
                self.encode_term_captures(context.device(), encoder, input.terms, scheduler)?;
                adopted = Some(fit);
                Ok::<_, ShadowError>(())
            })
            .map_err(capture_error)?;
        suffix
            .submit()
            .map_err(capture_error)?
            .finish(context.device(), |_, _| Ok::<_, ShadowError>(()))
            .map_err(capture_error)?;
        Ok(finish_capture(state, opaque, adopted, scene))
    }

    fn render_interactive(
        &mut self,
        input: &RenderInput<'_>,
        state: &mut SceneDepthFitting,
        fitting: &mut DepthFitting,
        scheduler: &mut crate::compositor::FrameRenderer,
    ) -> Result<FittedFrame, ShadowError> {
        let context = input.context;
        let mut index = 0;
        while index < state.pending.len() {
            if let Some(depth) = state.pending[index].poll(context.device())? {
                let pending = state.pending.remove(index);
                fitting.complete(&pending.ticket, Ok(depth))?;
            } else {
                index += 1;
            }
        }
        let clip = input.view.resolved_view().clip_distances_meters();
        let adopted = if let Some(time) = state.last_time {
            fitting.adopt_at(input.source_frame, clip, time)?
        } else {
            fitting.adopt(input.source_frame, clip)?
        };
        state.opaque_current = adopted.or(state.opaque_current);
        // Keep declared cascades until opaque evidence is available. An adopted empty
        // result still lets the visible blended receivers supply the range.
        let current = state.opaque_current.map(|mut fit| {
            fit.depth = receiver_union(fit.depth, input.blend_depth);
            fit
        });
        let mut pending = None;
        let prepared = context
            .submission()
            .prepare(context.device(), |encoder, _| {
                self.encode_fitted_prefix(input, scheduler, encoder)?;
                pending = Some(fitting.encode(
                    context.device(),
                    encoder,
                    input.source_frame,
                    fitting.reducer().write_key(),
                )?);
                let fitting = FitInput {
                    scheduler: &mut *scheduler,
                    fitting: current.map(|fit| CascadeFitting {
                        range: fit.depth,
                        fit: state.settings.range,
                    }),
                };
                self.encode_fitted(context, input.view, input.attachments, encoder, fitting)?;
                self.encode_term_captures(context.device(), encoder, input.terms, scheduler)?;
                Ok::<_, ShadowError>(())
            })
            .map_err(worldrunner_render_gpu::submission::PrepareError::into_error)?;
        let scene = prepared.submit()?;
        state.pending.push(pending.expect("encoded reduction"));
        Ok(FittedFrame {
            fit: current,
            scene,
        })
    }
}
/// The frame a depth-fitted render draws: its identity, the opaque terms replayed in its
/// drawing transaction and the host's renderer it schedules through.
struct FrameWork<'a> {
    source_frame: u64,
    terms: &'a [crate::compositor::terms::TermCapture],
    scheduler: &'a mut crate::compositor::FrameRenderer,
}
struct RenderInput<'a> {
    context: &'a GpuContext,
    view: &'a SceneView,
    attachments: ColorDepth<'a>,
    source_frame: u64,
    frame: FrameUniform,
    metadata: crate::scene_metadata::SceneMetadata,
    blend_depth: DepthRange,
    terms: &'a [crate::compositor::terms::TermCapture],
}
fn receiver_union(opaque: DepthRange, blended: DepthRange) -> DepthRange {
    match (opaque, blended) {
        (DepthRange::EmptyDepth, range) | (range, DepthRange::EmptyDepth) => range,
        (DepthRange::Receivers { near, far }, DepthRange::Receivers { near: lo, far: hi }) => {
            DepthRange::Receivers {
                near: near.min(lo),
                far: far.max(hi),
            }
        }
    }
}

fn finish_capture(
    state: &mut SceneDepthFitting,
    opaque: Option<AdoptedFit>,
    fit: Option<AdoptedFit>,
    scene: worldrunner_render_gpu::submission::Submitted,
) -> FittedFrame {
    state.opaque_current = opaque;
    FittedFrame { fit, scene }
}

fn authored_fitting(
    settings: Option<&worldrunner_render_plan::SceneDepthFitting>,
) -> Result<Option<SdsmSettings>, ShadowError> {
    if let Some(settings) = settings {
        settings
            .validate()
            .map_err(|_| ShadowError::InvalidSettings)?;
    }
    Ok(settings.map(SdsmSettings::from))
}

impl SceneDepthFitting {
    fn new(settings: SdsmSettings) -> Result<Self, SdsmError> {
        super::AdoptionState::new(settings)?;
        Ok(Self {
            settings,
            metadata: None,
            bound_charge: None,
            fitting: None,
            pending: Vec::new(),
            current: None,
            opaque_current: None,
            next_frame: 0,
            last_time: None,
        })
    }

    fn reset_history(&mut self) {
        if let Some(fitting) = &mut self.fitting {
            fitting.invalidate();
        }
        self.pending.clear();
        self.current = None;
        self.opaque_current = None;
    }

    fn select_time(&mut self, time: Option<std::time::Duration>) {
        if time
            .zip(self.last_time)
            .is_some_and(|(now, last)| now < last)
        {
            self.reset_history();
        }
        self.last_time = time;
    }
    // An HDR frame configured with depth fitting owns this prepass and pairs its depth with Opaque. Only a frame without screen-space metadata leaves fitting to draw its own.
    fn select_metadata(
        &mut self,
        context: &GpuContext,
        scheduler: &crate::compositor::FrameRenderer,
        size: [u32; 2],
    ) -> Result<crate::scene_metadata::SceneMetadata, ShadowError> {
        if scheduler.ssao.is_none()
            && self
                .metadata
                .as_ref()
                .is_none_or(|source| source.size != size)
        {
            let fallback = crate::scene_metadata::SceneMetadata::counted_fallback(
                context.device(),
                context.submission().census(),
                size,
            )
            .map_err(|error| match error {
                worldrunner_render_post::FrameError::Memory(refusal) => {
                    ShadowError::Memory(refusal)
                }
                error => error.into(),
            })?;
            self.metadata = Some(fallback);
        }
        Ok(scheduler
            .ssao
            .as_ref()
            .or(self.metadata.as_ref())
            .expect("metadata installed")
            .clone())
    }

    fn bind(
        &mut self,
        context: &GpuContext,
        metadata: crate::scene_metadata::SceneMetadata,
    ) -> Result<crate::scene_metadata::SceneMetadata, ShadowError> {
        let depth = FrameProduct::linear_depth(0).attachment(metadata.passes.depth_levels()[0])?;
        let normals = FrameProduct::normals().attachment(&metadata.normals)?;
        if let Some(fitting) = &mut self.fitting {
            if fitting.rebind(
                context.submission().census(),
                context.device(),
                ReductionSources {
                    depth: &depth,
                    coverage: &normals,
                },
            )? {
                self.pending.clear();
                self.current = None;
                self.opaque_current = None;
            }
        } else {
            self.fitting = Some(DepthFitting::new(
                context.submission().census(),
                context.device(),
                self.settings,
                ReductionSources {
                    depth: &depth,
                    coverage: &normals,
                },
            )?);
        }
        self.bound_charge.clone_from(&metadata.counted);
        Ok(metadata)
    }
}

fn check_retained_depth_fallback(
    uses_frame_depth: bool,
    metadata: Option<&crate::scene_metadata::SceneMetadata>,
    size: [u32; 2],
) -> Result<(), ShadowError> {
    if uses_frame_depth && let Some(source) = metadata.filter(|source| source.size == size) {
        crate::draw::GbufferFrame::from_metadata(source.size, source)?;
    }
    Ok(())
}

fn blend_depth(
    gpu: &crate::draw::SceneGpu,
    state: &SceneDepthFitting,
    frame: &FrameUniform,
    clip: [f32; 2],
) -> Result<DepthRange, ShadowError> {
    let range = gpu
        .blended_receiver_depths(frame, clip)
        .map_or(Ok(DepthRange::EmptyDepth), |[near, far]| {
            state
                .settings
                .range
                .fit(DepthRange::Receivers { near, far }, clip)
        })
        .map_err(SdsmError::from)?;
    Ok(range)
}
fn capture_error<E>(
    error: worldrunner_render_gpu::submission::capture::CaptureError<E>,
) -> ShadowError
where
    ShadowError: From<E>,
{
    use worldrunner_render_gpu::submission::capture::CaptureError;
    match error {
        CaptureError::Submission(error) => error.into(),
        CaptureError::Write(error) => SdsmError::from(error).into(),
        CaptureError::Poll(error) => SdsmError::from(error).into(),
        CaptureError::Preparation(error) | CaptureError::Readback(error) => error.into(),
    }
}

fn drain_capture(context: &GpuContext) -> Result<(), ShadowError> {
    context.submission().wait_submitted()?;
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .map_err(SdsmError::from)?;
    context
        .submission()
        .drain_captures(context.device())
        .map_err(capture_error)
}

fn partition_route_keys(
    shared: bool,
    keys: Vec<worldrunner_render_gpu::submission::capture::WriteKey>,
    prefix: &mut Vec<worldrunner_render_gpu::submission::capture::WriteKey>,
    suffix: &mut Vec<worldrunner_render_gpu::submission::capture::WriteKey>,
) {
    if shared {
        prefix.extend(keys);
    } else {
        suffix.extend(keys);
    }
}

fn capture_writes(
    mut prefix: Vec<worldrunner_render_gpu::submission::capture::WriteKey>,
    mut suffix: Vec<worldrunner_render_gpu::submission::capture::WriteKey>,
    metadata: Vec<worldrunner_render_gpu::submission::capture::WriteKey>,
    scene_depth: worldrunner_render_gpu::submission::capture::WriteKey,
    reduction: worldrunner_render_gpu::submission::capture::WriteKey,
) -> Result<CaptureWrites, worldrunner_render_gpu::submission::capture::WriteError> {
    // Water writes depth after the metadata prefix.
    suffix.retain(|key| *key == scene_depth || !metadata.contains(key));
    prefix.extend(metadata);
    prefix.push(reduction);
    let owned = prefix
        .iter()
        .copied()
        .filter(|key| suffix.contains(key))
        .collect::<Vec<_>>();
    CaptureWrites::new(prefix, suffix, owned)
}

#[cfg(test)]
#[path = "capture_contract_tests.rs"]
mod contract_tests;
#[cfg(test)]
#[path = "metadata_census_tests.rs"]
mod metadata_census_tests;
