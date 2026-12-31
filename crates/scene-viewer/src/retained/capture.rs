#[cfg(test)]
#[path = "capture/term_tests.rs"]
mod term_tests;
use super::{RetainedEvent, RetainedHost};
use crate::capture_pool::CaptureExtents;
mod recipe;
pub use recipe::{CaptureJitter, CaptureOutput, RetainedCaptureProducts, RetainedCaptureRecipe};
use std::collections::{BTreeMap, VecDeque};
#[cfg(feature = "test-support")]
use worldrunner_render_gpu::flight::CompletionTicket;
use worldrunner_render_scene::offscreen::RgbaImage;

/// The final mapped sample of an image, in its capture's generation and submission lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetainedCaptureSample {
    pub frame: u64,
    /// Zero-based temporal sample. Warm-up frames contribute no samples.
    pub ordinal: u32,
    /// Renderer configuration used for this sample, independent of requested scene generation.
    pub renderer_generation: u64,
    /// Serial of the depth prefix for a split depth-fitted capture, otherwise `submission`.
    /// This does not identify color draws recorded in a separate lighting suffix.
    pub scene_submission: u64,
    /// Serial of the transaction that supplied the sample's image.
    pub submission: u64,
}

/// Statistics frozen when the capture's source frame was encoded and submitted.
/// Accumulated recipes identify the first sample after warmup, rather than an aggregate.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "test-support"), derive(Copy))]
pub struct RetainedCaptureObservation {
    pub final_sample: RetainedCaptureSample,
    pub generation: u64,
    pub scene: super::statistics::SceneStatistics,
    pub temporal_history_reset: super::TemporalHistoryReset,
    /// Present only on ordinary captures that requested the display diagnostic.
    #[cfg(feature = "test-support")]
    pub display_diagnostic: Option<DisplayDiagnostic>,
}

/// Display samples or a validation error attributed to one actual capture submission.
#[cfg(feature = "test-support")]
#[derive(Clone, Debug)]
pub struct DisplayDiagnostic {
    id: u64,
    generation: u64,
    frame: u64,
    ticket: CompletionTicket,
    result: Result<DisplayDiagnosticSignature, DisplayDiagnosticError>,
}

/// RGB bytes from the completed image, in suspect/control order.
#[cfg(feature = "test-support")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayDiagnosticSignature {
    pub extent: [u32; 2],
    /// Zero-based `[x, y]` pixel coordinates from the top-left corner.
    pub points: [[u32; 2]; 2],
    pub samples: [[u8; 3]; 2],
}

#[cfg(feature = "test-support")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayDiagnosticError {
    UnsupportedFormat,
    InvalidExtent,
    InvalidLayout,
    InvalidCoordinate,
}

#[cfg(feature = "test-support")]
impl DisplayDiagnostic {
    pub(crate) fn new(
        id: u64,
        generation: u64,
        frame: u64,
        ticket: &CompletionTicket,
        result: Result<DisplayDiagnosticSignature, DisplayDiagnosticError>,
    ) -> Self {
        Self {
            id,
            generation,
            frame,
            ticket: ticket.clone(),
            result,
        }
    }

    pub fn request_id(&self) -> u64 {
        self.id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Compares the exact callback owner of the tracked submission.
    pub fn matches_ticket(&self, ticket: &CompletionTicket) -> bool {
        self.ticket.same_callback_owner(ticket)
    }

    pub fn result(&self) -> Result<&DisplayDiagnosticSignature, DisplayDiagnosticError> {
        self.result.as_ref().map_err(|&error| error)
    }
}

#[cfg(feature = "test-support")]
impl DisplayDiagnosticSignature {
    pub(crate) fn sample(
        extent: [u32; 2],
        points: [[u32; 2]; 2],
        image: &RgbaImage,
    ) -> Result<Self, DisplayDiagnosticError> {
        use DisplayDiagnosticError::{InvalidCoordinate, InvalidExtent, InvalidLayout};

        let [width, height] = extent;
        if width == 0 || height == 0 || extent != [image.viewport.width, image.viewport.height] {
            return Err(InvalidExtent);
        }
        let row_bytes = usize::try_from(width)
            .ok()
            .and_then(|width| width.checked_mul(4))
            .ok_or(InvalidLayout)?;
        let rows = usize::try_from(height).map_err(|_| InvalidLayout)?;
        if row_bytes.checked_mul(rows) != Some(image.pixels.len()) {
            return Err(InvalidLayout);
        }
        if points[0] == points[1] || points.iter().any(|&[x, y]| x >= width || y >= height) {
            return Err(InvalidCoordinate);
        }
        let samples = points.map(|[x, y]| {
            // The coordinate bounds and packed length bound each RGB offset.
            let i = y as usize * row_bytes + x as usize * 4;
            [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
        });
        Ok(Self {
            extent,
            points,
            samples,
        })
    }
}

#[cfg(feature = "test-support")]
impl PartialEq for DisplayDiagnostic {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.generation == other.generation
            && self.frame == other.frame
            && self.result == other.result
            && self.matches_ticket(&other.ticket)
    }
}

#[cfg(feature = "test-support")]
impl Eq for DisplayDiagnostic {}

/// Metadata frozen from the frame submitted for a capture.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CaptureCompletion {
    pub(crate) frame: u64,
    pub(crate) time: std::time::Duration,
    pub(crate) scene: super::statistics::SceneStatistics,
    pub(crate) temporal_history_reset: super::TemporalHistoryReset,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RetainedCaptureOutcome {
    Completed {
        frame: u64,
        observation: Box<RetainedCaptureObservation>,
        time: std::time::Duration,
        image: RgbaImage,
    },
    RecipeCompleted {
        frame: u64,
        observation: Box<RetainedCaptureObservation>,
        time: std::time::Duration,
        products: Box<RetainedCaptureProducts>,
    },
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CaptureRequestError {
    #[error("invalid capture recipe")]
    InvalidRecipe,
    #[error("capture recipe execution mode is not supported")]
    UnsupportedRecipe,
    #[error("requested frame does not produce {output:?}")]
    FeatureUnavailable { output: CaptureOutput },
    #[error("capture recipe requires {required} bytes, limit is {limit}")]
    RecipeBudget { required: u64, limit: u64 },
    #[error("capture admission closed or bound {limit} reached")]
    BackPressure { limit: usize },
    #[error("scene replacement generation {generation} is pending")]
    PendingScene { generation: u64 },
    #[error("generation {generation} is not published or queued")]
    UnknownGeneration { generation: u64 },
    #[error("generation {generation} was superseded by {ready}")]
    Superseded { generation: u64, ready: u64 },
    #[error("page dependency requires paging for generation {generation}")]
    PagingDisabled { generation: u64 },
    #[error("host is exiting")]
    Exiting,
    #[cfg(feature = "test-support")]
    #[error("display diagnostic requires distinct sample points")]
    InvalidDisplayDiagnostic,
}

/// A finished or cancelled capture waiting for main to deliver it as
/// [`RetainedEvent::Capture`]. Kept apart from the event so the queue stays `Send`.
pub(crate) struct CaptureEvent {
    pub(crate) id: u64,
    pub(crate) generation: u64,
    pub(crate) outcome: RetainedCaptureOutcome,
    pub(crate) record: Option<Box<dyn std::any::Any + Send>>,
}

impl CaptureEvent {
    pub(crate) fn into_event(self) -> RetainedEvent {
        RetainedEvent::Capture {
            id: self.id,
            generation: self.generation,
            outcome: self.outcome,
        }
    }
}

/// Main's counts of requested captures, readable while the render thread holds the host.
#[derive(Default)]
pub(crate) struct CaptureCounts {
    /// Requested and not yet delivered to the driver.
    pub(crate) undelivered: usize,
    /// Requested and not yet attached to a submitted frame, as last returned by the renderer.
    pub(crate) waiting: usize,
}

pub(crate) struct Captures {
    pub(crate) submitted_sample: Option<u64>,
    pub waiting: VecDeque<(u64, u64, bool)>,
    pub geometry: std::collections::BTreeSet<u64>,
    pub geometry_ready: bool,
    outstanding: BTreeMap<u64, u64>,
    #[cfg(all(test, feature = "test-support"))]
    paired_plain: BTreeMap<u64, u64>,
    pub(crate) recipes: BTreeMap<u64, RetainedCaptureRecipe>,
    reservations: BTreeMap<u64, u64>,
    #[cfg(feature = "test-support")]
    display_diagnostics: BTreeMap<u64, [[u32; 2]; 2]>,
    pub events: VecDeque<CaptureEvent>,
    limit: usize,
    next: u64,
}
impl Default for Captures {
    fn default() -> Self {
        Self {
            #[cfg(all(test, feature = "test-support"))]
            paired_plain: BTreeMap::new(),
            waiting: VecDeque::new(),
            geometry: std::collections::BTreeSet::new(),
            geometry_ready: false,
            submitted_sample: None,
            outstanding: BTreeMap::new(),
            recipes: BTreeMap::new(),
            reservations: BTreeMap::new(),
            #[cfg(feature = "test-support")]
            display_diagnostics: BTreeMap::new(),
            events: VecDeque::new(),
            limit: 64,
            next: 0,
        }
    }
}
impl Captures {
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn startup_untouched(&self) -> bool {
        self.submitted_sample.is_none()
            && self.waiting.is_empty()
            && self.geometry.is_empty()
            && !self.geometry_ready
            && self.outstanding.is_empty()
            && self.paired_plain.is_empty()
            && self.recipes.is_empty()
            && self.reservations.is_empty()
            && self.events.is_empty()
            && self.limit == 64
            && self.next == 0
    }

    #[cfg(all(test, feature = "test-support"))]
    pub(crate) fn paired_plain_waiting(&self, id: u64, generation: u64) -> bool {
        self.outstanding.len() == 1
            && self.outstanding.get(&id) == Some(&generation)
            && self.paired_plain.len() == 1
            && self.paired_plain.get(&id) == Some(&generation)
            && self.waiting.len() == 1
            && self.waiting.front() == Some(&(id, generation, false))
            && self.recipes.is_empty()
            && self.geometry.is_empty()
            && self.reservations.is_empty()
            && self.events.is_empty()
    }

    pub(crate) fn has_waiting_accumulated_recipe(&self) -> bool {
        self.waiting.iter().any(|r| {
            self.recipes
                .get(&r.0)
                .is_some_and(RetainedCaptureRecipe::accumulated)
        })
    }

    pub(crate) fn resolve_frame(
        &mut self,
        options: &crate::ViewerOptions,
        extents: CaptureExtents,
        pool: u64,
    ) -> Result<(), CaptureRequestError> {
        let mut reserved = 0;
        for (id, recipe) in &mut self.recipes {
            recipe.frame_samples = options.frame_profile.target().1;
            let bytes = options
                .capture_pool
                .reservation_bytes(recipe, extents, pool, reserved)?;
            reserved += bytes;
            self.reservations.insert(*id, bytes);
        }
        Ok(())
    }

    pub(crate) fn accepts_result(&self, id: u64) -> bool {
        self.outstanding.contains_key(&id)
            && !self
                .events
                .iter()
                .any(|e| e.id == id && matches!(e.outcome, RetainedCaptureOutcome::Cancelled))
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn take_display_diagnostic(&mut self, id: u64) -> Option<[[u32; 2]; 2]> {
        self.display_diagnostics.remove(&id)
    }

    pub(crate) fn complete(
        &mut self,
        id: u64,
        generation: u64,
        completion: &CaptureCompletion,
        final_sample: RetainedCaptureSample,
        image: RgbaImage,
        #[cfg(feature = "test-support")] display_diagnostic: Option<DisplayDiagnostic>,
    ) {
        self.events.push_back(CaptureEvent {
            id,
            generation,
            outcome: RetainedCaptureOutcome::Completed {
                frame: completion.frame,
                time: completion.time,
                image,
                observation: Box::new(RetainedCaptureObservation {
                    final_sample,
                    generation,
                    scene: completion.scene,
                    temporal_history_reset: completion.temporal_history_reset,
                    #[cfg(feature = "test-support")]
                    display_diagnostic,
                }),
            },
            record: None,
        });
    }
    pub(crate) fn set_last_record(&mut self, record: Option<Box<dyn std::any::Any + Send>>) {
        self.events
            .back_mut()
            .expect("completed capture event")
            .record = record;
    }
    pub(crate) fn resize_reservation(
        &mut self,
        id: u64,
        size: impl Into<CaptureExtents>,
        limit: u64,
    ) -> Result<(), CaptureRequestError> {
        let Some(recipe) = self.recipes.get(&id) else {
            return Ok(());
        };
        let other: u64 = self
            .reservations
            .iter()
            .filter(|(key, _)| **key != id)
            .map(|(_, value)| value)
            .sum();
        let required = recipe.pool_bytes(size, limit, other)?;
        self.reservations.insert(id, required);
        Ok(())
    }
    pub(crate) fn complete_recipe(
        &mut self,
        id: u64,
        completion: &CaptureCompletion,
        final_sample: RetainedCaptureSample,
        products: RetainedCaptureProducts,
    ) {
        let generation = self.outstanding[&id];
        self.events.push_back(CaptureEvent {
            id,
            generation,
            outcome: RetainedCaptureOutcome::RecipeCompleted {
                frame: completion.frame,
                time: completion.time,
                products: Box::new(products),
                observation: Box::new(RetainedCaptureObservation {
                    final_sample,
                    generation,
                    scene: completion.scene,
                    temporal_history_reset: completion.temporal_history_reset,
                    #[cfg(feature = "test-support")]
                    display_diagnostic: None,
                }),
            },
            record: None,
        });
    }
    #[cfg(test)]
    pub(crate) fn take_event(&mut self) -> Option<RetainedEvent> {
        self.take_finished().map(CaptureEvent::into_event)
    }

    /// The next finished capture, with the renderer's bookkeeping for it released.
    fn take_finished(&mut self) -> Option<CaptureEvent> {
        let event = self.events.pop_front()?;
        let id = event.id;
        self.outstanding.remove(&id).expect("outstanding capture");
        #[cfg(feature = "test-support")]
        self.display_diagnostics.remove(&id);
        #[cfg(all(test, feature = "test-support"))]
        self.paired_plain.remove(&id);
        self.recipes.remove(&id);
        self.geometry.remove(&id);
        self.reservations.remove(&id);
        Some(event)
    }
    /// Moves every finished capture's notification to main. Its slot counts against the limit on
    /// main until the driver takes it.
    pub(crate) fn hand_over_events(&mut self, main: &mut VecDeque<CaptureEvent>) {
        while let Some(event) = self.take_finished() {
            main.push_back(event);
        }
    }

    /// Leave dispatched and earlier captures alone. Normal delivery releases reservations.
    pub(super) fn cancel_from(&mut self, first: u64) {
        self.waiting.retain(|&(id, generation, _)| {
            if generation < first {
                return true;
            }
            self.events.push_back(CaptureEvent {
                id,
                generation,
                outcome: RetainedCaptureOutcome::Cancelled,
                record: None,
            });
            false
        });
    }

    pub(crate) fn cancel(&mut self) {
        #[cfg(all(test, feature = "test-support"))]
        self.paired_plain.clear();
        #[cfg(feature = "test-support")]
        self.display_diagnostics.clear();
        self.waiting.clear();
        self.geometry.clear();
        self.events.clear();
        for (&id, &generation) in &self.outstanding {
            self.events.push_back(CaptureEvent {
                id,
                generation,
                outcome: RetainedCaptureOutcome::Cancelled,
                record: None,
            });
        }
    }
    pub(crate) fn holds_generation(&self, generation: u64) -> bool {
        self.waiting.iter().any(|request| request.1 == generation)
    }
}

pub(super) fn features(
    effects: Option<&worldrunner_render_plan::SceneEffects>,
    replaced: worldrunner_render_scene::compositor::StockReplacement,
) -> [bool; 6] {
    let Some(effects) = effects else {
        return [false; 6];
    };
    let reflections = effects
        .ssr()
        .filter(|ssr| ssr.enabled && !replaced.reflections);
    let ssr = reflections.is_some();
    let water_bank = !replaced.water
        && !effects.water_bodies().is_empty()
        && reflections.is_some_and(|ssr| {
            ssr.hit_facing == worldrunner_render_plan::SceneSsrHitFacing::AnyForWaterReceivers
        });
    let occlusion = effects.ssao().is_some() || ssr;
    let prepass = occlusion || effects.depth_fitting().is_some();
    [prepass, prepass, occlusion, ssr, water_bank, ssr]
}

pub(crate) fn ao_format(
    effects: Option<&worldrunner_render_plan::SceneEffects>,
) -> wgpu::TextureFormat {
    ao_format_from_settings(effects.and_then(|e| e.ssao()).copied())
}

pub(crate) fn ao_format_from_settings(
    settings: Option<worldrunner_render_plan::SceneSsao>,
) -> wgpu::TextureFormat {
    use worldrunner_render_plan::{SceneSsaoKernel, SceneSsaoReceiver};
    match settings {
        Some(ao) if ao.receiver == SceneSsaoReceiver::DepthAwareGather => {
            wgpu::TextureFormat::Rg32Float
        }
        Some(ao) if matches!(ao.kernel, SceneSsaoKernel::Scalable { .. }) => {
            wgpu::TextureFormat::Rg16Float
        }
        _ => wgpu::TextureFormat::R32Float,
    }
}

impl RetainedCaptureRecipe {
    pub(crate) fn validate_effects(
        &self,
        effects: Option<&worldrunner_render_plan::SceneEffects>,
        replaced: worldrunner_render_scene::compositor::StockReplacement,
    ) -> Result<(), CaptureRequestError> {
        RetainedHost::validate_capture_features(features(effects, replaced), self)
    }
}

impl RetainedHost {
    fn capture_extents(&self, surface: [u32; 2]) -> Result<CaptureExtents, CaptureRequestError> {
        // While minimized there is no drawable extent. Execution checks again on resume.
        let output = if surface.contains(&0) {
            self.options.size
        } else {
            surface
        };
        let scene = crate::presentation::bounded_viewport(output, u32::MAX)
            .ok_or(CaptureRequestError::InvalidRecipe)?;
        let scene = [scene.width, scene.height];
        let scene = match self.options.frame_profile {
            crate::FrameProfile::HdrUpscaled { scale, .. } => scale
                .extent(scene)
                .map_err(|_| CaptureRequestError::InvalidRecipe)?,
            _ => scene,
        };
        Ok(CaptureExtents { output, scene })
    }

    fn validate_capture_features(
        available: [bool; 6],
        recipe: &RetainedCaptureRecipe,
    ) -> Result<(), CaptureRequestError> {
        for (index, output) in [
            CaptureOutput::Depth,
            CaptureOutput::Normals,
            CaptureOutput::AmbientOcclusion,
            CaptureOutput::SsrConfidence,
            CaptureOutput::SsrConfidenceWater,
            CaptureOutput::Specular,
        ]
        .into_iter()
        .enumerate()
        {
            if recipe.outputs.contains(&output) {
                if !available[index] {
                    return Err(CaptureRequestError::FeatureUnavailable { output });
                }
                if recipe.accumulated() {
                    return Err(CaptureRequestError::UnsupportedRecipe);
                }
            }
        }
        Ok(())
    }

    /// Admits typed output requests without allocating GPU or image storage.
    pub fn request_capture_recipe(
        &mut self,
        generation: u64,
        mut recipe: RetainedCaptureRecipe,
    ) -> Result<u64, CaptureRequestError> {
        // As in `request_capture_with_dependency`, a refusal may have discarded the generation.
        self.lent();
        let metadata = self.capture_metadata(generation)?;
        if self.scene.is_none() {
            return self.queue_initial_recipe(generation, recipe);
        }
        recipe.frame_samples = self.options.frame_profile.target().1;
        Self::validate_capture_features(metadata.capture_features, &recipe)?;
        recipe.ao_format = metadata.capture_ao_format;
        let render = self.lent();
        let reserved: u64 = render.captures.reservations.values().sum();
        let limit = render.capture_pool;
        // Queued recipes can begin at any extent within the declared maximum.
        let required = self.options.capture_pool.reservation_bytes(
            &recipe,
            self.capture_extents(self.size)?,
            limit,
            reserved,
        )?;
        if recipe.outputs.iter().any(|output| output.term().is_some()) && recipe.accumulated() {
            return Err(CaptureRequestError::UnsupportedRecipe);
        }
        let id = self.admit_capture(generation, recipe.require_pages, metadata.pages_enabled)?;
        if recipe.require_geometry {
            self.lent().captures.geometry.insert(id);
        }
        self.lent().captures.recipes.insert(id, recipe);
        self.lent().captures.reservations.insert(id, required);
        Ok(id)
    }

    fn queue_initial_recipe(
        &mut self,
        generation: u64,
        recipe: RetainedCaptureRecipe,
    ) -> Result<u64, CaptureRequestError> {
        let id = self.request_capture_with_dependency(generation, recipe.require_pages)?;
        if recipe.require_geometry {
            self.lent().captures.geometry.insert(id);
        }
        self.lent().captures.recipes.insert(id, recipe);
        Ok(id)
    }

    /// Admits a recipe only when the latest returned game facts satisfy `accept`.
    pub fn request_capture_recipe_checked<T: std::any::Any + Send>(
        &mut self,
        generation: u64,
        recipe: RetainedCaptureRecipe,
        accept: impl FnOnce(Option<&T>) -> bool,
    ) -> Result<Option<u64>, CaptureRequestError> {
        self.lent();
        let facts = self
            .game_facts
            .current
            .then(|| self.game_facts.get::<T>())
            .flatten();
        if !accept(facts) {
            return Ok(None);
        }
        self.request_capture_recipe(generation, recipe).map(Some)
    }

    pub(super) fn validate_initial_captures(&mut self) -> Result<(), super::ViewerError> {
        let waiting = self.lent().captures.waiting.clone();
        for (_, generation, pages) in &waiting {
            if *pages && !self.capture_metadata(*generation)?.pages_enabled {
                return Err(CaptureRequestError::PagingDisabled {
                    generation: *generation,
                }
                .into());
            }
        }
        let mut recipes = self.lent().captures.recipes.clone();
        for recipe in recipes.values_mut() {
            Self::validate_capture_features(self.published.metadata.capture_features, recipe)?;
            recipe.ao_format = self.published.metadata.capture_ao_format;
            if recipe.outputs.iter().any(|output| output.term().is_some()) && recipe.accumulated() {
                return Err(CaptureRequestError::UnsupportedRecipe.into());
            }
        }
        self.lent().captures.recipes = recipes;
        Ok(())
    }

    pub(super) fn reserve_initial_captures(
        &mut self,
        surface: [u32; 2],
    ) -> Result<(), super::ViewerError> {
        let extents = self.capture_extents(surface)?;
        self.render
            .captures
            .resolve_frame(&self.options, extents, self.capture_pool)?;
        Ok(())
    }

    pub(crate) fn capture_pending(&self) -> bool {
        self.capture_counts.undelivered != 0
    }

    /// Whether a requested capture still waits for the frame that takes it.
    pub(crate) fn capture_waiting(&self) -> bool {
        self.capture_counts.waiting != 0
    }

    /// Configures the bound before issuing requests. Notifications count until delivered.
    pub fn with_capture_limit(mut self, limit: usize) -> Result<Self, super::ViewerError> {
        if limit == 0
            || !self.lent().captures.outstanding.is_empty()
            || !self.capture_events.is_empty()
        {
            return Err(super::ViewerError::InvalidOptions(
                "capture limit must be positive and configured before requests",
            ));
        }
        self.lent().captures.limit = limit;
        Ok(self)
    }

    /// Accepted future generations wait for publication. Unknown and superseded
    /// generations are rejected synchronously, without consuming capacity.
    /// A pending successor closes admission for the ready generation with
    /// `BackPressure`, so its finite accepted cohort drains before publication.
    pub fn request_capture(&mut self, generation: u64) -> Result<u64, CaptureRequestError> {
        let id = self.request_capture_with_dependency(generation, false)?;
        #[cfg(all(test, feature = "test-support"))]
        self.lent().captures.paired_plain.insert(id, generation);
        Ok(id)
    }

    /// Requests an ordinary capture with two top-first `[x, y]` pixel samples,
    /// ordered `[suspect, control]`. Duplicate points are rejected before admission.
    /// Coordinate bounds are checked against the completed image; a sample error
    /// is attached to the completion without changing the delivered image.
    #[cfg(feature = "test-support")]
    pub fn request_capture_with_display_diagnostic(
        &mut self,
        generation: u64,
        points: [[u32; 2]; 2],
    ) -> Result<u64, CaptureRequestError> {
        if points[0] == points[1] {
            return Err(CaptureRequestError::InvalidDisplayDiagnostic);
        }
        let id = self.request_capture(generation)?;
        self.lent().captures.display_diagnostics.insert(id, points);
        Ok(id)
    }

    fn request_capture_with_dependency(
        &mut self,
        generation: u64,
        require_pages: bool,
    ) -> Result<u64, CaptureRequestError> {
        // A refusal the render thread already made discards generations main still lists.
        self.lent();
        let metadata = self.capture_metadata(generation)?;
        self.admit_capture(generation, require_pages, metadata.pages_enabled)
    }

    fn capture_metadata(
        &self,
        generation: u64,
    ) -> Result<super::readiness::SceneReadiness, CaptureRequestError> {
        if self.exit {
            return Err(CaptureRequestError::Exiting);
        }
        // Main answers from its own mirror, which includes preparations not yet staged.
        let published = self.progress().published;
        if generation == published {
            return Ok(self.published.metadata);
        }
        if generation < published {
            return Err(CaptureRequestError::Superseded {
                generation,
                ready: published,
            });
        }
        let entry = self
            .queued
            .iter()
            .find(|entry| entry.generation == generation)
            .ok_or(CaptureRequestError::UnknownGeneration { generation })?;
        if let Some(pending) = self.pending_replacement()
            && generation >= pending
        {
            return Err(CaptureRequestError::PendingScene {
                generation: pending,
            });
        }
        Ok(entry.metadata)
    }

    fn admit_capture(
        &mut self,
        generation: u64,
        require_pages: bool,
        pages_enabled: bool,
    ) -> Result<u64, CaptureRequestError> {
        if require_pages && self.scene.is_some() && !pages_enabled {
            return Err(CaptureRequestError::PagingDisabled { generation });
        }
        // The driver can still be handling a notification that has left both queues.
        let limit = self.lent().captures.limit;
        if (generation == self.ready_generation() && self.progress().queued != 0)
            || self.capture_counts.undelivered >= limit
        {
            return Err(CaptureRequestError::BackPressure { limit });
        }
        let captures = &mut self.lent().captures;
        let id = captures.next;
        captures.next = id.checked_add(1).expect("capture ID overflow");
        captures.outstanding.insert(id, generation);
        self.capture_counts.undelivered += 1;
        self.render
            .captures
            .waiting
            .push_back((id, generation, require_pages));
        self.capture_counts.waiting = self.render.captures.waiting.len();
        Ok(id)
    }

    /// Captures after the current view meets the terrain geometry sampling threshold.
    /// Insufficient residency budgets keep the request pending rather than weakening it.
    pub fn request_capture_with_geometry(
        &mut self,
        generation: u64,
    ) -> Result<u64, CaptureRequestError> {
        let id = self.request_capture_with_dependency(generation, false)?;
        self.lent().captures.geometry.insert(id);
        Ok(id)
    }

    /// Captures the first frame whose current-view selected material pages are resident.
    /// Disabled paging is rejected without consuming request capacity.
    pub fn request_capture_with_pages(
        &mut self,
        generation: u64,
    ) -> Result<u64, CaptureRequestError> {
        self.request_capture_with_dependency(generation, true)
    }
}

#[cfg(test)]
mod tests;
