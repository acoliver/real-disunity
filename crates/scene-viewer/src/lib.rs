//! Desktop and request-driven windowless presentation for a caller-owned scene.
//!
//! A GPU starts only when a run mode is requested. Geometry, materials,
//! pipelines and optional shadows remain resident across frames. The caller
//! owns scene construction, camera framing, shadow fit and input handling; this
//! host adds no asset lookup, terrain policy or command-line parsing. A caller
//! drives it through [`RetainedHost`] and [`RetainedDriver`]; [`OrbitNavigation`]
//! turns the window's pointer and keys into orbit camera poses.

mod application_paths;
pub use application_paths::{ApplicationPathError, application_root};
mod activity;
pub use activity::ActivityReason;
mod adapter;
pub use adapter::{
    AdapterCallback, AdapterClass, AdapterIdentity, AdapterMemory, AdapterMemorySource,
    FrameSettings, InitialContext, SceneContent, SceneStartCamera,
};
mod app;
mod clock;
pub mod cpu_profile;
pub use clock::RenderClock;
mod scene_content;
use scene_content::validate;
mod game_screen;
pub use game_screen::{GAME_SCREEN, GameScreen};
mod camera;
mod capture_pool;
mod navigation;
mod presentation;
pub use capture_pool::CapturePoolPolicy;
mod window_size;
pub use presentation::planning::{PresentationCapture, PresentationPlanning, plan_presentation};
pub use window_size::{DisplayInfo, WindowMode, WindowSizeUnit};
// Step 3 of the render thread work wires this to the renderer; until then only its tests build it.
#[allow(dead_code, clippy::needless_pass_by_value)]
mod render_thread;
pub use render_thread::RenderDrain;
mod renderer;
mod retained;
mod start;
pub use start::{SharedGpu, ViewerStart};
mod world_edits;
pub(crate) use retained::RenderHost;
pub use retained::{
    AudioCapture, AudioCommand, AudioError, AudioReply, AudioService, AudioServiceError,
    AudioStatus, AudioUnavailable, BusConfig, CameraContinuity, CameraShadowPolicy, CancelToken,
    CaptureJitter, CaptureOutput, CaptureRequestError, ClipHandle, CursorError, CursorGrabMode,
    DuckingDetector, DuckingRule, EnvelopeMode, ExistingVoices, FirstPresentedDrawableFailure,
    FirstPresentedDrawableOutcome, FirstPresentedDrawableRequestError, KeyCode, Listener,
    LogicalKey, MAX_HOST_TIMERS, MouseButton, NativeKeyCode, ObjectId, OffscreenOutcome,
    OffscreenReceipt, PhysicalKey, PickHit, Pitch, PlaybackOptions, RetainedCaptureObservation,
    RetainedCaptureOutcome, RetainedCaptureProducts, RetainedCaptureRecipe, RetainedCaptureSample,
    RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedInput, RetainedPickHit,
    RetainedTick, RetainedUpdate, SceneObjectEdit, SceneReplacementOutcome, TemporalHistoryReset,
    TimerError, TimerHandle, VoiceHandle, WheelDelta, WindowControlError, WindowlessRetained,
    WorkCompletion, WorkFailure, WorkQueue, WorkQueueError, WorkSubmitError, WorkTicket,
};
#[cfg(feature = "test-support")]
pub use retained::{DisplayDiagnostic, DisplayDiagnosticError, DisplayDiagnosticSignature};
pub use world_edits::{ObjectIdMap, edits_from_world_changes};

pub use camera::{OrbitCamera, OrbitLimits};
pub use navigation::OrbitNavigation;
pub use wgpu::PresentMode;
use worldrunner_render_plan::SceneCamera;
pub use worldrunner_render_post::{NativeRcasSettings, RcasDomain, ToneMap};
#[cfg(feature = "test-support")]
pub mod entry_observation {
    pub use worldrunner_render_post::{
        FrameEntries, FramePlan, PassEntry, PassSlot, entry_observation::*,
    };
}
pub use worldrunner_render_scene::compositor::FrameProfile;
pub use worldrunner_render_scene::draw::DeferredRoute;
use worldrunner_render_scene::{CameraPose, shadows::DirectionalShadowSettings};
pub use worldrunner_render_scene::{GameMaterialProgram, GameMaterialPrograms};

/// The presentation cap of a host that sets none: 1 GiB.
pub const DEFAULT_PRESENTATION_CAP_BYTES: u64 = 1 << 30;

/// Explicit caller-owned desktop presentation settings.
#[derive(Clone, Debug)]
pub struct ViewerOptions {
    /// Platform activity reason for retained runs; defaults to "Retained scene execution".
    pub activity_reason: ActivityReason,
    /// Retained recipe storage policy, shared by desktop and windowless hosts.
    pub capture_pool: CapturePoolPolicy,
    /// The most bytes the viewer may hold for presentation, or [`DEFAULT_PRESENTATION_CAP_BYTES`]
    /// when `None`. It counts frame targets, capture storage, the scene's textures, meshes, skin
    /// palette and specular cubes, environment preparation, resource edits, and generations that
    /// are still retiring. Shadow maps and other users of the device are outside it. The device's
    /// own capacity is checked separately. Zero is refused.
    pub presentation_cap_bytes: Option<u64>,
    /// Raster camera convention; use the shared right-handed default unless selected explicitly.
    pub camera_convention: worldrunner_camera::ViewConvention,
    /// Optional startup SSR override. Requires authored scene effects and HDR.
    /// Later retained settings replace the startup policy.
    pub ssr: Option<worldrunner_render_plan::SceneSsr>,
    /// Window title; no engine/game default is inserted.
    pub title: String,
    /// Unit of the initial desktop size request. Resize events remain physical.
    pub window_size_unit: WindowSizeUnit,
    /// Window placement: windowed (default), maximized or borderless fullscreen.
    pub window_mode: WindowMode,
    /// Initial window dimensions; each must be in `1..=4096`.
    pub size: [u32; 2],
    /// Initial Z-up scene-space camera pose, restored exactly by R/Home.
    pub pose: CameraPose,
    /// Projection intrinsics, independent of an optional environmental profile.
    pub camera: SceneCamera,
    /// Camera bounds; the initial pose must be within these bounds.
    pub orbit: OrbitLimits,
    /// Opt-in directional shadows with scene cascade policy and caller-owned coverage focus.
    pub shadows: Option<DirectionalShadowSettings>,
    /// HDR frame with fixed scene exposure and tone mapping; `ToneMap::Clamp` shows the scene
    /// colour unchanged.
    pub frame_profile: FrameProfile,
    /// Maximum admitted submissions, in 1..=3. Select two for interactive presentation.
    pub frames_in_flight: usize,
    /// Opt-in asynchronous GPU pass timestamps. Unsupported adapters keep rendering
    /// and report `GpuTiming::MissingFeatures`; disabled requests allocate no queries.
    pub gpu_timing: bool,
    /// Surface mode. `AutoVsync` and `AutoNoVsync` let the surface choose a supported mode; a concrete
    /// mode the surface lacks fails at startup. Default: `Fifo`. Ignored in windowless runs.
    pub present_mode: wgpu::PresentMode,
    /// Positive desired latency, default 2. wgpu clamps this hint to backend limits.
    pub desired_maximum_frame_latency: u32,
    /// Drops the top mip levels of the scene's declared reducible textures to fit a share of the
    /// adapter's device-local memory (GitHub #376). `None` uploads every texture as authored.
    pub texture_tiers: Option<worldrunner_render_scene::texture::TextureTierPolicy>,
    /// Resolves optional frame settings from the selected adapter before GPU scene preparation.
    pub adapter_callback: Option<AdapterCallback>,
    /// Shader clock, wall time by default.
    pub render_clock: RenderClock,
    /// What the game adds to the stock render: its own passes and targets, and whether the stock
    /// passes draw the scene's terrain and water. The default adds nothing.
    pub game: GameRendering,
}

/// What a game registers for a scene's declared vertex formats.
pub struct DeclaredGameRegistration {
    /// The material programs that draw the declared formats.
    pub programs: worldrunner_render_scene::GameMaterialPrograms,
    /// The deferred route the programs fill, if the game declares one.
    pub route: Option<worldrunner_render_scene::draw::DeferredRoute>,
}

/// The game callback that builds its [`DeclaredGameRegistration`] on a renderer's device.
#[derive(Clone)]
pub struct DeclaredRegistration(std::sync::Arc<dyn RegistrationCallback + Send + Sync>);

/// Inputs available while a game's declared programs and route are registered.
pub struct DeclaredRegistrationContext<'a> {
    /// The GPU device and submission authority used by the renderer.
    pub gpu: &'a worldrunner_render_scene::device::GpuContext,
    /// Resources declared for the callback's renderer generation.
    pub resources: &'a worldrunner_render_scene::compositor::GameResources,
    scene: Option<worldrunner_render_scene::compositor::GameSceneInstance>,
}

impl DeclaredRegistrationContext<'_> {
    /// Returns this renderer's scene receiver.
    pub fn scene<S: worldrunner_render_scene::compositor::GameScene>(
        &self,
    ) -> Result<std::sync::Arc<S>, worldrunner_render_post::FrameError> {
        self.scene
            .as_ref()
            .ok_or(worldrunner_render_post::FrameError::UnsupportedEffect(
                "no game scene receiver registered",
            ))?
            .scene::<S>()
    }
}

trait RegistrationCallback {
    fn register(
        &self,
        context: &DeclaredRegistrationContext<'_>,
    ) -> Result<DeclaredGameRegistration, String>;
}

impl<F> RegistrationCallback for F
where
    F: Fn(&DeclaredRegistrationContext<'_>) -> Result<DeclaredGameRegistration, String>,
{
    fn register(
        &self,
        context: &DeclaredRegistrationContext<'_>,
    ) -> Result<DeclaredGameRegistration, String> {
        self(context)
    }
}

impl DeclaredRegistration {
    pub fn new(
        register: impl Fn(&DeclaredRegistrationContext<'_>) -> Result<DeclaredGameRegistration, String>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self(std::sync::Arc::new(register))
    }

    pub fn register(
        &self,
        context: &DeclaredRegistrationContext<'_>,
    ) -> Result<DeclaredGameRegistration, String> {
        self.0.register(context)
    }
}

/// A game's additions to the stock render of a retained scene.
///
/// The viewer registers the inventoried factories on every renderer it builds, at startup and
/// after every reconfiguration, so the game's passes take part in each frame the viewer draws and
/// its persistent targets survive replacement. The viewer itself knows nothing of what they draw.
#[derive(Clone, Default)]
pub struct GameRendering {
    /// The game's feature factories and the targets they declare. A factory that draws the
    /// scene's terrain surface or water itself declares it, and the stock passes then skip it.
    pub passes: worldrunner_render_scene::compositor::GamePasses,
    /// Registers game material programs and the deferred route for each resident scene.
    pub declared: Option<DeclaredRegistration>,
}

impl std::fmt::Debug for GameRendering {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GameRendering")
            .field("passes", &self.passes)
            .field("declared", &self.declared.is_some())
            .finish()
    }
}

/// Startup, presentation or scene rendering failed.
#[derive(Debug, thiserror::Error)]
pub enum ViewerError {
    #[error("declared game registration failed: {0}")]
    DeclaredRegistration(String),
    #[error("initial content supplier failed: {0}")]
    InitialContent(String),
    #[error("initial scene is unavailable before selected-adapter startup")]
    InitialSceneUnavailable,
    #[error(transparent)]
    Capture(#[from] CaptureRequestError),
    #[error(transparent)]
    Environment(#[from] worldrunner_render_scene::sky::preparation::PreparationError),
    #[error(transparent)]
    Configuration(
        #[from]
        worldrunner_render_gpu::configuration::ConfigurationError<
            worldrunner_render_post::PostError,
        >,
    ),
    #[error("scene replacement generation {generation} is pending")]
    PendingScene { generation: u64 },
    #[error("retained preparation bound {limit} reached")]
    BackPressure { limit: usize },
    #[error("driver failed: {0}")]
    Driver(String),
    #[error(transparent)]
    Timing(#[from] worldrunner_render_post::TimingError),
    #[error(transparent)]
    Dynamic(#[from] worldrunner_render_scene::dynamic::DynamicError),
    #[error(transparent)]
    Readback(#[from] worldrunner_render_post::ReadbackError),
    #[error(transparent)]
    Post(#[from] worldrunner_render_post::PostError),
    #[error("invalid viewer options: {0}")]
    InvalidOptions(&'static str),
    #[error("the viewer does not support {0}")]
    UnsupportedScene(&'static str),
    #[error(transparent)]
    View(#[from] worldrunner_render_scene::ViewError),
    #[error(transparent)]
    EventLoop(#[from] winit::error::EventLoopError),
    #[error(transparent)]
    Window(#[from] winit::error::OsError),
    #[error(transparent)]
    Surface(#[from] wgpu::CreateSurfaceError),
    #[error("no presentation-compatible GPU adapter: {0}")]
    Adapter(#[from] wgpu::RequestAdapterError),
    #[error(
        "selected adapter backend {backend:?} is excluded by the effective instance backend mask {enabled:?}"
    )]
    SelectedBackendDisallowed {
        backend: wgpu::Backend,
        enabled: wgpu::Backends,
    },
    #[error("selected adapter backend {backend:?} was absent from presentability observations")]
    SelectedBackendMissing { backend: wgpu::Backend },
    #[error(transparent)]
    Device(#[from] worldrunner_render_scene::device::DeviceError),
    #[error("the player's offscreen work could not join the frame: {0}")]
    Offscreen(String),
    #[error(transparent)]
    OffscreenAdmission(#[from] worldrunner_render_program::offscreen::AdmissionError),
    #[error("the shared GPU adapter {adapter} cannot present to the window's surface")]
    SharedSurface { adapter: String },
    #[error("surface does not support requested present mode {0:?}")]
    UnsupportedPresentMode(wgpu::PresentMode),
    #[error("surface has no supported sRGB presentation format")]
    SurfaceFormat,
    #[error("physical surface extent {size:?} exceeds device dimension limit {device_limit}")]
    SurfaceExtent { size: [u32; 2], device_limit: u32 },
    #[error("surface validation failed")]
    SurfaceValidation,
    #[error("GPU error: {0}")]
    Gpu(String),
    #[error(transparent)]
    Schedule(#[from] worldrunner_render_post::FrameError),
    #[error(transparent)]
    Instance(#[from] worldrunner_render_scene::draw::InstanceError),
    #[error(transparent)]
    Draw(#[from] worldrunner_render_scene::draw::DrawError),
    #[error(transparent)]
    Frame(#[from] worldrunner_render_scene::frame::FrameError),
    #[error(transparent)]
    Shadow(#[from] worldrunner_render_scene::shadows::ShadowError),
}

impl ViewerError {
    /// Returns required and available bytes for a capacity refusal.
    #[must_use]
    pub fn capacity_refusal(&self) -> Option<(u64, u64)> {
        use worldrunner_render_gpu::configuration::ConfigurationError;
        fn memory(refusal: &worldrunner_render_gpu::census::MemoryRefusal) -> Option<(u64, u64)> {
            refusal
                .cause
                .is_none()
                .then_some((refusal.bytes, refusal.free))
        }
        match self {
            Self::OffscreenAdmission(
                worldrunner_render_program::offscreen::AdmissionError::Program(
                    worldrunner_render_program::error::ProgramError::Memory(refusal),
                ),
            ) => memory(refusal),
            Self::Configuration(ConfigurationError::Budget { required, budget }) => {
                Some((*required, *budget))
            }
            Self::Configuration(ConfigurationError::Memory(refusal)) => memory(refusal),
            Self::Draw(error) => error.memory_refusal().and_then(memory),
            Self::Schedule(error) => error.memory_refusal().and_then(memory),
            Self::Configuration(ConfigurationError::Allocation(error))
            | Self::Readback(worldrunner_render_post::ReadbackError::Config(error))
            | Self::Post(error) => error.memory_refusal().and_then(memory),
            Self::Shadow(error) => error.memory_refusal().and_then(memory),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;

pub use retained::DecalUpdate;

pub use retained::{
    CensusSnapshot, DrawCount, EffectEnabled, EffectStatistics, ObjectDraws, ObjectRecording,
    PassExecution, PassInstallation, ReceiverBinding, ReceiverBindings, ResourceClass,
    ResourceStatistics, RetainedFrameStatistics, SceneStatistics, ShadowStatistics, SsaoStatistics,
    StagingStatistics, TerrainGeometryStatistics, TerrainLeafIdentity, TerrainPageStatistics,
    TerrainStreamingStatistics, TextureTierPolicy, TierChoice,
};
pub use retained::{
    FrameGpuTiming, FrameTiming, GpuTiming, MAX_UNTAKEN_GPU_TIMINGS, PassEntry, PassId, PassSlot,
    PassTiming, StageId,
};
pub use retained::{
    FrameLightDiagnostics, LOCAL_LIGHT_HISTOGRAM_BINS, LocalLightDiagnostics,
    LocalLightDiagnosticsError, LocalLightFrameStatistics, LocalLightHistogram,
    LocalLightHistogramSummary, MAX_UNTAKEN_LIGHT_DIAGNOSTICS, UnmeasuredFrame,
};

#[cfg(test)]
mod capacity_refusal_tests;
