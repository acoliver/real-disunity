//! The host state the renderer reads or writes while it draws a frame.
//!
//! `RenderHost` is `Send`, so the renderer can later draw on a thread of its own. Everything the
//! driver update mutates stays in [`super::RetainedHost`]; a value both sides need has a main-side
//! original and a copy that [`super::RetainedHost::stage_render`] writes here once per update.

use super::game_facts::GameFacts;
use super::queued_offscreen::QueuedOffscreen;
use super::readiness::{Preparation, Publication, QueuedUpdate, Readiness};
use super::replacement::Replacement;
use super::{
    CameraContinuity, OffscreenSlot, RetainedEvent, RetainedUpdate, SceneReplacementOutcome,
    ViewerError, capture,
};
use crate::FirstPresentedDrawableOutcome;
use std::collections::VecDeque;
use std::sync::Arc;
use worldrunner_camera::ViewConvention;
use worldrunner_render_gpu::flight::CompletionTicket;
use worldrunner_render_plan::world_procedural::WorldProceduralFrame;
use worldrunner_render_plan::{PickTables, RenderScene, SceneCamera};
use worldrunner_render_program::offscreen::PendingOffscreen;
use worldrunner_render_scene::CameraPose;
use worldrunner_render_scene::SceneView;

/// First-drawable outcomes the renderer produced, in order, until main delivers them as
/// [`RetainedEvent::FirstPresentedDrawable`]. Holding the outcomes rather than the events keeps
/// the queue `Send`, which `RetainedEvent` is not.
#[derive(Default)]
pub(crate) struct DrawableEvents(VecDeque<(u64, FirstPresentedDrawableOutcome)>);

impl DrawableEvents {
    pub(crate) fn push(&mut self, generation: u64, outcome: FirstPresentedDrawableOutcome) {
        self.0.push_back((generation, outcome));
    }

    pub(crate) fn contains_generation(&self, generation: u64) -> bool {
        self.0.iter().any(|(queued, _)| *queued == generation)
    }

    pub(crate) fn pop_front(&mut self) -> Option<RetainedEvent> {
        self.0.pop_front().map(
            |(generation, outcome)| RetainedEvent::FirstPresentedDrawable {
                generation,
                outcome,
            },
        )
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Moves every event of `other` behind these, in order.
    pub(crate) fn append(&mut self, other: &mut Self) {
        self.0.append(&mut other.0);
    }
}

/// What main wrote into [`RenderHost`] at the start of the frame. The renderer reads these and
/// main does not touch them again until the frame returns.
pub(crate) struct StagedInputs {
    pub(crate) shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>,
    pub(crate) size: [u32; 2],
    pub(crate) occluded: bool,
    pub(crate) keep_drawing_while_occluded: bool,
    /// Whether main has a scene, which a view needs.
    pub(crate) has_scene: bool,
}

/// A value main set since the last staged frame, which replaces the renderer's, `None` included.
pub(crate) struct Replace<T>(pub(crate) T);

/// Inputs main changed since the last staged frame. `Some` replaces the renderer's value when
/// the frame is staged; `None` leaves it as it was.
#[derive(Default)]
pub(crate) struct ChangedInputs {
    pub(crate) game_screen: Option<Replace<Option<crate::GameScreen>>>,
    pub(crate) world_procedural: Option<Replace<Option<Arc<WorldProceduralFrame>>>>,
    pub(crate) ui_layers: Option<Replace<Option<wgpu::Texture>>>,
    pub(crate) ui_targets: Option<Vec<worldrunner_render_scene::simulation::UiTarget>>,
    pub(crate) first_drawable: Option<u64>,
    pub(crate) light_diagnostics: Option<u32>,
    pub(crate) shadow_caster_report: bool,
}

impl ChangedInputs {
    /// Takes out a first-drawable request for a generation the refusal of `first` discarded.
    fn take_refused_drawable(&mut self, first: u64) -> Option<u64> {
        self.first_drawable
            .take_if(|generation| *generation >= first)
    }

    fn apply(self, render: &mut RenderHost) {
        if let Some(Replace(screen)) = self.game_screen {
            render.game_screen = screen;
        }
        if let Some(Replace(frame)) = self.world_procedural {
            render.world_procedural = frame;
        }
        if let Some(Replace(layers)) = self.ui_layers {
            render.ui_layers = layers;
        }
        if let Some(targets) = self.ui_targets {
            render.ui_targets = targets;
        }
        if let Some(generation) = self.first_drawable {
            // An earlier frame may have returned the rejection before this request arrived.
            let ready = &render.readiness;
            if generation == ready.published
                || ready.queue.iter().any(|p| p.generation == generation)
            {
                render.first_drawable_generation = Some(generation);
            } else {
                render
                    .first_drawable_events
                    .push(generation, SUPERSEDED_DRAWABLE);
            }
        }
        if let Some(frames) = self.light_diagnostics {
            render.light_diagnostics.request(frames);
        }
        if self.shadow_caster_report {
            render.shadow_caster_report_requested = true;
        }
    }
}

/// What main hands the renderer for one frame: see [`super::RetainedHost::stage_packet`].
pub(crate) struct StagePacket {
    preparations: Vec<Preparation>,
    /// The last refused generation main had applied when it staged this.
    refusal_applied: u64,
    changed: ChangedInputs,
    offscreen: OffscreenSlot<PendingOffscreen, CompletionTicket>,
    accepted: u64,
    gpu_timing_requested: bool,
    staged: StagedInputs,
}

impl StagePacket {
    pub(crate) fn apply(mut self, render: &mut RenderHost) {
        if self.refusal_applied < render.last_refusal {
            self.drop_refused(render);
        }
        render.readiness.queue.extend(self.preparations);
        self.changed.apply(render);
        let mut offscreen = self
            .offscreen
            .map_packet(|packet| QueuedOffscreen::Pending(Box::new(packet)));
        render.offscreen.hand_over(&mut offscreen);
        render.readiness.accepted = self.accepted;
        render.gpu_timing_requested = self.gpu_timing_requested;
        render.staged = self.staged;
    }

    /// Ends a packet that shutdown dropped undrawn. The renderer never took its preparations, so
    /// their outcomes are reported here.
    pub(crate) fn cancel(mut self, render: &mut RenderHost) {
        self.cancel_preparations(render);
        if self.refusal_applied < render.last_refusal {
            self.drop_refused(render);
        }
    }

    fn cancel_preparations(&mut self, render: &mut RenderHost) {
        for generation in cancelled_replacements(&self.preparations) {
            render.scene_replacement_event(generation, SceneReplacementOutcome::Cancelled);
        }
        self.preparations.clear();
    }

    /// Main staged this before it knew of the renderer's last refusal, which discarded the scene
    /// these edits were made against. The other inputs do not depend on that scene.
    fn drop_refused(&mut self, render: &mut RenderHost) {
        self.cancel_preparations(render);
        if let Some(generation) = self.changed.take_refused_drawable(render.last_refusal) {
            render
                .first_drawable_events
                .push(generation, SUPERSEDED_DRAWABLE);
        }
    }
}

const SUPERSEDED_DRAWABLE: FirstPresentedDrawableOutcome =
    FirstPresentedDrawableOutcome::Failed(crate::FirstPresentedDrawableFailure::Superseded);

/// The generations of the whole-scene replacements among `preparations`.
fn cancelled_replacements<'a>(preparations: impl IntoIterator<Item = &'a Preparation>) -> Vec<u64> {
    preparations
        .into_iter()
        .filter(|entry| matches!(entry.update, QueuedUpdate::ReplaceScene(_)))
        .map(|entry| entry.generation)
        .collect()
}

/// What the renderer hands back to main after a frame or a renderer call: its effects in order,
/// and the notifications and copies main keeps. It is `Send`.
pub(crate) struct RenderReturns {
    effects: Vec<MainEffect>,
    drawable: DrawableEvents,
    replacements: VecDeque<(u64, SceneReplacementOutcome)>,
    light: super::light_diagnostics::LightDiagnosticsState,
    timing: super::timing::GpuTimings,
    captures: VecDeque<capture::CaptureDelivery>,
    captures_waiting: usize,
    submitted_sample: Option<u64>,
    capture_pool: u64,
    game_facts: GameFacts,
}

impl StagedInputs {
    pub(crate) fn visibility_allows_drawing(&self) -> bool {
        !self.occluded || self.keep_drawing_while_occluded
    }

    pub(crate) fn has_view_extent(&self) -> bool {
        self.has_scene && !self.size.contains(&0) && self.visibility_allows_drawing()
    }
}

/// A change to main-owned state the renderer decided on while it drew. Main applies the outbox
/// after the frame, in the order the effects happened.
pub(crate) enum MainEffect {
    /// An edit published: picking takes the edit and the tables it changed.
    PublishEdit {
        update: RetainedUpdate,
        pick_tables: Option<PickTables>,
    },
    /// A whole-scene replacement published: main commits the scene and the options it carried.
    InstallReplacement {
        replacement: Replacement,
        scene: Arc<RenderScene>,
    },
    /// The frame presented `view`; picking answers against it.
    Present {
        view: SceneViewResolved,
        published: u64,
    },
    /// A capture finished from `view`; windowless hosts present it for picking.
    PresentCaptured {
        view: SceneViewResolved,
        published: u64,
    },
    /// The renderer refused the settings of this generation.
    RefusedSettings(u64),
    /// One accepted preparation published; main drops it from its queue mirror.
    Published(Publication),
    /// The published generation's waits changed without a new publication.
    Progress(Publication),
    /// The renderer dropped every queued preparation; main clears its queue mirror.
    QueueCleared,
    /// The renderer dropped the front of its queue without publishing it; main drops its mirror front.
    QueuePopped,
    /// A refused settings edit: main returns to the scene before it.
    RestoreSettings {
        scene: Box<RenderScene>,
        decal_ids: Vec<u64>,
        camera: (CameraPose, SceneCamera, ViewConvention),
    },
}

type SceneViewResolved = worldrunner_camera::ResolvedView;

pub(crate) struct RenderHost {
    /// Accepted updates and the generations they reach. Main enqueues; the renderer publishes.
    pub(crate) readiness: Readiness,
    /// Capture requests, waiters and finished results.
    pub(crate) captures: capture::Captures,
    pub(crate) staged: StagedInputs,
    /// Effects on main-owned state, in the order they happened, until main applies them.
    outbox: Vec<MainEffect>,
    /// The generation of the last refused settings, or 0. A later refusal has a higher one.
    last_refusal: u64,

    pub(crate) gpu_timing: super::timing::GpuTimings,
    pub(crate) light_diagnostics: super::light_diagnostics::LightDiagnosticsState,
    pub(crate) shadow_caster_report_requested: bool,
    pub(crate) first_drawable_generation: Option<u64>,
    pub(crate) first_drawable_events: DrawableEvents,
    pub(crate) capture_pool: u64,
    /// The player's queued offscreen work and its observable submission receipt.
    pub(crate) offscreen: OffscreenSlot<QueuedOffscreen, CompletionTicket>,
    /// The game's screen the viewer shows in place of the stock scene, if the player offers one.
    pub(crate) game_screen: Option<crate::GameScreen>,
    pub(crate) world_procedural: Option<std::sync::Arc<WorldProceduralFrame>>,
    /// The texture the player's runs of UI draws were drawn into, which the overlay shows.
    pub(crate) ui_layers: Option<wgpu::Texture>,
    /// The render textures of the player the UI draws read, which the overlay binds.
    pub(crate) ui_targets: Vec<worldrunner_render_scene::simulation::UiTarget>,
    /// Staged copy of `ViewerOptions::gpu_timing`, which main owns.
    pub(crate) gpu_timing_requested: bool,
    /// Facts of submitted frames that main does not have yet.
    pub(crate) game_facts: GameFacts,
}

impl RenderHost {
    pub(crate) fn accept_game_returns(
        &mut self,
        returns: worldrunner_render_scene::compositor::GameReturns,
    ) -> Option<Box<dyn std::any::Any + Send>> {
        self.game_facts.apply(GameFacts {
            latest: returns.facts,
            current: true,
        });
        returns.record
    }

    pub(super) fn new(
        capture_pool: u64,
        options: &crate::ViewerOptions,
        readiness: Readiness,
        has_scene: bool,
    ) -> Self {
        let gpu_timing_requested = options.gpu_timing;
        Self {
            readiness,
            captures: capture::Captures::default(),
            staged: StagedInputs {
                shadows: options.shadows,
                size: options.size,
                occluded: false,
                keep_drawing_while_occluded: false,
                has_scene,
            },
            outbox: Vec::new(),
            last_refusal: 0,
            gpu_timing: super::timing::GpuTimings::new(gpu_timing_requested),
            light_diagnostics: super::light_diagnostics::LightDiagnosticsState::default(),
            shadow_caster_report_requested: false,
            first_drawable_generation: None,
            first_drawable_events: DrawableEvents::default(),
            capture_pool,
            offscreen: OffscreenSlot::default(),
            game_screen: None,
            world_procedural: None,
            ui_layers: None,
            ui_targets: Vec::new(),
            gpu_timing_requested,
            game_facts: GameFacts::default(),
        }
    }
}

impl RenderHost {
    /// Whether a staged scene has nonzero extent and visibility allows drawing.
    pub(crate) fn has_view_extent(&self) -> bool {
        self.staged.has_view_extent()
    }

    pub(crate) fn size(&self) -> [u32; 2] {
        self.staged.size
    }

    pub(crate) fn view(&self) -> Result<Option<SceneView>, ViewerError> {
        self.view_with(self.staged.has_view_extent(), self.staged.size)
    }

    /// The view of the readiness camera or latest world frame at `size`, if `has_extent`.
    pub(super) fn view_with(
        &self,
        has_extent: bool,
        size: [u32; 2],
    ) -> Result<Option<SceneView>, ViewerError> {
        Publication::of(&self.readiness).view(has_extent, size)
    }

    pub(crate) fn publication_blocked(&self) -> bool {
        self.readiness.page_wait
            || self.readiness.geometry_wait
            || self.captures.holds_generation(self.readiness.published)
    }

    pub(crate) fn capture_pool_bytes(&self) -> u64 {
        self.capture_pool
    }

    pub(crate) fn capture_ready(&self, request: &(u64, u64, bool), pages: bool) -> bool {
        request.1 == self.readiness.ready
            && !self.readiness.page_wait
            && !self.readiness.geometry_wait
            && (!request.2 || pages)
            && (!self.captures.geometry.contains(&request.0) || self.captures.geometry_ready)
    }

    /// Queues an effect for main, after every effect already queued.
    pub(crate) fn push_effect(&mut self, effect: MainEffect) {
        self.outbox.push(effect);
    }

    /// Moves the first-drawable and replacement notifications to main. A first-drawable request
    /// whose outcome leaves here is finished on this side.
    pub(crate) fn take_notifications(
        &mut self,
        drawable: &mut DrawableEvents,
        replacements: &mut VecDeque<(u64, SceneReplacementOutcome)>,
    ) {
        if let Some(generation) = self.first_drawable_generation
            && self.first_drawable_events.contains_generation(generation)
        {
            self.first_drawable_generation = None;
        }
        drawable.append(&mut self.first_drawable_events);
        replacements.append(&mut self.readiness.replacement_events);
    }

    /// Everything main is owed since the last take.
    pub(crate) fn take_returns(&mut self) -> RenderReturns {
        let effects = self.take_effects();
        let mut drawable = DrawableEvents::default();
        let mut replacements = VecDeque::new();
        self.take_notifications(&mut drawable, &mut replacements);
        let mut captures = VecDeque::new();
        self.captures.hand_over_events(&mut captures);
        RenderReturns {
            effects,
            drawable,
            replacements,
            light: self.light_diagnostics.take_return(),
            timing: self.gpu_timing.take_return(),
            captures,
            captures_waiting: self.captures.waiting.len(),
            submitted_sample: self.captures.submitted_sample.take(),
            capture_pool: self.capture_pool,
            game_facts: self.game_facts.take_returned(),
        }
    }

    /// The effects since the last take, in the order they happened.
    pub(crate) fn take_effects(&mut self) -> Vec<MainEffect> {
        std::mem::take(&mut self.outbox)
    }

    pub(crate) fn present_pick(&mut self, view: &worldrunner_camera::ResolvedView) {
        let published = self.readiness.published;
        self.push_effect(MainEffect::Present {
            view: *view,
            published,
        });
    }

    pub(crate) fn present_captured_pick(&mut self, view: &worldrunner_camera::ResolvedView) {
        let published = self.readiness.published;
        self.push_effect(MainEffect::PresentCaptured {
            view: *view,
            published,
        });
    }

    /// Tells main the published generation's waits or ready generation changed.
    pub(crate) fn report_progress(&mut self) {
        self.push_effect(MainEffect::Progress(Publication::of(&self.readiness)));
    }

    /// Publishes the queue front only after its renderer update succeeded.
    pub(crate) fn publish_front(&mut self) {
        let front = self.readiness.publish_front();
        assert!(
            front.game.is_none(),
            "generation {} has an undelivered game edit",
            front.generation
        );
        self.push_effect(MainEffect::Published(Publication::of(&self.readiness)));
        match front.update {
            QueuedUpdate::Edit(update) => self.push_effect(MainEffect::PublishEdit {
                update,
                pick_tables: front.pick_tables,
            }),
            QueuedUpdate::GameOnly => {}
            QueuedUpdate::ReplaceScene(candidate) => {
                self.install_replacement(
                    candidate,
                    front.pick_scene.expect("validated replacement scene"),
                );
            }
        }
    }

    /// Switches the renderer's side of a whole-scene replacement; main commits its side from the
    /// queued effect.
    fn install_replacement(&mut self, replacement: Replacement, scene: Arc<RenderScene>) {
        self.game_facts = GameFacts::default();
        let camera = replacement.camera;
        self.staged.shadows = replacement.frame.shadows;
        self.capture_pool = replacement.capture_pool;
        self.captures.geometry_ready = false;
        self.game_screen = None;
        self.world_procedural = None;
        self.readiness.camera = (camera.pose, camera.lens, camera.convention);
        self.readiness.world_view = None;
        self.readiness.shadow_policy = None;
        self.readiness.camera_history.publish(CameraContinuity::Cut);
        self.readiness.rebase_ui();
        self.scene_replacement_event(self.readiness.published, SceneReplacementOutcome::Published);
        self.report_progress();
        self.push_effect(MainEffect::InstallReplacement { replacement, scene });
    }

    pub(crate) fn reject_replacement(&mut self, reason: String) {
        let front = self.readiness.queue.pop_front().expect("front replacement");
        assert!(matches!(front.update, QueuedUpdate::ReplaceScene(_)));
        self.readiness.rebase_ui();
        self.push_effect(MainEffect::QueuePopped);
        self.scene_replacement_event(
            front.generation,
            SceneReplacementOutcome::Rejected { reason },
        );
    }

    pub(crate) fn cancel_preparations(&mut self) {
        if let Some(generation) = self.readiness.pending_replacement() {
            self.scene_replacement_event(generation, SceneReplacementOutcome::Cancelled);
        }
        self.readiness.queue.clear();
        self.push_effect(MainEffect::QueueCleared);
    }

    fn scene_replacement_event(&mut self, generation: u64, outcome: SceneReplacementOutcome) {
        self.readiness
            .replacement_events
            .push_back((generation, outcome));
    }

    /// Only a settings head has a saved scene. Earlier generations have published by now, so
    /// picking owns the matching object table and readiness owns the matching camera.
    pub(crate) fn reject_settings(&mut self, error: &ViewerError) -> bool {
        if error.capacity_refusal().is_none() {
            return false;
        }
        let Some(front) = self.readiness.queue.front_mut() else {
            return false;
        };
        let Some(scene) = front.before_settings.take() else {
            return false;
        };
        let first = front.generation;
        let decal_ids = front.decal_ids.clone();
        self.push_effect(MainEffect::RestoreSettings {
            scene,
            decal_ids,
            camera: self.readiness.camera,
        });
        self.cancel_preparations();
        self.captures.cancel_from(first);
        self.offscreen.cancel_pending();
        if let Some(generation) = self.first_drawable_generation
            && generation >= first
        {
            self.first_drawable_events
                .push(generation, SUPERSEDED_DRAWABLE);
        }
        self.last_refusal = first;
        self.push_effect(MainEffect::RefusedSettings(first));
        true
    }
}

impl super::RetainedHost {
    /// Writes the main-owned values the renderer reads into `render`, once per update, before the
    /// renderer takes the frame. This is the single point that becomes the frame packet.
    pub(crate) fn stage_render(&mut self) {
        let packet = self.stage_packet();
        packet.apply(&mut self.render);
    }

    /// Everything main hands the renderer for the next frame. It is `Send`, so it can travel to
    /// the render thread with the frame.
    pub(crate) fn stage_packet(&mut self) -> StagePacket {
        StagePacket {
            preparations: self.staged_preparations.drain(..).collect(),
            refusal_applied: self.refusal_applied,
            changed: std::mem::take(&mut self.changed_inputs),
            offscreen: self.offscreen_offer.take_offer(),
            // The renderer sees the generations main had accepted when it staged the frame.
            accepted: self.accepted_generation,
            gpu_timing_requested: self.options.gpu_timing,
            staged: StagedInputs {
                shadows: self.options.shadows,
                size: self.size,
                occluded: self.occluded,
                keep_drawing_while_occluded: self.keep_drawing_while_occluded,
                has_scene: self.scene.is_some(),
            },
        }
    }

    /// Gives every queued preparation the published metadata, as the renderer does for its own.
    fn rebase_queued(&mut self) {
        let metadata = self.published.metadata;
        for queued in &mut self.queued {
            queued.metadata = metadata;
        }
        for staged in &mut self.staged_preparations {
            staged.metadata = metadata;
        }
    }

    /// Applies what the renderer did to main-owned state, in the order it happened.
    pub(crate) fn apply_render_effects(&mut self) {
        let returns = self.render.take_returns();
        self.apply_returns(returns);
    }

    /// Applies what the renderer handed back, effects first in the order they happened.
    pub(crate) fn apply_returns(&mut self, returns: RenderReturns) {
        let RenderReturns {
            effects,
            mut drawable,
            mut replacements,
            mut light,
            mut timing,
            mut captures,
            captures_waiting,
            submitted_sample,
            capture_pool,
            game_facts,
        } = returns;
        self.capture_pool = capture_pool;
        self.capture_counts.waiting = captures_waiting;
        self.submitted_sample = submitted_sample.or(self.submitted_sample);
        for effect in effects {
            match effect {
                MainEffect::PublishEdit {
                    update,
                    pick_tables,
                } => {
                    self.picking.publish(update, pick_tables);
                }
                MainEffect::InstallReplacement { replacement, scene } => {
                    self.game_facts = GameFacts::default();
                    self.rebase_queued();
                    self.install_replacement(replacement, &scene);
                }
                MainEffect::Present { view, published } => self.picking.present(&view, published),
                MainEffect::PresentCaptured { view, published } => {
                    if self.picking.windowless {
                        self.picking.present(&view, published);
                    }
                }
                MainEffect::RefusedSettings(generation) => self.apply_refusal(generation),
                MainEffect::QueueCleared => self.queued.clear(),
                MainEffect::QueuePopped => {
                    self.queued.pop_front();
                    // The renderer rebases the UI edits left behind a refused replacement.
                    self.rebase_queued();
                }
                MainEffect::Published(publication) => {
                    let front = self
                        .queued
                        .pop_front()
                        .expect("published generation queued");
                    debug_assert_eq!(front.generation, publication.generation);
                    self.published = publication;
                }
                MainEffect::Progress(publication) => self.published = publication,
                MainEffect::RestoreSettings {
                    scene,
                    decal_ids,
                    camera,
                } => self.restore_settings(scene, decal_ids, camera),
            }
        }
        self.game_facts.apply(game_facts);
        self.drawable_events.append(&mut drawable);
        self.replacement_events.append(&mut replacements);
        let light_request = self.changed_inputs.light_diagnostics.is_some();
        light.hand_over(&mut self.light_diagnostics, light_request);
        timing.hand_over(&mut self.gpu_timing);
        self.capture_events.append(&mut captures);
    }

    /// Drops what main staged after the refused settings of generation `first`.
    fn apply_refusal(&mut self, first: u64) {
        self.refused_settings = Some(super::session::RefusedSettings::of(self, first));
        self.refusal_applied = first;
        for generation in cancelled_replacements(&self.staged_preparations) {
            self.replacement_events
                .push_back((generation, SceneReplacementOutcome::Cancelled));
        }
        self.staged_preparations.clear();
        if let Some(generation) = self.changed_inputs.take_refused_drawable(first) {
            self.drawable_events.push(generation, SUPERSEDED_DRAWABLE);
        }
    }

    /// The renderer's own state, for rare requests main makes between frames (capture requests,
    /// limits, startup and shutdown). With the render thread this waits for the frame in flight
    /// and borrows the state back until the next frame is staged; per-update paths never use it.
    /// Takes the host back from the render thread for shutdown, dropping queued frames undrawn.
    pub(crate) fn stop_render(&mut self) {
        if let Some(remote) = self.remote.as_mut() {
            match remote.stop(&mut self.render) {
                Ok(finished) => self.take_all(finished),
                Err(error) => self.remote_failure = Some(error),
            }
        }
    }

    pub(crate) fn lent(&mut self) -> &mut RenderHost {
        if let Some(remote) = self.remote.as_mut() {
            match remote.lend(&mut self.render) {
                Ok(finished) => self.take_all(finished),
                Err(error) => self.remote_failure = Some(error),
            }
        }
        &mut self.render
    }

    /// Applies what the render thread has already returned, without waiting for a frame in flight.
    pub(crate) fn take_finished(&mut self) {
        if let Some(remote) = self.remote.as_mut() {
            match remote.finished() {
                Ok(finished) => self.take_all(finished),
                Err(error) => self.remote_failure = Some(error),
            }
        }
    }

    /// Applies what came back from the render thread, keeping frames for the session to finish.
    pub(crate) fn take_all(&mut self, finished: Vec<crate::render_thread::remote::Finished>) {
        use crate::render_thread::remote::Finished;
        for done in finished {
            match done {
                Finished::Frame(frame) => {
                    self.apply_returns(frame.returns);
                    // Kept with its frame, so finishing an earlier one cannot take it.
                    let refused = self.refused_settings.take();
                    self.finished_frames
                        .push_back(super::session::FinishedFrame {
                            drawn: frame.drawn,
                            facts: frame.facts,
                            refused,
                            retry: true,
                        });
                }
                Finished::Collected(collected) => {
                    self.apply_returns(collected.returns);
                    self.collect_pending = Some(collected.pending);
                }
            }
        }
    }

    /// A stand-in left on main while the render thread holds the host.
    pub(crate) fn parked_render(&self) -> impl FnOnce() -> RenderHost + use<> {
        let options = self.options.clone();
        move || {
            RenderHost::new(
                0,
                &options,
                super::startup::initial_readiness(None, &options),
                false,
            )
        }
    }

    /// The next capture notification, whether main already holds it or the renderer still does.
    #[cfg(test)]
    pub(crate) fn take_capture_event(&mut self) -> Option<RetainedEvent> {
        let event = self
            .capture_events
            .pop_front()
            .map(capture::CaptureDelivery::into_event)
            .or_else(|| self.render.captures.take_event());
        self.capture_counts.undelivered -= usize::from(event.is_some());
        event
    }

    /// Publishes the queue front and applies its effects on main.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn publish_front(&mut self) {
        // The renderer may hold preparations main has not handed over yet.
        self.stage_render();
        self.render.publish_front();
        self.apply_render_effects();
    }

    /// Refuses a settings head: the renderer side now, main's side at once.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn reject_settings(&mut self, error: &crate::ViewerError) -> bool {
        self.stage_render();
        let rejected = self.render.reject_settings(error);
        self.apply_render_effects();
        rejected
    }

    #[cfg(test)]
    pub(crate) fn reject_replacement(&mut self, reason: String) {
        self.stage_render();
        self.render.reject_replacement(reason);
        self.apply_render_effects();
    }

    /// Stages, lets `renderer` publish what is ready, then applies its effects, as a frame would.
    #[cfg(test)]
    pub(crate) fn publish_with(
        &mut self,
        renderer: &mut crate::renderer::Renderer,
    ) -> Result<(), crate::ViewerError> {
        self.stage_render();
        let published = renderer.publish_retained(&mut self.render);
        self.apply_render_effects();
        published
    }

    /// Every accepted preparation not yet published: the renderer's queue, then those still staged.
    #[cfg(test)]
    pub(crate) fn preparations_for_test(&self) -> Vec<&super::readiness::Preparation> {
        self.render
            .readiness
            .queue
            .iter()
            .chain(&self.staged_preparations)
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn publication_blocked(&self) -> bool {
        self.render.publication_blocked()
    }

    pub(crate) fn capture_pool_bytes(&self) -> u64 {
        self.capture_pool
    }

    pub(crate) fn cancel_preparations(&mut self) {
        // Staged preparations are cancelled with the renderer's, so each reports its outcome once.
        self.stage_render();
        self.render.cancel_preparations();
        self.apply_render_effects();
    }

    pub(crate) fn take_replacement_event(&mut self) -> Option<RetainedEvent> {
        self.replacement_events
            .pop_front()
            .map(|(generation, outcome)| RetainedEvent::SceneReplacement {
                generation,
                outcome,
            })
    }
}

/// Fails to compile unless the render host may move to the renderer's thread.
const fn assert_send<T: Send>() {}
const _: () = {
    assert_send::<RenderHost>();
    assert_send::<StagePacket>();
    assert_send::<RenderReturns>();
};
