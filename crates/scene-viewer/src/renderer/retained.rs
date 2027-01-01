#[cfg(all(test, feature = "test-support", target_os = "linux"))]
use super::paired_recipe_waiting;
use super::{FrameOutput, HostDispatch, Renderer, Resident};
use crate::{ObjectId, RenderHost, RetainedUpdate, SceneObjectEdit, ViewerError};
use std::collections::BTreeMap;
use worldrunner_render_gpu::flight::CompletionTicket;
use worldrunner_render_plan::SceneEffects;
use worldrunner_render_post::{PostError, ReadbackError};
use worldrunner_render_scene::{
    SceneView,
    draw::{InstanceHandle, SceneGpu},
};
#[cfg(any(test, feature = "test-support"))]
pub(super) mod test_hooks;

pub(super) fn finish_admitted_frame(
    renderer: &mut Renderer,
    host: Option<&mut RenderHost>,
    view: &SceneView,
    retained_capture: Option<(u64, super::capture::Products)>,
    ticket: CompletionTicket,
    output: FrameOutput,
) -> Result<(), ViewerError> {
    if let Some(host) = host {
        renderer.submitted_camera_history(host);
        let temporal_history_reset = renderer.temporal_history_reset();
        if matches!(output, FrameOutput::Presented) {
            host.present_pick(view.resolved_view());
        }
        let statistics = renderer.scene_statistics();
        if host.shadow_caster_report_requested {
            let report = renderer.shadow_caster_report();
            renderer.shadow_caster_report = Some(report);
            host.shadow_caster_report_requested = false;
        }
        let frame = renderer.streaming.captures.next_frame();
        let capture = retained_capture.as_ref().map(|(id, _)| *id);
        let returns = renderer.presentation.scheduler.game_submitted(
            worldrunner_render_scene::compositor::GameSubmission {
                generation: host.readiness.published,
                frame,
                kind: worldrunner_render_scene::compositor::GameSubmissionKind::Ordinary {
                    capture,
                },
            },
        );
        let record = host.accept_game_returns(returns);
        renderer.streaming.captures.submitted(
            host,
            retained_capture,
            ticket,
            &crate::retained::CaptureCompletion {
                frame,
                time: renderer.frame_time,
                scene: statistics,
                temporal_history_reset,
            },
            record,
        )?;
    } else {
        renderer.streaming.captures.advance_frame();
    }
    renderer.check_errors()?;
    Ok(())
}

#[derive(Default)]
pub(super) struct Objects {
    pub(super) handles: Option<BTreeMap<ObjectId, InstanceHandle>>,
}

impl Objects {
    pub(super) fn apply_updates(
        &mut self,
        gpu: &mut SceneGpu,
        updates: impl IntoIterator<Item = RetainedUpdate>,
    ) -> Result<Option<SceneEffects>, ViewerError> {
        let handles = self.handles.get_or_insert_with(|| {
            gpu.instance_handles()
                .enumerate()
                .map(|(index, handle)| (ObjectId(index as u64), handle))
                .collect()
        });
        let mut effects = None;
        for update in updates {
            match update {
                RetainedUpdate::Add { id, object } => {
                    apply_edit(handles, gpu, SceneObjectEdit::Add { id, object })?;
                }
                RetainedUpdate::Remove(id) => {
                    apply_edit(handles, gpu, SceneObjectEdit::Remove(id))?;
                }
                RetainedUpdate::Replace { id, object } => {
                    apply_edit(handles, gpu, SceneObjectEdit::Replace { id, object })?;
                }
                RetainedUpdate::Objects(edits) => {
                    for edit in edits {
                        apply_edit(handles, gpu, edit)?;
                    }
                }
                RetainedUpdate::SkinPoses(poses) => {
                    let poses: Vec<_> =
                        poses.iter().map(|(handle, pose)| (*handle, pose)).collect();
                    gpu.write_skin_poses(&poses);
                }
                RetainedUpdate::Settings(settings) => effects = Some(*settings),
                RetainedUpdate::LocalLights(lights) => gpu.set_local_lights(&lights),
                RetainedUpdate::Camera { .. }
                | RetainedUpdate::CameraWithContinuity { .. }
                | RetainedUpdate::CameraWithShadowPolicy { .. } => {}
                RetainedUpdate::Ui(_) | RetainedUpdate::World(_) => {
                    unreachable!("UI and world updates publish through readiness")
                }
                RetainedUpdate::ReplaceScene(_)
                | RetainedUpdate::Resources { .. }
                | RetainedUpdate::AppendResources(_)
                | RetainedUpdate::ReplaceTexture { .. }
                | RetainedUpdate::ReplaceMesh { .. }
                | RetainedUpdate::ReplaceResources(_)
                | RetainedUpdate::Terrain(_)
                | RetainedUpdate::Decal(_) => {
                    return Err(ViewerError::UnsupportedScene(
                        "scene replacement outside readiness",
                    ));
                }
            }
        }
        Ok(effects)
    }
}

/// Edits were validated against the host's object table before publication.
fn apply_edit(
    handles: &mut BTreeMap<ObjectId, InstanceHandle>,
    gpu: &mut SceneGpu,
    edit: SceneObjectEdit,
) -> Result<(), ViewerError> {
    match edit {
        SceneObjectEdit::Add { id, object } => {
            handles.insert(id, gpu.add_instance(object, true)?);
        }
        SceneObjectEdit::Remove(id) => {
            gpu.remove_instance(handles.remove(&id).expect("validated object ID"))?;
        }
        SceneObjectEdit::SetVisible { id, visible } => {
            gpu.set_instance_visible(*handles.get(&id).expect("validated object ID"), visible)?;
        }
        SceneObjectEdit::Replace { id, object } => {
            let handle = handles.get_mut(&id).expect("validated object ID");
            let (old, visible) = gpu.instance(*handle)?;
            if old.mesh() == object.mesh() && old.material() == object.material() {
                gpu.set_instance_object(*handle, object)?;
            } else {
                let replacement = gpu.add_instance(object, visible)?;
                gpu.remove_instance(*handle)?;
                *handle = replacement;
            }
        }
    }
    Ok(())
}

impl Renderer {
    /// The requested generation when it is the published selected generation and no first
    /// readback or terminal event exists for it yet.
    pub(super) fn first_drawable_for_frame(&self, host: &RenderHost) -> Option<u64> {
        host.first_drawable_generation.filter(|generation| {
            *generation == host.readiness.published
                && self.first_drawable_pending.is_none()
                && host.first_drawable_events.is_empty()
        })
    }

    /// Arms the first-drawable capture for the selected generation, returning it when the frame's
    /// output shape can be copied out of. Otherwise the generation fails once.
    pub(super) fn prepare_first_drawable(
        &mut self,
        host: &mut RenderHost,
        offscreen: bool,
        shape: super::execution::OutputShape,
    ) -> Option<u64> {
        use crate::FirstPresentedDrawableFailure;
        let generation = self.first_drawable_for_frame(host)?;
        if offscreen {
            self.fail_first_drawable(host, FirstPresentedDrawableFailure::Offscreen);
            return None;
        }
        let failure = match super::readback::Capture::for_output(&self.context, shape) {
            Ok(capture) => {
                self.first_drawable_capture = Some(capture);
                return Some(generation);
            }
            Err(ViewerError::Readback(ReadbackError::Config(PostError::Memory(_)))) => {
                FirstPresentedDrawableFailure::Capacity
            }
            Err(_) => FirstPresentedDrawableFailure::UnsupportedTexture,
        };
        self.fail_first_drawable(host, failure);
        None
    }

    pub(super) fn settle_first_drawable(
        &mut self,
        host: &mut RenderHost,
        generation: u64,
        native: bool,
        submitted: Result<
            &(
                worldrunner_render_gpu::flight::CompletionTicket,
                FrameOutput,
            ),
            &ViewerError,
        >,
    ) {
        use crate::FirstPresentedDrawableFailure;
        let capture = self
            .first_drawable_capture
            .take()
            .expect("prepared first drawable");
        match submitted {
            Ok((ticket, FrameOutput::Presented)) if native => {
                self.first_drawable_pending = Some(super::readback::FirstDrawable {
                    generation,
                    frame: self.streaming.captures.next_frame(),
                    submitted: ticket.submitted().clone(),
                    capture,
                    mapping_started: false,
                });
            }
            Ok(_) => Self::first_drawable_failure(
                host,
                generation,
                FirstPresentedDrawableFailure::Offscreen,
            ),
            Err(_) => Self::first_drawable_failure(
                host,
                generation,
                FirstPresentedDrawableFailure::Submission,
            ),
        }
    }

    pub(super) fn fail_first_drawable(
        &mut self,
        host: &mut RenderHost,
        failure: crate::FirstPresentedDrawableFailure,
    ) {
        if let Some(generation) = host.first_drawable_generation {
            Self::first_drawable_failure(host, generation, failure);
        }
        self.first_drawable_capture = None;
    }

    fn first_drawable_failure(
        host: &mut RenderHost,
        generation: u64,
        failure: crate::FirstPresentedDrawableFailure,
    ) {
        if !host.first_drawable_events.contains_generation(generation) {
            host.first_drawable_events.push(
                generation,
                crate::FirstPresentedDrawableOutcome::Failed(failure),
            );
        }
    }

    pub(crate) fn temporal_history_reset(&self) -> crate::TemporalHistoryReset {
        self.streaming.temporal_history_reset
    }

    pub(super) fn prepare_camera_history(&mut self, host: &RenderHost) {
        host.readiness.camera_history.prepare(|| {
            self.presentation.scheduler.reset_temporal_history();
            match &mut self.resident {
                Resident::Shadowed(scene) => scene.reset_camera_history(),
                Resident::Plain(scene) => scene.gpu.reset_velocity_history(),
            }
        });
    }

    pub(super) fn submitted_camera_history(&mut self, host: &mut RenderHost) {
        self.streaming.temporal_history_reset = host.readiness.camera_history.reset_reason();
        host.readiness.camera_history.submitted();
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn paired_next_frame(&self) -> u64 {
        self.streaming.captures.next_frame()
    }

    pub(crate) fn submitted_frame(&self) -> u64 {
        self.streaming
            .captures
            .next_frame()
            .checked_sub(1)
            .expect("submitted frame")
    }

    pub(crate) fn capture_pool_bytes(&self) -> u64 {
        self.presentation.capture_pool_bytes()
    }

    /// The texture tier chosen for the resident scene, when the host set a policy.
    pub(crate) fn texture_tier(&self) -> Option<worldrunner_render_scene::texture::TierChoice> {
        self.streaming.tiers.chosen
    }

    /// Resident GPU bytes the device's census counts, by resource class.
    pub(crate) fn resident_bytes(&self) -> worldrunner_render_gpu::census::CensusSnapshot {
        self.context.submission().census().snapshot()
    }

    /// Counters of the device's reusable upload staging.
    pub(crate) fn upload_staging(&self) -> worldrunner_render_gpu::submission::StagingStatistics {
        self.context.submission().upload_staging()
    }

    /// The frame's statistics, consuming its uploads and those of residents it replaced.
    pub(crate) fn take_statistics(&mut self) -> worldrunner_render_scene::draw::SceneStatistics {
        let carried = std::mem::take(&mut self.streaming.carried);
        carried.applied(self.resident.scene_mut().take_statistics())
    }
    /// Advances the pending first-drawable readback: once the lane submitted the frame its
    /// pixels map, then complete or fail once. Returns whether a readback still needs polling.
    fn collect_first_drawable(&mut self, host: &mut RenderHost) -> bool {
        self.settle_render_drawable_if_device_lost(host);
        let Some(mut pending) = self.first_drawable_pending.take() else {
            return false;
        };
        if !pending.submitted.is_submitted() {
            self.first_drawable_pending = Some(pending);
            return true;
        }
        if !pending.mapping_started && !Self::start_first_drawable_mapping(host, &mut pending) {
            return false;
        }
        self.read_first_drawable(host, pending)
    }

    pub(crate) fn settle_render_drawable_if_device_lost(&mut self, host: &mut RenderHost) {
        use crate::FirstPresentedDrawableFailure;
        if self.first_drawable_pending.is_none() || self.context.submission().check_device().is_ok()
        {
            return;
        }
        let Some(pending) = self.first_drawable_pending.take() else {
            return;
        };
        // A terminal acknowledgement can also contain a failed submission. Once it is
        // terminal, reading the index cannot wait for the submission lane.
        let handed_off = pending.submitted.is_submitted() && pending.submitted.index().is_ok();
        let failure = if handed_off {
            FirstPresentedDrawableFailure::Mapping
        } else {
            FirstPresentedDrawableFailure::Submission
        };
        Self::first_drawable_failure(host, pending.generation, failure);
    }

    /// Completes or fails a pending readback whose mapping has begun, returning whether it
    /// still needs polling.
    fn read_first_drawable(
        &mut self,
        host: &mut RenderHost,
        mut pending: super::readback::FirstDrawable,
    ) -> bool {
        let generation = pending.generation;
        let frame = pending.frame;
        match pending.capture.try_read() {
            Ok(Some(image)) => {
                host.first_drawable_events.push(
                    generation,
                    crate::FirstPresentedDrawableOutcome::Completed { frame, image },
                );
            }
            Ok(None) => {
                self.first_drawable_pending = Some(pending);
                return true;
            }
            Err(_) => Self::first_drawable_failure(
                host,
                generation,
                crate::FirstPresentedDrawableFailure::Mapping,
            ),
        }
        false
    }

    /// Marks the readback submitted or failed once the lane has submitted the frame and its
    /// pixels can begin mapping. Returns whether the mapping may read now.
    fn start_first_drawable_mapping(
        host: &mut RenderHost,
        pending: &mut super::readback::FirstDrawable,
    ) -> bool {
        use crate::FirstPresentedDrawableFailure;
        if pending.submitted.index().is_err() {
            Self::first_drawable_failure(
                host,
                pending.generation,
                FirstPresentedDrawableFailure::Submission,
            );
            return false;
        }
        if pending.capture.begin().is_err() {
            Self::first_drawable_failure(
                host,
                pending.generation,
                FirstPresentedDrawableFailure::Mapping,
            );
            return false;
        }
        pending.mapping_started = true;
        true
    }

    pub(crate) fn shadow_caster_report(
        &mut self,
    ) -> worldrunner_render_scene::draw::ShadowCasterReport {
        match &mut self.resident {
            Resident::Plain(_) => worldrunner_render_scene::draw::ShadowCasterReport::default(),
            Resident::Shadowed(scene) => scene.shadow_caster_report(),
        }
    }

    pub(crate) fn take_shadow_caster_report(
        &mut self,
    ) -> Option<worldrunner_render_scene::draw::ShadowCasterReport> {
        self.shadow_caster_report.take()
    }

    /// The frame's statistics without consuming anything.
    pub(crate) fn scene_statistics(&mut self) -> worldrunner_render_scene::draw::SceneStatistics {
        self.streaming
            .carried
            .applied(self.resident.scene_mut().statistics())
    }

    /// Collects finished GPU work for the retained host and applies what that did to main.
    #[cfg(test)]
    pub fn collect_retained(
        &mut self,
        host: &mut crate::RetainedHost,
    ) -> Result<bool, ViewerError> {
        host.stage_render();
        let result = self.collect_render_host(&mut host.render);
        host.apply_render_effects();
        result
    }

    pub(crate) fn collect_render_host(
        &mut self,
        host: &mut RenderHost,
    ) -> Result<bool, ViewerError> {
        self.collect_timing(host)?;
        self.collect_light_diagnostics(host);
        self.streaming
            .collect(self.context.submission().completed_serial());
        self.presentation.scheduler.collect();
        self.streaming.captures.collect(host)?;
        let drawable_pending = self.collect_first_drawable(host);
        self.resident
            .scene_mut()
            .collect_ui_streams(self.context.submission());
        Ok(self.streaming.captures.is_pending() || drawable_pending)
    }

    pub(super) fn reject_offscreen_depth_fitting(
        &self,
        host: &RenderHost,
    ) -> Result<(), ViewerError> {
        if host.offscreen.is_some() && self.resident.depth_fitting_enabled() {
            return Err(ViewerError::UnsupportedScene(
                "player offscreen work with same-frame depth fitting",
            ));
        }
        Ok(())
    }

    /// Stages main's inputs, draws through the render side and applies what the frame did to
    /// main, even when the frame fails.
    #[cfg(test)]
    pub fn render_retained(
        &mut self,
        host: &mut crate::RetainedHost,
    ) -> Result<Option<FrameOutput>, ViewerError> {
        self.render_retained_with(host, HostDispatch::ordinary())
    }

    /// Draws one frame against `host`, which main staged; the caller hands its returns to main.
    pub(crate) fn render_frame(
        &mut self,
        host: &mut RenderHost,
    ) -> Result<Option<FrameOutput>, ViewerError> {
        self.render_retained_inner(host, HostDispatch::ordinary())
    }

    /// Like [`Self::render_frame`], under a paired-delivery dispatch.
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn render_frame_paired(
        &mut self,
        host: &mut RenderHost,
        dispatch: HostDispatch<'_>,
    ) -> Result<Option<FrameOutput>, ViewerError> {
        self.render_retained_inner(host, dispatch)
    }

    #[cfg(test)]
    fn render_retained_with(
        &mut self,
        host: &mut crate::RetainedHost,
        dispatch: HostDispatch<'_>,
    ) -> Result<Option<FrameOutput>, ViewerError> {
        host.stage_render();
        let result = self.render_retained_inner(&mut host.render, dispatch);
        host.apply_render_effects();
        result
    }

    fn render_retained_inner(
        &mut self,
        host: &mut RenderHost,
        dispatch: HostDispatch<'_>,
    ) -> Result<Option<FrameOutput>, ViewerError> {
        #[cfg(test)]
        self.test_hooks.run();
        let _render = crate::cpu_profile::CpuProfile::span("viewer_render");
        {
            let _poll = crate::cpu_profile::CpuProfile::span("viewer_poll");
            self.poll()?;
            self.collect_render_host(host)?;
        }
        #[cfg(test)]
        self.test_hooks
            .start_before_recipe_submit(self.context.device());
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        if matches!(dispatch, HostDispatch::Refuse) {
            return Err(ViewerError::Driver(
                "paired delivery dispatch refusal".into(),
            ));
        }
        // Publication and offscreen preflight precede both capture routes.
        if host.offscreen.is_some() && !self.admit_retained_offscreen(host)? {
            return Ok(None);
        }
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        if matches!(dispatch, HostDispatch::Guarded(_))
            && paired_recipe_waiting(self.streaming.captures.active.is_some(), false)
        {
            return Err(ViewerError::Driver(
                "paired delivery refuses active recipe work".into(),
            ));
        }
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        if matches!(dispatch, HostDispatch::Guarded(_))
            && paired_recipe_waiting(false, host.captures.has_waiting_accumulated_recipe())
        {
            return Err(ViewerError::Driver(
                "paired delivery refuses waiting accumulated recipe work".into(),
            ));
        }
        if self.render_recipe(host)?.is_some() {
            return Ok(None);
        }
        if !host.has_view_extent() {
            return Ok(None);
        }
        self.render_admitted(host, dispatch)
    }
}

pub(super) fn configure_effects(
    context: &super::GpuContext,
    resident: &mut Resident,
    presentation: &mut super::Presentation,
    effects: &SceneEffects,
) -> Result<(), ViewerError> {
    let settings = preflight_effects(presentation, effects)?;
    if matches!(resident, Resident::Plain(_)) && effects.depth_fitting().is_some() {
        return Err(ViewerError::UnsupportedScene(
            "depth fitting requires directional shadows",
        ));
    }
    let bindings = super::environment::bindings(resident, &settings, Some(effects))?;
    let replace_scheduler = || -> Result<(), ViewerError> {
        presentation
            .scheduler
            .reconfigure_with_environment(context, settings, bindings)?;
        Ok(())
    };
    match resident {
        Resident::Shadowed(scene) => scene.reconfigure_effects(effects, replace_scheduler)?,
        Resident::Plain(plain) => {
            plain.gpu.validate_ssr_settings(effects.ssr())?;
            plain.gpu.validate_contours(effects.contours())?;
            replace_scheduler()?;
            plain
                .gpu
                .set_ssr_settings(effects.ssr().copied())
                .expect("validated reflection settings");
            plain
                .gpu
                .set_contours(effects.contours().clone())
                .expect("validated contour styles");
            plain
                .gpu
                .set_post_settings(effects)
                .expect("validated post settings");
            plain.effects = Some(effects.clone());
        }
    }
    presentation.refresh_targets();
    Ok(())
}

/// Resolves the same candidate used for replacement, without touching resident or scheduler.
pub(super) fn preflight_effects(
    presentation: &super::Presentation,
    effects: &SceneEffects,
) -> Result<worldrunner_render_scene::compositor::RendererConfiguration, ViewerError> {
    effects_configuration(presentation.scheduler.configuration().clone(), effects)
}

/// `settings` with everything the scene's effects decide replaced.
pub(super) fn effects_configuration(
    mut settings: worldrunner_render_scene::compositor::RendererConfiguration,
    effects: &SceneEffects,
) -> Result<worldrunner_render_scene::compositor::RendererConfiguration, ViewerError> {
    let upscale = settings.post.upscale;
    let native_rcas = settings.post.native_rcas;
    settings.post = worldrunner_render_scene::post_settings(effects)?;
    settings.post.upscale = upscale;
    settings.post.native_rcas = native_rcas;
    settings.ssao = effects.ssao().copied();
    settings.ssr = effects.ssr().copied();
    settings.mesh_alpha = effects.mesh_alpha();
    settings.contour_ids = effects.contours().defines_styles();
    settings.depth_fitting = effects.depth_fitting().copied();
    settings.water = effects.water_bodies().to_vec();
    settings.exposure = f64::from(effects.grading().exposure_micro) / 1_000_000.0;
    Ok(settings)
}

/// Check before consuming preparation results or initializing object-handle bookkeeping.
pub(super) fn preflight_preparation(
    presentation: &super::Presentation,
    front: &crate::retained::readiness::Preparation,
) -> Result<(), ViewerError> {
    let effects = match &front.update {
        crate::retained::readiness::QueuedUpdate::Edit(crate::RetainedUpdate::Settings(
            effects,
        )) => Some(effects.as_ref()),
        _ => front.pick_scene.as_ref().and_then(|scene| scene.effects()),
    };
    if let Some(effects) = effects {
        preflight_effects(presentation, effects)?;
    }
    Ok(())
}

pub(super) fn apply_decal(
    gpu: &mut SceneGpu,
    update: &crate::DecalUpdate,
) -> Result<(), ViewerError> {
    let mut placements: BTreeMap<_, _> = gpu.decal_placements().into_iter().collect();
    match update {
        crate::DecalUpdate::Add { id, decal } | crate::DecalUpdate::Replace { id, decal } => {
            placements.insert(*id, *decal);
        }
        crate::DecalUpdate::Remove(id) => {
            placements.remove(id);
        }
    }
    gpu.set_decal_placements(placements.into_iter().collect())?;
    Ok(())
}

pub(super) fn apply_ui(
    context: &super::GpuContext,
    resident: &mut Resident,
    presentation: &mut super::Presentation,
    overlay: &std::sync::Arc<worldrunner_render_scene::simulation::UiOverlay>,
    targets: &[worldrunner_render_scene::simulation::UiTarget],
) -> Result<UiPublication, ViewerError> {
    let mut settings = presentation.scheduler.configuration().clone();
    let depth_changed = settings.ui_depth != overlay.needs_depth();
    if depth_changed {
        settings.ui_depth = overlay.needs_depth();
    }
    let result: Result<
        (),
        worldrunner_render_scene::draw::OverlayInstallError<
            worldrunner_render_gpu::configuration::ConfigurationError<
                worldrunner_render_post::PostError,
            >,
        >,
    > = if depth_changed && overlay.has_streams() {
        resident.scene_mut().set_ui_overlay_guarded(
            context.device(),
            context.submission(),
            overlay,
            targets,
            |guard| {
                presentation
                    .scheduler
                    .reconfigure_guarded(context, settings, guard)?;
                presentation.refresh_targets();
                Ok(())
            },
        )
    } else {
        if depth_changed {
            presentation.scheduler.reconfigure(context, settings)?;
            presentation.refresh_targets();
        }
        return match resident.scene_mut().set_ui_overlay(
            context.device(),
            context.submission(),
            overlay,
            targets,
        ) {
            Ok(()) => Ok(UiPublication::Applied),
            Err(error) if error.is_busy() => Ok(UiPublication::Deferred),
            Err(error) => Err(ViewerError::Gpu(error.to_string())),
        };
    };
    match result {
        Ok(()) => Ok(UiPublication::Applied),
        Err(worldrunner_render_scene::draw::OverlayInstallError::Stage(error))
            if error.is_busy() =>
        {
            Ok(UiPublication::Deferred)
        }
        Err(worldrunner_render_scene::draw::OverlayInstallError::Stage(error)) => {
            Err(ViewerError::Gpu(error.to_string()))
        }
        Err(worldrunner_render_scene::draw::OverlayInstallError::BeforeCommit(error)) => {
            Err(ViewerError::Gpu(error.to_string()))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UiPublication {
    Applied,
    Deferred,
}

pub(super) fn apply_world(
    context: &super::GpuContext,
    resident: &mut Resident,
    frame: &worldrunner_render_scene::simulation::WorldSceneContribution,
) -> Result<(), ViewerError> {
    let Resident::Plain(plain) = resident else {
        return Err(ViewerError::UnsupportedScene("dynamic shadow host"));
    };
    plain.gpu.set_dynamic_contribution(
        context.device(),
        context.submission(),
        &plain.pipelines,
        &frame.textures,
        &frame.quads,
    )?;
    let [r, g, b, a] = frame.clear;
    plain.clear = Some(wgpu::Color { r, g, b, a });
    Ok(())
}

impl Resident {
    /// The colour a world frame clears to, when the resident has shown one.
    pub(super) fn clear_color(&self) -> Option<wgpu::Color> {
        match self {
            Self::Plain(plain) => plain.clear,
            Self::Shadowed(_) => None,
        }
    }
}
