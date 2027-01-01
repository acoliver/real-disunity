use super::game_screen::ViewMisses;
use super::texture_tiers::TextureTiers;
use super::{Presentation, Renderer, Resident, ViewerError, Viewport};
use crate::RenderHost;
#[cfg(test)]
use crate::RetainedHost;
use crate::retained::readiness::Preparation;
use crate::retained::readiness::QueuedUpdate;
use std::sync::Arc;
use std::task::Poll;
use worldrunner_render_gpu::{
    census::ResourceClass,
    configuration::{AllocationReservation, AllocationScope, ConfigurationError},
};

/// The longest a refused edit waits for the device to finish with retired storage.
const RETIRE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

mod replacement;

impl Renderer {
    pub(crate) fn view_pages_ready(
        &mut self,
        view: &worldrunner_render_scene::SceneView,
    ) -> Result<bool, ViewerError> {
        let color = self.presentation.targets.color.texture();
        let viewport = [color.width(), color.height()];
        let frame = worldrunner_render_scene::frame::FrameUniform::new(view, None)?;
        let gpu = self.resident.scene_mut();
        let request = gpu
            .terrain_residency_request(&frame, viewport)
            .map_err(|error| ViewerError::Gpu(error.to_string()))?
            .expect("validated page dependency requires paging");
        gpu.terrain_residency_ready(&request)
            .map_err(|error| ViewerError::Gpu(error.to_string()))
    }

    fn view_geometry_ready(
        &mut self,
        view: &worldrunner_render_scene::SceneView,
    ) -> Result<bool, ViewerError> {
        let color = self.presentation.targets.color.texture();
        let viewport = [color.width(), color.height()];
        let frame = worldrunner_render_scene::frame::FrameUniform::new(view, None)?;
        let gpu = self.resident.scene_mut();
        let Some(request) = gpu.terrain_geometry_request(&frame, viewport) else {
            return Ok(true);
        };
        gpu.terrain_geometry_ready(&request)
            .map_err(|error| ViewerError::Gpu(error.to_string()))
    }

    /// Checks the retained host's page and geometry waits against `view`. The result belongs to
    /// the frame that will show this view: its misses go to that frame's encode, not to the
    /// renderer.
    pub(super) fn retained_pages_ready(
        &mut self,
        host: &mut RenderHost,
        view: &worldrunner_render_scene::SceneView,
    ) -> Result<ViewReadiness, ViewerError> {
        let needs_pages = host.readiness.page_wait
            || host
                .captures
                .waiting
                .iter()
                .any(|r| r.1 == host.readiness.published && r.2);
        let ready = needs_pages && self.view_pages_ready(view)?;
        let needs_geometry =
            host.readiness.geometry_wait
                || host.captures.waiting.iter().any(|r| {
                    r.1 == host.readiness.published && host.captures.geometry.contains(&r.0)
                });
        host.captures.geometry_ready = !needs_geometry || self.view_geometry_ready(view)?;
        let misses = ViewMisses {
            pages: needs_pages && !ready,
            geometry: !host.captures.geometry_ready,
        };
        let before = (
            host.readiness.page_wait,
            host.readiness.geometry_wait,
            host.readiness.ready,
        );
        if ready {
            host.readiness.page_wait = false;
        }
        if host.captures.geometry_ready {
            host.readiness.geometry_wait = false;
        }
        if !host.readiness.page_wait && !host.readiness.geometry_wait {
            host.readiness.ready = host.readiness.published;
        }
        if before
            != (
                host.readiness.page_wait,
                host.readiness.geometry_wait,
                host.readiness.ready,
            )
        {
            host.report_progress();
        }
        Ok(ViewReadiness {
            pages_ready: ready,
            misses,
        })
    }
}

/// What the host's readiness check found for one view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ViewReadiness {
    /// The view's terrain pages are resident, so a capture that waits on them may proceed.
    pub(super) pages_ready: bool,
    /// What the view still lacks, for the frame that shows it.
    pub(super) misses: ViewMisses,
}

impl Renderer {
    pub(super) fn admit_retained_offscreen(
        &mut self,
        host: &mut RenderHost,
    ) -> Result<bool, ViewerError> {
        let serial = self.context.submission().submitted_serial();
        self.publish_retained(host)?;
        if serial != self.context.submission().submitted_serial() {
            return Ok(false);
        }
        self.reject_offscreen_depth_fitting(host)?;
        Ok(true)
    }
}

impl Renderer {
    /// Publishes every generation that is ready, in order. A driver sends several updates
    /// a frame (resources, objects, UI, camera), so publishing one a frame would let the queue
    /// grow until it refuses updates. Publishing stops at the first generation that is not ready
    /// (a scene still preparing, a page or geometry wait) and at one a capture holds, so a
    /// requested capture still sees its own generation.
    pub(crate) fn publish_retained(&mut self, host: &mut RenderHost) -> Result<(), ViewerError> {
        let _span = crate::cpu_profile::CpuProfile::span("viewer_scene");
        while self.first_drawable_for_frame(host).is_none() {
            let queued = host.readiness.queue.len();
            self.streaming.publish(
                &self.context,
                &mut self.resident,
                &mut self.presentation,
                host,
                self.viewport,
            )?;
            if let Some(generation) = host.first_drawable_generation
                && generation != host.readiness.published
                && !host
                    .readiness
                    .queue
                    .iter()
                    .any(|entry| entry.generation == generation)
                && host
                    .readiness
                    .replacement_events
                    .iter()
                    .any(|(refused, outcome)| {
                        *refused == generation
                            && matches!(
                                outcome,
                                crate::SceneReplacementOutcome::Rejected { .. }
                                    | crate::SceneReplacementOutcome::Cancelled
                            )
                    })
            {
                self.fail_first_drawable(host, crate::FirstPresentedDrawableFailure::Superseded);
            }
            self.streaming.shadow_policy = host.readiness.shadow_policy;
            if host.readiness.queue.len() == queued {
                break;
            }
        }
        Ok(())
    }
}

impl Streaming {
    pub(super) fn publish(
        &mut self,
        context: &super::GpuContext,
        resident: &mut Resident,
        presentation: &mut Presentation,
        host: &mut RenderHost,
        viewport: Option<Viewport>,
    ) -> Result<(), ViewerError> {
        let candidate_generation = host.readiness.queue.front().and_then(|front| {
            matches!(&front.update, QueuedUpdate::ReplaceScene(_)).then_some(front.generation)
        });
        if self
            .replacement_registration
            .as_ref()
            .is_some_and(|registration| {
                !registration_matches(registration.generation, candidate_generation)
            })
        {
            self.replacement_registration = None;
        }
        let result = self.try_publish(context, resident, presentation, host, viewport);
        if let Err(error) = &result
            && host.reject_settings(error)
        {
            self.retire_candidate(context.submission().submitted_serial());
        }
        result
    }

    fn retire_candidate(&mut self, serial: u64) {
        if let Some(pending) = self.preparing.take() {
            self.retired.push_back((serial, pending.resident));
            self.retired_reservations
                .push_back((serial, vec![Arc::new(pending.transient)]));
        }
        self.replacement_registration = None;
    }

    fn try_publish(
        &mut self,
        context: &super::GpuContext,
        resident: &mut Resident,
        presentation: &mut Presentation,
        host: &mut RenderHost,
        viewport: Option<Viewport>,
    ) -> Result<(), ViewerError> {
        self.collect_edits(resident, context.submission().completed_serial());
        if host.publication_blocked() {
            return Ok(());
        }
        let Some(front) = host.readiness.queue.front_mut() else {
            return Ok(());
        };
        if matches!(&front.update, QueuedUpdate::ReplaceScene(_)) {
            if let Some(viewport) = viewport {
                self.publish_replacement(context, resident, presentation, host, viewport)?;
            }
            return Ok(());
        }
        if let Some(game) = &front.game
            && !presentation.scheduler.accepts_game_edit(game.edit.as_ref())
        {
            return Err(ViewerError::Post(
                worldrunner_render_post::PostError::Frame(
                    worldrunner_render_post::FrameError::FeaturePreparation {
                        feature: "game edit",
                        reason: format!(
                            "generation {} has an incompatible game edit type",
                            front.generation
                        ),
                    },
                ),
            ));
        }
        let serial = context.submission().submitted_serial();
        if !self.advance_preparation(context, Some(resident), (presentation, 0), front)? {
            return Ok(());
        }
        if self.preparing.is_some() {
            self.publish_prepared(context, resident, presentation, front, serial)?;
        } else if matches!(
            self.apply_in_place(context, resident, presentation, front)?,
            super::retained::UiPublication::Deferred
        ) {
            return Ok(());
        }
        if let Some(game) = front.game.take() {
            presentation
                .scheduler
                .publish_game_edit(front.generation, game.edit)
                .map_err(worldrunner_render_post::PostError::from)?;
            drop(game.credit);
        }
        host.publish_front();
        Ok(())
    }

    fn publish_prepared(
        &mut self,
        context: &super::GpuContext,
        resident: &mut Resident,
        presentation: &mut Presentation,
        front: &Preparation,
        serial: u64,
    ) -> Result<(), ViewerError> {
        let shadow_policy = self.shadow_policy();
        let pending = self.preparing.as_mut().expect("prepared resident");
        let next = &mut pending.resident;
        next.apply_shadow_policy(shadow_policy)?;
        let gpu = next.scene_mut();
        gpu.finish_retained_terrain();
        let decals = gpu.decal_placements();
        gpu.set_decal_placements(
            front
                .decal_ids
                .iter()
                .copied()
                .zip(decals.into_iter().map(|(_, decal)| decal))
                .collect(),
        )?;
        if let Some(effects) = pending.scene.effects() {
            super::retained::configure_effects(context, next, presentation, effects)?;
        }
        let PreparedResident {
            resident: mut next_resident,
            chosen,
            ..
        } = self.preparing.take().expect("prepared resident");
        self.objects.handles = Some(
            front
                .ids
                .iter()
                .copied()
                .zip(next_resident.scene_mut().instance_handles())
                .collect(),
        );
        self.restore_visibility(next_resident.scene_mut(), &front.visibility)?;
        let mut old_resident = std::mem::replace(resident, next_resident);
        self.carried
            .add(&old_resident.scene_mut().take_statistics());
        self.retired.push_back((serial, old_resident));
        self.tiers.chosen = chosen;
        Ok(())
    }

    fn collect_edits(&mut self, resident: &mut Resident, completed: u64) {
        self.collect(completed);
        resident.scene_mut().collect_completed_resources(completed);
    }

    /// Reapplies retained visibility after installing a rebuilt GPU resident.
    fn restore_visibility(
        &self,
        gpu: &mut worldrunner_render_scene::draw::SceneGpu,
        visibility: &std::collections::BTreeMap<crate::ObjectId, bool>,
    ) -> Result<(), ViewerError> {
        let Some(handles) = &self.objects.handles else {
            return Ok(());
        };
        for (&id, &visible) in visibility {
            if !visible {
                gpu.set_instance_visible(*handles.get(&id).expect("validated object ID"), false)?;
            }
        }
        Ok(())
    }

    /// Waits for viewer-owned retired storage when the shared census cannot fit an edit.
    fn admit_edit(
        &mut self,
        context: &super::GpuContext,
        presentation: &mut Presentation,
        edit: &crate::retained::resource_edits::PreparedEdit,
    ) -> Result<worldrunner_render_scene::draw::ResourceReservations, ViewerError> {
        let bytes = edit
            .census_allocations()
            .validate(&context.device().limits())
            .map_err(ConfigurationError::Invalid)?;
        if context
            .submission()
            .census()
            .admits(ResourceClass::Mesh, "scene upload", bytes)
            .is_err()
        {
            let resident = self.retired.back().map(|old| old.0);
            let reserved = self.retired_reservations.back().map(|old| old.0);
            if let Some(last) = resident.max(reserved) {
                let deadline = std::time::Instant::now() + RETIRE_TIMEOUT;
                context
                    .submission()
                    .await_completion_record(context.device(), last, deadline)
                    .map_err(|error| ViewerError::Gpu(error.to_string()))?;
                self.collect(context.submission().completed_serial());
            }
        }
        super::resource_edit::admit(context, presentation, edit)
    }

    /// Applies an update that edits the resident scene in place rather than replacing it.
    /// A UI update whose stream planes are all still held is deferred and stays queued.
    fn apply_in_place(
        &mut self,
        context: &super::GpuContext,
        resident: &mut Resident,
        presentation: &mut Presentation,
        front: &mut crate::retained::readiness::Preparation,
    ) -> Result<super::retained::UiPublication, ViewerError> {
        super::retained::preflight_preparation(presentation, front)?;
        if matches!(front.update, QueuedUpdate::GameOnly) {
            return Ok(super::retained::UiPublication::Applied);
        }
        let QueuedUpdate::Edit(update) = &front.update else {
            unreachable!("whole-scene replacement cannot publish in place");
        };
        if let crate::RetainedUpdate::Ui(overlay) = update {
            return self.ui.stage(context, resident, presentation, overlay);
        } else if let crate::RetainedUpdate::World(frame) = update {
            super::retained::apply_world(context, resident, frame)?;
        } else if let crate::RetainedUpdate::Decal(update) = update {
            super::retained::apply_decal(resident.scene_mut(), update)?;
        } else if let Some(edit) = front.edit.as_ref() {
            let result = self
                .admit_edit(context, presentation, edit)
                .and_then(|reservation| {
                    super::resource_edit::publish_admitted(
                        context,
                        resident,
                        &mut front.edit,
                        update,
                        reservation,
                    )
                });
            // Either admission can wait for an older submission. Retire its backing and
            // budget together, even when the new edit still does not fit.
            self.collect_edits(resident, context.submission().completed_serial());
            let replaced = result?;
            if !replaced.is_empty() {
                presentation.scheduler.empty_scene_lends();
                self.retired_reservations
                    .push_back((context.submission().submitted_serial(), replaced));
            }
        } else {
            let effects = self
                .objects
                .apply_updates(resident.scene_mut(), [update.clone()])?;
            if let Some(effects) = effects {
                super::retained::configure_effects(context, resident, presentation, &effects)?;
            }
        }
        Ok(super::retained::UiPublication::Applied)
    }
    /// `beside` is what the frame allocates beside the incoming scene: for a replacement, the
    /// renderer generation built alongside the live one.
    fn advance_preparation(
        &mut self,
        context: &super::GpuContext,
        previous: Option<&mut Resident>,
        (presentation, beside): (&mut Presentation, u64),
        front: &Preparation,
    ) -> Result<bool, ViewerError> {
        if previous.is_some() {
            super::retained::preflight_preparation(presentation, front)?;
        }
        if self.preparing.is_none() {
            let prepared = match front.poll_scene() {
                Poll::Pending => return Ok(false),
                Poll::Ready(result) => result?,
            };
            if let Some(prepared) = prepared {
                self.stage_resident(context, previous, (presentation, beside), front, prepared)?;
            }
        }
        let Some(pending) = &mut self.preparing else {
            return Ok(true);
        };
        if pending.resident.scene_mut().retained_terrain_ready() {
            return Ok(true);
        }
        let scope = AllocationScope::new(context.device());
        let advanced = advance_terrain(context, &mut pending.resident);
        scope
            .finish()
            .map_err(worldrunner_render_post::PostError::from)?;
        advanced
    }

    fn stage_resident(
        &mut self,
        context: &super::GpuContext,
        mut previous: Option<&mut Resident>,
        (presentation, beside): (&mut Presentation, u64),
        front: &Preparation,
        mut prepared: worldrunner_render_scene::draw::PreparedScene,
    ) -> Result<(), ViewerError> {
        let (shadows, profile) = match &front.update {
            QueuedUpdate::ReplaceScene(candidate) => {
                (candidate.frame.shadows, candidate.frame.frame_profile)
            }
            QueuedUpdate::Edit(_) | QueuedUpdate::GameOnly => {
                super::shared::validate_scene_device(context, prepared.scene(), self.shadows)?;
                (self.shadows, self.profile)
            }
        };
        let chosen = self.tiers.apply(context, &mut prepared, shadows, beside);
        let scene = prepared.scene().clone();
        let reservation = presentation.prepare_scene(context, &prepared)?;
        let before = context.submission().submitted_serial();
        let scope = AllocationScope::new(context.device());
        let next = Resident::from_prepared(
            context,
            prepared,
            shadows,
            profile,
            previous.as_deref_mut().map(Resident::scene_mut).as_deref(),
        );
        let validation = scope
            .finish()
            .map_err(worldrunner_render_post::PostError::from);
        if let Ok(mut next) = next {
            self.register_declared_route(&mut next, front, previous)?;
            next.scene_mut()
                .retain_resource_reservation(reservation.resident);
            self.preparing = Some(PreparedResident {
                resident: next,
                scene,
                transient: reservation.transient,
                chosen,
            });
        } else {
            let serial = context.submission().submitted_serial();
            if serial != before {
                let mut unused = reservation.resident.into_all();
                unused.push(Arc::new(reservation.transient));
                self.retired_reservations.push_back((serial, unused));
            }
            next?;
        }
        validation?;
        Ok(())
    }

    fn register_declared_route(
        &mut self,
        next: &mut Resident,
        front: &Preparation,
        previous: Option<&mut Resident>,
    ) -> Result<(), ViewerError> {
        if matches!(&front.update, QueuedUpdate::ReplaceScene(_)) {
            if let Some(registration) = self.replacement_registration.as_mut()
                && registration.generation == front.generation
                && let Some(declared) = registration.declared.take()
            {
                declared.install(next)?;
            }
        } else if let Some(previous) = previous {
            next.scene_mut()
                .retain_declared_route_from(previous.scene_mut())
                .map_err(|error| ViewerError::DeclaredRegistration(error.to_string()))?;
        }
        Ok(())
    }

    pub(super) fn collect(&mut self, completed: u64) {
        while self.retired.front().is_some_and(|old| old.0 <= completed) {
            self.retired.pop_front();
        }
        while self
            .retired_reservations
            .front()
            .is_some_and(|old| old.0 <= completed)
        {
            self.retired_reservations.pop_front();
        }
    }
}

fn advance_terrain(context: &super::GpuContext, next: &mut Resident) -> Result<bool, ViewerError> {
    let mut ready = false;
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let mut upload =
                worldrunner_render_post::PrepareContext::new(context.device(), encoder)?;
            ready = next.scene_mut().prepare_retained_terrain(&mut upload)?;
            upload.finish();
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .map_err(|error| ViewerError::Gpu(error.to_string()))?;
    prepared
        .submit()
        .map_err(|error| ViewerError::Gpu(error.to_string()))?;
    Ok(ready)
}

struct PreparedResident {
    resident: Resident,
    scene: worldrunner_render_plan::RenderScene,
    transient: AllocationReservation,
    chosen: Option<worldrunner_render_scene::texture::TierChoice>,
}

struct ReplacementRegistration {
    generation: u64,
    declared: Option<super::environment::Declared>,
    route: Option<worldrunner_render_scene::compositor::RouteHandle>,
    scene: Option<worldrunner_render_scene::compositor::GameSceneInstance>,
}

pub(super) struct Streaming {
    pub captures: super::capture::Captures,
    pub objects: super::retained::Objects,
    pub retired: std::collections::VecDeque<(u64, Resident)>,
    pub shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>,
    pub profile: crate::FrameProfile,
    pub shadow_policy: Option<crate::CameraShadowPolicy>,
    /// Uploads of residents that retired before a frame reported them.
    pub carried: CarriedUploads,
    pub temporal_history_reset: crate::TemporalHistoryReset,
    pub tiers: TextureTiers,
    pub ui: super::ui_targets::UiStaging,
    preparing: Option<PreparedResident>,
    replacement_registration: Option<ReplacementRegistration>,
    retired_reservations: std::collections::VecDeque<(u64, Vec<Arc<AllocationReservation>>)>,
}
impl Streaming {
    pub fn new(
        shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>,
        profile: crate::FrameProfile,
    ) -> Self {
        Self::with_shadow_policy(shadows, profile, None)
    }

    pub fn with_shadow_policy(
        shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>,
        profile: crate::FrameProfile,
        shadow_policy: Option<crate::CameraShadowPolicy>,
    ) -> Self {
        Self {
            captures: super::capture::Captures::default(),
            objects: super::retained::Objects::default(),
            retired: std::collections::VecDeque::new(),
            shadows,
            profile,
            shadow_policy,
            carried: CarriedUploads::default(),
            temporal_history_reset: crate::TemporalHistoryReset::None,
            tiers: TextureTiers::default(),
            ui: super::ui_targets::UiStaging::default(),
            preparing: None,
            replacement_registration: None,
            retired_reservations: std::collections::VecDeque::new(),
        }
    }

    fn shadow_policy(&self) -> crate::CameraShadowPolicy {
        self.shadow_policy.unwrap_or(match self.shadows {
            Some(_) => crate::CameraShadowPolicy::Enabled,
            None => crate::CameraShadowPolicy::Disabled,
        })
    }
}
fn registration_matches(registration_generation: u64, candidate_generation: Option<u64>) -> bool {
    candidate_generation == Some(registration_generation)
}

/// Upload bytes of residents replaced in the same frame as their successor. Publishing several
/// rebuilds in one frame retires a resident before any frame reads its statistics, so its
/// uploads are kept here and reported once with the frame that shows the last one. Draw and
/// residency counts are not carried: they describe the resident the frame draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CarriedUploads {
    textures: u64,
    meshes: u64,
}

impl CarriedUploads {
    fn add(&mut self, retired: &worldrunner_render_scene::draw::SceneStatistics) {
        self.textures += retired.textures.uploaded_bytes;
        self.meshes += retired.mesh_buffers.uploaded_bytes;
    }

    /// `statistics` with the carried uploads added.
    pub(super) fn applied(
        self,
        mut statistics: worldrunner_render_scene::draw::SceneStatistics,
    ) -> worldrunner_render_scene::draw::SceneStatistics {
        statistics.textures.uploaded_bytes += self.textures;
        statistics.mesh_buffers.uploaded_bytes += self.meshes;
        statistics
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod preparation_tests;
