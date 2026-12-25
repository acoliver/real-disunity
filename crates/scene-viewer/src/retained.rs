//! CPU scene ownership and ordered edits for the shared native viewer.
pub(crate) mod offscreen_slot;
pub use offscreen_slot::{OffscreenOutcome, OffscreenReceipt};
mod camera;
#[cfg(test)]
mod camera_tests;
use crate::{ViewerError, ViewerOptions};
pub use camera::{CameraContinuity, TemporalHistoryReset};
pub(crate) use offscreen_slot::OffscreenSlot;
use std::{any::Any, collections::BTreeMap, time::Duration};
use worldrunner_render_plan::world_procedural::WorldProceduralFrame;
use worldrunner_render_plan::{RenderScene, SceneCamera, SceneEffects, SceneObject};
use worldrunner_render_program::offscreen::PendingOffscreen;
use worldrunner_render_scene::{CameraPose, SceneView, Viewport};

pub(crate) mod accessibility;
mod audio;
mod clipboard;
pub(crate) mod render_host;
pub(crate) use render_host::RenderHost;
#[cfg(test)]
mod clipboard_tests;
mod startup;
pub use audio::{
    AudioCapture, AudioCommand, AudioError, AudioReply, AudioService, AudioServiceError,
    AudioStatus, AudioUnavailable, BusConfig, ClipHandle, DuckingDetector, DuckingRule,
    EnvelopeMode, ExistingVoices, Listener, Pitch, PlaybackOptions, VoiceHandle,
};
mod timers;
#[cfg(test)]
#[path = "../../world-simulation/tests/ui_font/mod.rs"]
mod ui_font;
pub use timers::{MAX_HOST_TIMERS, TimerError, TimerHandle};
mod work;
pub use work::{
    CancelToken, WorkCompletion, WorkFailure, WorkQueue, WorkQueueError, WorkSubmitError,
    WorkTicket,
};
mod light_diagnostics;
pub use light_diagnostics::{
    FrameLightDiagnostics, LOCAL_LIGHT_HISTOGRAM_BINS, LocalLightDiagnostics,
    LocalLightDiagnosticsError, LocalLightFrameStatistics, LocalLightHistogram,
    LocalLightHistogramSummary, MAX_UNTAKEN_LIGHT_DIAGNOSTICS, UnmeasuredFrame,
};
mod timing;
pub use timing::{
    FrameGpuTiming, FrameTiming, GpuTiming, MAX_UNTAKEN_GPU_TIMINGS, PassEntry, PassId, PassSlot,
    PassTiming, StageId,
};
mod statistics;
pub use statistics::{
    CensusSnapshot, DrawCount, EffectEnabled, EffectStatistics, ObjectDraws, ObjectRecording,
    PassExecution, PassInstallation, ReceiverBinding, ReceiverBindings, ResourceClass,
    ResourceStatistics, RetainedFrameStatistics, SceneStatistics, ShadowStatistics, SsaoStatistics,
    StagingStatistics, TerrainGeometryStatistics, TerrainLeafIdentity, TerrainPageStatistics,
    TerrainStreamingStatistics, TextureTierPolicy, TierChoice,
};
mod decals;
pub use decals::DecalUpdate;
mod event_host;
mod game_facts;
mod objects;
pub(crate) mod resource_edits;
pub use event_host::RetainedEventHost;
mod windowless;
pub use windowless::WindowlessRetained;
#[cfg(all(test, target_os = "linux"))]
pub(crate) mod windowed_tests;
#[cfg(test)]
pub(crate) use windowless::tests::opaque_overlay;
#[cfg(test)]
pub(crate) use windowless::tests::pages::layered_scene;
// Only the Linux-gated renderer tests use this re-export.
#[cfg(all(test, target_os = "linux"))]
pub(crate) use windowless::tests::world::contribution as synthetic_world_contribution;
mod input;
pub use input::text::TextInput;
pub use input::{
    CursorError, CursorGrabMode, KeyCode, LogicalKey, MouseButton, NativeKeyCode, PhysicalKey,
    WheelDelta, WindowControlError,
};
mod capture;
pub(crate) use capture::{CaptureCompletion, ao_format, ao_format_from_settings};
pub use capture::{
    CaptureJitter, CaptureOutput, CaptureRequestError, RetainedCaptureObservation,
    RetainedCaptureOutcome, RetainedCaptureProducts, RetainedCaptureRecipe, RetainedCaptureSample,
};
#[cfg(feature = "test-support")]
pub use capture::{DisplayDiagnostic, DisplayDiagnosticError, DisplayDiagnosticSignature};
pub(crate) mod readiness;
pub(crate) mod replacement;
pub use replacement::SceneReplacementOutcome;
pub(crate) mod session;
pub(crate) use session::Session;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod terrain_tests;

#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod skin_pose_tests;
pub use worldrunner_render_plan::{ObjectId, PickHit};
mod picking;
pub use picking::RetainedPickHit;

/// Ordered edits reference the latest accepted mesh and material tables.
#[derive(Clone, Debug)]
pub enum RetainedUpdate {
    /// Queues a complete scene, game pass inventory and camera as one publication barrier.
    ReplaceScene(Box<crate::SceneContent>),
    /// Replaces screen-space text without rebuilding scene resources. Empty plans clear it.
    Ui(std::sync::Arc<worldrunner_render_scene::simulation::UiOverlay>),
    Decal(DecalUpdate),
    /// Shows one frame of a native 2D world: its sprite and glyph quads, drawn with the
    /// contribution's own view over its clear colour. Textures and quads replace the previous
    /// world frame together. From the generation that publishes it the host's view is the
    /// frame's view, in place of the camera updates, which a world host does not use. The frame's
    /// viewport must be the host's current size, its clear channels must be finite and in
    /// `0..=1`, and the host must have no directional shadows.
    World(std::sync::Arc<worldrunner_render_scene::simulation::WorldSceneContribution>),
    Add {
        id: ObjectId,
        object: SceneObject,
    },
    Remove(ObjectId),
    Replace {
        id: ObjectId,
        object: SceneObject,
    },
    /// Applies the edits in order as one atomic update: one validation pass, one
    /// scene rebuild and one preparation slot, however many edits it holds.
    /// Later edits see the effect of earlier ones, so the last edit to an ID wins
    /// and an `Add` after a `Remove` of the same ID is accepted. If any edit is
    /// invalid, the error names its index (`object edit N`) and the host is
    /// unchanged. `FrameError::MeshAlphaNotConfigured` is returned as a
    /// typed schedule error without an edit index. An empty batch is accepted
    /// without taking a slot.
    Objects(Vec<SceneObjectEdit>),
    /// Rewrites resident skin poses in place, in order, as one atomic update that takes one
    /// preparation slot and no scene rebuild. Each pose keeps its joint count; make it with
    /// [`SceneSkinPose::advanced`](worldrunner_render_plan::SceneSkinPose::advanced) from the
    /// pose last sent, so skinning sees the motion between the two. If any edit is refused the
    /// error names its index (`skin pose edit N`) and no pose changes. An empty batch is
    /// accepted without taking a slot.
    SkinPoses(
        Vec<(
            worldrunner_render_plan::SkinPoseHandle,
            worldrunner_render_plan::SceneSkinPose,
        )>,
    ),
    /// Updates the camera while preserving temporal history.
    Camera {
        pose: CameraPose,
        lens: SceneCamera,
        convention: worldrunner_camera::ViewConvention,
    },
    /// Updates the camera and optionally changes native shadow reception atomically.
    CameraWithShadowPolicy {
        pose: CameraPose,
        lens: SceneCamera,
        convention: worldrunner_camera::ViewConvention,
        continuity: CameraContinuity,
        shadow_policy: Option<CameraShadowPolicy>,
    },
    /// A camera update that explicitly selects whether temporal history survives.
    CameraWithContinuity {
        continuity: CameraContinuity,
        pose: CameraPose,
        lens: SceneCamera,
        convention: worldrunner_camera::ViewConvention,
    },
    /// Lighting and post settings, prepared before atomic frame publication.
    /// Water, SSAO and SSR edits require an HDR frame profile.
    Settings(Box<SceneEffects>),
    /// Replaces the local light set in place. An empty set removes all local lights.
    LocalLights(worldrunner_render_plan::SceneLocalLights),
    /// Installs, replaces or removes terrain and its layered material source.
    /// Preparation and publication use the same bounded queue as resource edits.
    Terrain(Option<std::sync::Arc<worldrunner_render_plan::SceneTerrain>>),
    /// Replace resource tables before adding or replacing objects that reference them.
    /// Existing objects and terrain must remain valid against the new tables.
    /// Textures requiring features absent from the initial device are rejected
    /// during publication.
    Resources {
        resources: worldrunner_render_plan::SceneResources,
        meshes: Vec<worldrunner_render_plan::SceneMesh>,
    },
    /// Adds textures, materials and meshes after the resident ones without rebuilding the scene.
    /// The new items take the next handles in each table, and the new materials and later
    /// objects may use old and new items alike. Validation covers only the new items; only
    /// their bytes are prepared, admitted against the presentation budget and uploaded.
    /// Items that depend on state shared by the whole scene (impostors, fade thresholds, terrain
    /// contact, specular cubes) fail with `DrawError::NeedsRebuild` and change nothing.
    AppendResources(worldrunner_render_plan::SceneAppend),
    /// Gives one texture new contents. Handles, materials and objects stay as they are, and only
    /// the materials that sample the texture are rebound.
    ReplaceTexture {
        handle: worldrunner_render_plan::TextureHandle,
        texture: worldrunner_render_plan::SceneTexture,
    },
    /// Gives one mesh new contents. Handles and objects stay as they are.
    ReplaceMesh {
        handle: worldrunner_render_plan::MeshHandle,
        mesh: worldrunner_render_plan::SceneMesh,
    },
    /// Gives several textures and meshes new contents as one edit, which takes one preparation
    /// slot. All of them change or, when any is refused, none does. A handle may appear once.
    /// The new contents are admitted against the presentation budget together, while the old
    /// ones still count. An empty batch does nothing.
    ReplaceResources(worldrunner_render_plan::SceneReplacements),
}

/// One object edit inside `RetainedUpdate::Objects`, with the semantics of the
/// matching single-object `RetainedUpdate` variant.
#[derive(Clone, Copy, Debug)]
pub enum SceneObjectEdit {
    Add { id: ObjectId, object: SceneObject },
    Replace { id: ObjectId, object: SceneObject },
    Remove(ObjectId),
    SetVisible { id: ObjectId, visible: bool },
}

/// Native retained directional-shadow reception for the existing resident scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraShadowPolicy {
    Enabled,
    Disabled,
}

/// Typed OS input, without application action mapping or GPU types.
/// Key names are lowercase: characters as typed and named keys such as `arrowleft`, `space` and
/// `escape`.
#[derive(Clone, Debug, PartialEq)]
pub enum RetainedInput {
    Text(TextInput),
    DisplayChanged {
        scale_factor: f64,
        physical_size: [u32; 2],
    },
    Key {
        /// Lowercase name retained for held-key queries.
        key: String,
        /// Unmodified logical identity from the OS.
        logical: LogicalKey,
        physical: PhysicalKey,
        pressed: bool,
        repeat: bool,
    },
    /// Position in physical window pixels.
    PointerMoved([f64; 2]),
    /// Cancels active gestures before focus-loss releases are delivered.
    PointerCancelled,
    Button {
        button: MouseButton,
        pressed: bool,
    },
    Wheel(WheelDelta),
    RawMotion([f64; 2]),
    CursorEntered,
    CursorLeft,
    Focused(bool),
    Occluded(bool),
    Resized([u32; 2]),
    SurfaceRecreated,
    CloseRequested,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RetainedEvent {
    AudioFinished {
        voice: VoiceHandle,
    },
    AudioStatusChanged {
        status: AudioStatus,
    },
    /// Route through `UiRouter::accessibility_action`, then handle its ordinary `UiAction`s.
    Accessibility(worldrunner_world_simulation::ui::UiAccessRequest),
    /// CPU results are available. Drain caller-owned queues, even during presentation pauses.
    WorkReady,
    /// A host timer expired, including during presentation pauses.
    Timer {
        handle: TimerHandle,
    },
    /// Final notification, after outstanding captures and a pending replacement are cancelled.
    Shutdown,
    Input(RetainedInput),
    Capture {
        id: u64,
        generation: u64,
        outcome: RetainedCaptureOutcome,
    },
    /// The presentation peak exceeded the budget (both in bytes). This settings generation
    /// and its queued dependents were discarded. The published scene remains available.
    SettingsRefused {
        generation: u64,
        required: u64,
        budget: u64,
    },
    /// Outcome of a previously accepted whole-scene update.
    SceneReplacement {
        generation: u64,
        outcome: SceneReplacementOutcome,
    },
    /// The update was submitted and presented, without a GPU-completion claim.
    Presented {
        frame: u64,
    },
    /// Completion or one-shot failure for the armed first-drawable readback.
    FirstPresentedDrawable {
        generation: u64,
        outcome: FirstPresentedDrawableOutcome,
    },
    /// An ordinary desktop frame was submitted offscreen while the surface was occluded.
    /// It updates frame statistics without changing what is displayed or pickable.
    RenderedOffscreen {
        frame: u64,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct RetainedTick {
    pub frame: u64,
    pub elapsed: Duration,
    pub dt: Duration,
}

/// Application callbacks run on the host calling thread. No GPU calls are needed.
pub trait RetainedDriver {
    fn update(&mut self, host: &mut RetainedHost, tick: &RetainedTick) -> Result<(), String>;
    /// Installs the drain that waits for the render thread, when one starts. Default: none.
    fn render_thread_drain(&mut self, _drain: crate::RenderDrain) {}
    /// Overrides the configured clock for the next frame.
    fn render_clock(&self) -> Option<crate::RenderClock> {
        None
    }
    /// Delivered during presentation pauses too. Host controls apply before returning.
    fn event(
        &mut self,
        _host: &mut RetainedEventHost<'_>,
        _event: &RetainedEvent,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// Why a queued-generation first drawable request was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FirstPresentedDrawableRequestError {
    #[error("generation {generation} has not been accepted")]
    UnknownGeneration { generation: u64 },
    #[error("generation {generation} is older than published generation {published}")]
    StaleGeneration { generation: u64, published: u64 },
    #[error("generation {generation} has already been submitted")]
    AlreadyPresented { generation: u64 },
    #[error("generation {generation} was superseded by queued generation {by}")]
    Superseded { generation: u64, by: u64 },
    #[error("a first drawable request is already outstanding")]
    AlreadyPending,
    #[error("the host is exiting")]
    Exiting,
}

/// Terminal reason when a requested generation did not produce a drawable readback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstPresentedDrawableFailure {
    Offscreen,
    UnsupportedTexture,
    Superseded,
    Submission,
    Mapping,
    Shutdown,
}

/// Pixels from the first actual native drawable submitted for a queued scene generation.
#[derive(Clone, Debug, PartialEq)]
pub enum FirstPresentedDrawableOutcome {
    Completed {
        frame: u64,
        image: worldrunner_render_scene::offscreen::RgbaImage,
    },
    Failed(FirstPresentedDrawableFailure),
}

/// CPU state is available without starting a display or GPU. Edits become visible
/// in generation order on admitted frames. CPU preparation never waits on the event
/// thread; GPU allocation/upload uses the existing renderer at publication.
pub struct RetainedHost {
    clipboard: clipboard::HostClipboard,
    pub(crate) accessibility: accessibility::Accessibility,
    picking: picking::Picking,

    work: work::WorkServices,

    timers: timers::Timers,
    audio: AudioService,
    /// What the renderer reads and writes during a frame; see [`RenderHost`].
    pub(crate) render: RenderHost,
    /// The latest generation main accepted. The renderer reads only the copy
    /// `stage_render` writes into `render.readiness` per frame.
    pub(crate) accepted_generation: u64,
    /// Main's mirror of the accepted preparations the renderer has not published yet.
    pub(crate) queued: std::collections::VecDeque<readiness::Queued>,
    /// Preparations main accepted since the last staged frame, handed to the renderer in order.
    pub(crate) staged_preparations: std::collections::VecDeque<readiness::Preparation>,
    /// Main's copy of the light diagnostics request and outcomes the renderer handed over.
    pub(crate) light_diagnostics: light_diagnostics::LightDiagnosticsState,
    /// Main's copy of the GPU timing status and frames the renderer handed over.
    pub(crate) gpu_timing: timing::GpuTimings,
    /// The renderer on its own thread, when the session runs windowless. `render` then holds the
    /// host only while main has borrowed it back.
    pub(crate) remote: Option<crate::render_thread::remote::Remote>,
    /// The render thread's frame admission, for tick profiling.
    pub(crate) remote_flight: Option<worldrunner_render_gpu::flight::FrameAdmission>,
    /// Frames the render thread finished whose returns main applied but has not finished yet.
    pub(crate) finished_frames: std::collections::VecDeque<session::FinishedFrame>,
    /// Runs on the next preparation worker before it prepares, so tests can hold it.
    #[cfg(test)]
    pub(crate) preparation_hook: Option<Box<dyn FnOnce() + Send>>,
    /// The outcome of the last collection the render thread ran between frames, not yet read.
    pub(crate) collect_pending: Option<Result<bool, ViewerError>>,
    /// Main's copy of the capture pool size the renderer works with.
    pub(crate) capture_pool: u64,
    /// The frame whose accumulated sample the renderer last submitted.
    pub(crate) submitted_sample: Option<u64>,
    /// A render-thread failure met while borrowing the host back, reported by the next call.
    pub(crate) remote_failure: Option<ViewerError>,
    /// Capture notifications the renderer handed over, not yet delivered to the driver.
    pub(crate) capture_events: std::collections::VecDeque<capture::CaptureEvent>,
    pub(crate) capture_record: Option<(u64, Box<dyn std::any::Any + Send>)>,
    /// Main's counts of the captures it requested.
    pub(crate) capture_counts: capture::CaptureCounts,
    /// Main's copy of the facts the game returned with its submitted frames.
    pub(crate) game_facts: game_facts::GameFacts,
    /// The latest submitted frame's statistics, which main builds from the frame's result.
    pub(crate) statistics: Option<RetainedFrameStatistics>,
    /// The generation whose first presented drawable main asked for, until its outcome arrives.
    pub(crate) first_drawable_request: Option<u64>,
    /// First-drawable outcomes the renderer handed over, not yet delivered to the driver.
    pub(crate) drawable_events: render_host::DrawableEvents,
    /// Scene replacement outcomes the renderer handed over, not yet delivered to the driver.
    pub(crate) replacement_events: std::collections::VecDeque<(u64, SceneReplacementOutcome)>,
    /// The player's offscreen work offered since the last staged frame.
    pub(crate) offscreen_offer:
        OffscreenSlot<PendingOffscreen, worldrunner_render_gpu::flight::CompletionTicket>,
    /// Inputs main changed since the last staged frame, handed to the renderer with it.
    pub(crate) changed_inputs: render_host::ChangedInputs,
    /// Main's mirror of the renderer's publication progress, updated through the effect outbox.
    pub(crate) published: readiness::Publication,
    /// Refused settings and their rollback view, waiting for ordered delivery to the driver.
    pub(crate) refused_settings: Option<session::RefusedSettings>,
    /// The refusal the driver is being told of, set only during that event.
    pub(crate) refusal_shown: Option<session::RefusedSettings>,
    /// The last refused generation main applied, or 0.
    pub(crate) refusal_applied: u64,
    /// Bounds accepted updates on main; a full queue returns `ViewerError::BackPressure`.
    pub(crate) preparation_limit: usize,
    pub(crate) live_game_edits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub(crate) scene: Option<RenderScene>,
    pub(crate) initial_scene: Option<RenderScene>,
    initial_content: Option<startup::Supplier>,
    pub(crate) options: ViewerOptions,
    objects: BTreeMap<ObjectId, SceneObject>,
    /// Explicit hidden states; absent IDs are visible.
    visible: BTreeMap<ObjectId, bool>,
    /// `scene`'s object list predates edits to `objects`; see `materialize_objects`.
    objects_stale: bool,
    decals: BTreeMap<u64, worldrunner_render_plan::SceneDecal>,
    input_state: input::InputState,
    size: [u32; 2],
    exit: bool,
    pub(crate) occluded: bool,
    pub(crate) keep_drawing_while_occluded: bool,
    window_level: winit::window::WindowLevel,
    /// Test census capacity for texture tiers, set on the context before the first resident.
    #[cfg(test)]
    pub(crate) texture_tier_memory_override: Option<u64>,
}

impl RetainedHost {
    /// Replaces the world-space triangles drawn by the next and subsequent scene frames.
    /// Publish a fresh list after each simulation update; an empty list clears previous draws.
    /// The latest list survives a skipped presentation and is cleared on scene replacement.
    pub fn set_world_procedural_frame(&mut self, frame: WorldProceduralFrame) {
        self.changed_inputs.world_procedural = Some(render_host::Replace(
            (!frame.draws().is_empty()).then(|| std::sync::Arc::new(frame)),
        ));
    }

    /// Returns the latest game facts copied from a render return on main.
    pub fn game_facts<T: Any + Send>(&self) -> Option<&T> {
        self.game_facts.get()
    }

    /// Whether the latest copied game facts belong to the current submitted frame.
    pub fn game_facts_current(&self) -> bool {
        self.game_facts.current
    }

    /// Effective startup options, including any selected-adapter frame decision.
    pub fn options(&self) -> &ViewerOptions {
        &self.options
    }

    /// Keeps the desktop window above ordinary windows for measurement runs.
    /// Disabled by default.
    #[must_use]
    pub fn with_window_on_top(mut self, enabled: bool) -> Self {
        self.window_level = if enabled {
            winit::window::WindowLevel::AlwaysOnTop
        } else {
            winit::window::WindowLevel::Normal
        };
        self
    }

    /// Captures one copy of the queued generation's final drawable. Call after accepting
    /// that generation and before publication. An unsupported or offscreen attempt fails once.
    pub fn request_first_presented_drawable(
        &mut self,
        generation: u64,
    ) -> Result<(), FirstPresentedDrawableRequestError> {
        if self.exit {
            return Err(FirstPresentedDrawableRequestError::Exiting);
        }
        // A refusal that already came back discards generations main still lists.
        self.take_finished();
        if self.first_drawable_request.is_some() {
            return Err(FirstPresentedDrawableRequestError::AlreadyPending);
        }
        if generation > self.progress().accepted {
            return Err(FirstPresentedDrawableRequestError::UnknownGeneration { generation });
        }
        if generation < self.progress().published {
            return Err(FirstPresentedDrawableRequestError::StaleGeneration {
                generation,
                published: self.progress().published,
            });
        }
        if generation == self.progress().published {
            return Err(FirstPresentedDrawableRequestError::AlreadyPresented { generation });
        }
        if !self
            .queued
            .iter()
            .any(|entry| entry.generation == generation)
        {
            let by = self
                .queued
                .back()
                .map_or(self.progress().accepted, |entry| entry.generation);
            return Err(FirstPresentedDrawableRequestError::Superseded { generation, by });
        }
        self.first_drawable_request = Some(generation);
        self.changed_inputs.first_drawable = Some(generation);
        Ok(())
    }

    /// Keeps updates and drawing active at nonzero extent even while the window is occluded.
    /// Disabled by default. Occluded frames are submitted without native presentation.
    pub fn set_keep_drawing_while_occluded(&mut self, enabled: bool) {
        self.keep_drawing_while_occluded = enabled;
    }

    /// Selects shader time independently of CPU edit generations.
    pub fn set_render_clock(&mut self, clock: crate::RenderClock) {
        self.options.render_clock = clock;
    }

    /// Resource tables used to validate the next edit. After a settings refusal they
    /// reflect the restored scene, as does [`Self::objects`]. Deferred startup has no tables.
    pub fn resource_tables(
        &self,
    ) -> Option<(
        &worldrunner_render_plan::SceneResources,
        &[worldrunner_render_plan::SceneMesh],
    )> {
        self.scene
            .as_ref()
            .map(|scene| (scene.resources(), scene.geometry().meshes()))
    }

    pub fn objects(&self) -> impl Iterator<Item = (ObjectId, SceneObject)> + '_ {
        self.objects.iter().map(|(&id, &object)| (id, object))
    }

    pub fn object(&self, id: ObjectId) -> Option<SceneObject> {
        self.objects.get(&id).copied()
    }

    #[cfg(test)]
    pub(crate) fn visible_for_test(&self, id: ObjectId) -> bool {
        self.visible.get(&id).copied().unwrap_or(true)
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn request_exit(&mut self) {
        self.exit = true;
    }

    /// Invalid edits fail before changing CPU state or enqueuing GPU work.
    pub fn apply(&mut self, update: RetainedUpdate) -> Result<(), ViewerError> {
        self.apply_with_dependencies(update, readiness::Dependencies::default())
    }

    fn apply_edit(&mut self, update: RetainedUpdate) -> Result<(), ViewerError> {
        if let RetainedUpdate::Settings(effects) = &update {
            Self::validate_streamed_effects(effects)?;
        }
        if resource_edits::is_resource_edit(&update) {
            return self.apply_resource_edit(update);
        }
        if let RetainedUpdate::Decal(edit) = &update {
            return self.apply_decal(edit.clone());
        }
        if let RetainedUpdate::LocalLights(lights) = &update {
            self.scene
                .as_mut()
                .expect("initial scene is available")
                .set_local_lights(lights.clone())
                .map_err(|error| ViewerError::Driver(error.to_string()))?;
            self.enqueue(update, false);
            return Ok(());
        }
        if let Some(camera) = update.camera_update() {
            Self::validate_camera(camera.pose, camera.lens, camera.convention)?;
            if camera.shadow_policy == Some(CameraShadowPolicy::Enabled)
                && self.options.shadows.is_none()
            {
                return Err(ViewerError::UnsupportedScene(
                    "directional shadows require a shadowed retained scene",
                ));
            }
            self.options.camera_convention = camera.convention;
            self.options.pose = camera.pose;
            self.options.camera = camera.lens;
            self.enqueue(update, false);
            return Ok(());
        }
        if let RetainedUpdate::Terrain(terrain) = &update {
            self.materialize_objects()?;
            let scene = self
                .scene()
                .with_terrain(terrain.clone())
                .map_err(|error| ViewerError::Driver(error.to_string()))?;
            crate::validate(&scene, &self.options)?;
            self.scene = Some(scene);
            self.enqueue(update, true);
            return Ok(());
        }
        if matches!(&update, RetainedUpdate::Ui(_)) {
            self.enqueue(update, false);
            return Ok(());
        }
        if let RetainedUpdate::World(frame) = &update {
            self.validate_world(frame)?;
            self.enqueue(update, false);
            return Ok(());
        }
        self.apply_scene_update(update)
    }

    /// A world frame draws in the plain resident at the host's size, over a clear colour.
    fn validate_world(
        &self,
        frame: &worldrunner_render_scene::simulation::WorldSceneContribution,
    ) -> Result<(), ViewerError> {
        if self.options.shadows.is_some() {
            return Err(ViewerError::UnsupportedScene(
                "a world frame with directional shadows",
            ));
        }
        let size = Viewport {
            width: self.size[0],
            height: self.size[1],
        };
        if frame.view.viewport() != size {
            return Err(ViewerError::InvalidOptions(
                "a world frame's view must match the host size",
            ));
        }
        if frame
            .clear
            .iter()
            .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        {
            return Err(ViewerError::InvalidOptions(
                "a world frame's clear channels must be finite and in 0..=1",
            ));
        }
        Ok(())
    }

    fn apply_scene_update(&mut self, update: RetainedUpdate) -> Result<(), ViewerError> {
        if matches!(&update, RetainedUpdate::Objects(edits) if edits.is_empty())
            || matches!(&update, RetainedUpdate::SkinPoses(poses) if poses.is_empty())
        {
            return Ok(());
        }
        if let RetainedUpdate::SkinPoses(poses) = &update {
            let scene = self
                .scene()
                .with_skin_poses(poses)
                .map_err(|(index, error)| {
                    ViewerError::Driver(format!("skin pose edit {index}: {error}"))
                })?;
            self.scene = Some(scene);
            self.enqueue(update, false);
            return Ok(());
        }
        let single = |edit| [edit];
        let edited = match &update {
            RetainedUpdate::Objects(edits) => Some(self.edit_objects(edits).map_err(
                |(index, error)| match error {
                    ViewerError::Schedule(
                        worldrunner_render_post::FrameError::MeshAlphaNotConfigured,
                    ) => error,
                    _ => ViewerError::Driver(format!("object edit {index}: {error}")),
                },
            )),
            RetainedUpdate::Add { id, object } => Some(
                self.edit_objects(&single(SceneObjectEdit::Add {
                    id: *id,
                    object: *object,
                }))
                .map_err(|(_, error)| error),
            ),
            RetainedUpdate::Remove(id) => Some(
                self.edit_objects(&single(SceneObjectEdit::Remove(*id)))
                    .map_err(|(_, error)| error),
            ),
            RetainedUpdate::Replace { id, object } => Some(
                self.edit_objects(&single(SceneObjectEdit::Replace {
                    id: *id,
                    object: *object,
                }))
                .map_err(|(_, error)| error),
            ),
            _ => None,
        };
        if let Some(edited) = edited {
            edited?;
            self.enqueue(update, false);
            return Ok(());
        }
        self.apply_settings_or_resources(update)
    }

    /// Settings and resource updates, which read or replace the whole scene.
    fn apply_settings_or_resources(&mut self, update: RetainedUpdate) -> Result<(), ViewerError> {
        let (scene, rebuild) = match &update {
            RetainedUpdate::Settings(next) => {
                crate::scene_content::validate_mesh_alpha(
                    self.scene(),
                    Some(next),
                    self.objects.values().copied(),
                )?;
                let rebuild = readiness::resource_settings_changed(self.scene().effects(), next);
                let scene = self
                    .scene()
                    .with_objects_and_effects(
                        self.objects.values().copied().collect(),
                        Some(*next.clone()),
                    )
                    .map_err(|error| ViewerError::Driver(error.to_string()))?;
                (scene, rebuild)
            }
            RetainedUpdate::Resources { resources, meshes } => {
                let scene = self.snapshot(
                    resources.clone(),
                    meshes.clone(),
                    &self.objects,
                    self.scene().effects().cloned(),
                )?;
                crate::validate(&scene, &self.options)?;
                (scene, true)
            }
            _ => unreachable!("object, camera, terrain and decal updates are accepted earlier"),
        };
        worldrunner_render_scene::draw::validate_decal_materials(&scene)?;
        let settings = matches!(update, RetainedUpdate::Settings(_));
        let previous = self.scene.replace(scene);
        self.objects_stale = false;
        self.enqueue(update, rebuild);
        if settings {
            let entry = self
                .staged_preparations
                .back_mut()
                .expect("queued settings");
            entry.before_settings = previous.map(Box::new);
        }
        Ok(())
    }

    fn validate_camera(
        pose: CameraPose,
        lens: SceneCamera,
        convention: worldrunner_camera::ViewConvention,
    ) -> Result<(), ViewerError> {
        SceneView::with_convention(
            pose,
            lens,
            Viewport {
                width: 1,
                height: 1,
            },
            convention,
        )?;
        Ok(())
    }

    fn validate_object(&self, object: SceneObject) -> Result<(), ViewerError> {
        object
            .transform()
            .validate()
            .map_err(worldrunner_render_scene::draw::InstanceError::from)?;
        if object.mesh().raw() as usize >= self.scene().geometry().meshes().len()
            || object.material().raw() as usize >= self.scene().resources().materials().len()
        {
            return Err(ViewerError::Driver(
                "object references a nonresident resource".into(),
            ));
        }
        worldrunner_render_scene::draw::validate_object_placement(self.scene(), object)
            .map_err(worldrunner_render_scene::draw::InstanceError::from)?;
        self.validate_contour_id(object)?;
        crate::scene_content::validate_mesh_alpha(
            self.scene(),
            self.scene().effects(),
            std::iter::once(object),
        )?;
        Ok(())
    }

    /// A nonzero contour ID must name a style in the latest accepted table, so an edit that
    /// publication would refuse never reaches the host's object table.
    fn validate_contour_id(&self, object: SceneObject) -> Result<(), ViewerError> {
        let id = object.contour_id();
        if id == 0 {
            return Ok(());
        }
        let styles = self.scene().effects().map(SceneEffects::contours);
        styles
            .ok_or(
                worldrunner_render_plan::SceneValidationError::UnsupportedInput {
                    part: "object contour ID requires a style table",
                },
            )
            .and_then(|table| table.validate_id(id))
            .map_err(worldrunner_render_scene::draw::InstanceError::from)?;
        Ok(())
    }

    /// Returns transitions to deliver in order. Focus loss first cancels gestures, then
    /// releases keys in physical-key order and buttons in button order before the focus event.
    /// Repeated focus loss never repeats a release.
    pub fn input(&mut self, input: RetainedInput) -> Vec<RetainedInput> {
        if let RetainedInput::Resized(size) = &input {
            if self.input_state.surface_extent == Some(*size) {
                return Vec::new();
            }
            self.input_state.surface_extent = Some(*size);
        }
        let mut events = self.input_state.accept(&input);
        if let RetainedInput::Resized(physical_size) = &input {
            events.push(RetainedInput::DisplayChanged {
                scale_factor: self.scale_factor(),
                physical_size: *physical_size,
            });
        }
        match &input {
            RetainedInput::Resized(size) => self.size = *size,
            RetainedInput::DisplayChanged {
                scale_factor,
                physical_size,
            } => {
                self.input_state.text.scale = *scale_factor;
                self.size = *physical_size;
            }
            RetainedInput::Focused(false) => {
                self.input_state.text.area = None;
                self.apply_text_input_area();
            }
            RetainedInput::Occluded(value) => self.occluded = *value,
            RetainedInput::CloseRequested => self.exit = true,
            _ => {}
        }
        events.push(input);
        events
    }

    pub(crate) fn visibility_allows_drawing(&self) -> bool {
        !self.occluded || self.keep_drawing_while_occluded
    }

    /// Whether a staged scene has nonzero extent and visibility allows drawing.
    pub(crate) fn has_view_extent(&self) -> bool {
        self.scene.is_some() && !self.size.contains(&0) && self.visibility_allows_drawing()
    }

    pub fn view(&self) -> Result<Option<SceneView>, ViewerError> {
        self.published.view(self.has_view_extent(), self.size)
    }

    /// Hands the player's offscreen work for the next frame the viewer renders. That frame admits
    /// it on its own recording and places each operation before its first scene pass, in the same submission, so its
    /// render textures are written before the scene samples them. A later call replaces work no
    /// frame took. The returned receipt reports replacement, refusal, cancellation or the exact
    /// completion ticket for the submission that enqueued the offer. The operations must come from
    /// a runtime on the device the window draws on, such as one [`crate::SharedGpu::device`] made.
    pub fn offer_program_entries(&mut self, operations: PendingOffscreen) -> OffscreenReceipt {
        self.offscreen_offer.offer(operations).into_public()
    }

    /// Borrows the packet awaiting a viewer frame without taking or settling its offer.
    #[cfg(any(test, feature = "test-support"))]
    pub fn queued_offscreen_for_test(&self) -> Option<&PendingOffscreen> {
        // An offer not yet staged replaces the renderer's when the next frame is staged.
        self.offscreen_offer
            .as_ref()
            .or_else(|| self.render.offscreen.as_ref())
    }

    /// Offers the game's own screen, or withdraws it with `None`, for the frames the viewer renders
    /// next. While a screen with contents is offered a frame shows it in place of the stock scene
    /// and the UI draws over it, with no copy through the CPU. A screen has contents once an
    /// earlier frame that carried operations exporting this texture as [`crate::GAME_SCREEN`] was
    /// submitted (an export of another texture under that name does not publish the offered screen),
    /// or when the offer says submitted work wrote it (see [`crate::GameScreen::new`]). Until then,
    /// and in a frame whose operations do not reach the viewer, the stock scene shows. Offering a
    /// different texture, such as the one a resize makes, starts without contents. A capture of
    /// frame attachments the stock scene writes, such as depth and normals, is refused with
    /// [`crate::ViewerError::UnsupportedScene`] while the screen can replace that scene.
    pub fn show_game_screen(&mut self, screen: Option<crate::GameScreen>) {
        self.changed_inputs.game_screen = Some(render_host::Replace(screen));
    }

    /// Offers the texture that holds the runs of UI draws the player drew with a game's shader,
    /// or withdraws it with `None`. The UI overlay shows each run of it at the sort position of the
    /// run's first draw (see [`UiOverlay::from_presentation`]), over the screen and the scene. The
    /// texture is a single-sample `Rgba8UnormSrgb` texture the viewer can sample, its rows bottom
    /// first as a render texture's are. A texture nothing wrote is transparent. Until the host
    /// offers one, the overlay's runs are transparent too.
    ///
    /// # Errors
    /// Fails by name when the texture is not such a texture; the previous offer stays.
    ///
    /// [`UiOverlay::from_presentation`]: worldrunner_render_scene::simulation::UiOverlay::from_presentation
    pub fn show_ui_layers(&mut self, layers: Option<wgpu::Texture>) -> Result<(), ViewerError> {
        if let Some(texture) = &layers {
            crate::game_screen::require_render_texture(
                texture,
                "UI layers that are not a single-sample sampled Rgba8UnormSrgb texture",
            )?;
        }
        self.changed_inputs.ui_layers = Some(render_host::Replace(layers));
        Ok(())
    }

    /// Offers the device textures of the render textures the UI draws read, replacing the earlier
    /// offer. The overlay binds them for the frames the viewer renders next: a texture of an id
    /// the overlay reads is sampled after the frame's own offscreen operations, in the same
    /// submission, so what those wrote is what the UI shows. An id with no offered texture, or
    /// whose texture has no storage yet, draws as transparent black, and a texture no longer
    /// offered is let go of when the next frame stages the overlay again.
    pub fn show_ui_textures(
        &mut self,
        targets: Vec<worldrunner_render_scene::simulation::UiTarget>,
    ) {
        self.changed_inputs.ui_targets = Some(targets);
    }

    /// Runs once on the main thread, on the event loop `start` made and on the device it made, if
    /// it made one, which another user such as a player's offscreen work may share. A start that
    /// made no device leaves the viewer to make its own. The window's surface is checked against
    /// that device's adapter when it is made.
    ///
    /// # Errors
    /// Fails with [`ViewerError::SharedSurface`] when the adapter cannot present to the window, or
    /// with a missing-feature error when the scene needs a feature the device lacks.
    pub fn run(
        self,
        start: crate::ViewerStart,
        driver: &mut impl RetainedDriver,
    ) -> Result<(), ViewerError> {
        self.run_with_activity(
            driver,
            crate::activity::ActivityGuard::begin,
            |host, driver| crate::app::run_retained(host, driver, start),
        )
    }

    pub(crate) fn run_with_activity<G>(
        self,
        driver: &mut dyn RetainedDriver,
        begin: impl FnOnce(&str) -> G,
        run: impl FnOnce(Self, &mut dyn RetainedDriver) -> Result<(), ViewerError>,
    ) -> Result<(), ViewerError> {
        let _activity = begin(self.options.activity_reason.as_ref());
        run(self, driver)
    }
}
