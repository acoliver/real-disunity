//! Plays a built player's scene in the scene viewer's retained path, which draws 3D objects.
//!
//! Each update advances the game, reads the mesh renderers its frame shows and turns them into
//! retained edits (see [`SceneTables`]). From the first frame that shows a mesh object the
//! viewer follows the game's camera, sent again whenever its pose or lens changes. Before then
//! the window's pointer and keys orbit the opening view ([`OrbitNavigation`]); keys always reach the
//! game's `Input`. Screen-space UI uses the
//! engine overlay; ordinary 2D scene quads remain outside this retained path.

#[cfg(test)]
#[path = "retained_budget_tests.rs"]
mod budget_tests;
#[path = "retained_driver/capture_offer.rs"]
mod capture_offer;
#[cfg(feature = "test-support")]
#[path = "retained_driver/display_capture.rs"]
pub(crate) mod display_capture;
#[cfg(feature = "test-support")]
#[path = "retained_driver/paired_capture.rs"]
mod paired_capture;
#[cfg(test)]
#[path = "viewer_budget_tests.rs"]
mod viewer_budget_tests;
#[cfg(feature = "test-support")]
pub use paired_capture::{PairedCaptureEvidence, play_player_windowless_paired_diagnostic};
#[path = "retained_driver/scene_frame.rs"]
mod scene_frame;
#[path = "retained_driver/step.rs"]
mod step;
#[cfg(feature = "test-support")]
pub use display_capture::{
    DisplayCaptureEvidence, DisplayCompositeReceipt, DisplayDeliveredEvidence,
    DisplayDeliveryState, DisplayOfferEvidence, DisplayOfferState, DisplayStagesEvidence,
    DisplaySubmittedEvidence,
};
#[cfg(test)]
#[path = "retained_gpu_tests.rs"]
mod gpu_tests;
#[cfg(test)]
#[path = "retained_legacy_text_tests.rs"]
mod legacy_text_tests;
#[cfg(test)]
#[path = "retained_screen_tests.rs"]
mod retained_screen_tests;
#[cfg(test)]
#[path = "screen_run_tests.rs"]
pub(crate) mod screen_run_tests;
#[cfg(test)]
#[path = "retained_ui_tests.rs"]
pub(crate) mod ui_tests;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use worldrunner_camera::CameraState;
use worldrunner_disunity_runtime::DisunityHost;
use worldrunner_render_plan::{
    SceneCamera, SceneMesh, SceneTexture, SceneValidationError, simulation::SpriteTextures,
};
#[cfg(feature = "test-support")]
use worldrunner_render_program::unity::offscreen::producer::{CheckedProducer, ProducerRefusal};
use worldrunner_render_program::{offscreen::PendingOffscreen, unity::offscreen::PendingImage};
use worldrunner_render_scene::CameraPose;
use worldrunner_scene_viewer::cpu_profile::CpuProfile;
use worldrunner_scene_viewer::{
    CapturePoolPolicy, FrameProfile, OrbitNavigation, PresentMode, PresentationBudgetPolicy,
    RenderClock, RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick,
    RetainedUpdate, SharedGpu, ViewerError, ViewerOptions, ViewerStart, WindowMode, WindowSizeUnit,
};
use worldrunner_world_simulation::ui::presentation::UiPresentation;

#[cfg(feature = "test-support")]
use crate::offscreen::{AdaptProducerError, AuthoredProducerRequest};
use crate::{
    PlayError, PreparedPlayer,
    camera_start::CameraStart,
    driver::{Capture, FIRST_COVERAGE_TEXTURE},
    gpu_device::{SharedDevice, headless_shared_gpu},
    gpu_player::PlayerGpu,
    player::{report_times, window_gpu},
    player_meshes::PlayerMeshes,
    player_textures::PlayerTextures,
    player_ui::{PlayerUi, Screen},
    scene_census::{SubstitutionCensus, WhiteReason},
    scene_light::{CameraPublication, FrameCamera, LEFT_HANDED, SceneLighting},
    scene_tables::{FrameContent, SceneTables, Skipped},
    scene_transform::orbit_limits,
    window_script::{CaptureCheck, CheckedCapture, ScheduledPointer, WindowScript},
};

/// One key press or release, delivered to the game before it advances to game frame `frame`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduledKey {
    pub frame: u64,
    pub code: u16,
    pub pressed: bool,
}

/// How a player window runs.
#[derive(Clone, Debug)]
pub struct PlayerWindow {
    pub title: String,
    pub size: [u32; 2],
    /// A fixed game step per game frame, in place of the time the window took.
    pub fixed_dt: Option<Duration>,
    /// The window closes after the game advances this many frames.
    pub max_frames: Option<u64>,
    /// The game frames whose image is kept as a [`Capture`]: the frame presented after the game
    /// advanced to that frame, with that frame's UI.
    pub capture_frames: BTreeSet<u64>,
    /// Files each written with the image of its game frame as soon as that capture is delivered,
    /// so a run that stops later keeps the frames it reached. A frame named here is captured as
    /// well, and the run fails when one of these files was not written.
    pub capture_files: Vec<(u64, PathBuf)>,
    pub keys: Vec<ScheduledKey>,
    pub pointer_events: Vec<ScheduledPointer>,
}

impl PlayerWindow {
    /// Checks that the window plays every frame it is asked to capture, before anything starts.
    ///
    /// # Errors
    /// Fails naming the first capture frame that `max_frames` does not reach.
    pub fn validate(&self) -> Result<(), PlayError> {
        crate::window_script::validate_pointer_events(&self.pointer_events, self.max_frames)
            .map_err(PlayError::Invalid)?;
        match (self.max_frames, self.captured_frames().last()) {
            (Some(max), Some(frame)) if *frame >= max => Err(PlayError::Invalid(format!(
                "screen frame {frame} is not among the {max} frames the run plays"
            ))),
            _ => Ok(()),
        }
    }

    /// Every game frame the window keeps as a [`Capture`]: `capture_frames` and the frames of
    /// `capture_files`.
    pub(crate) fn captured_frames(&self) -> BTreeSet<u64> {
        let files = self.capture_files.iter().map(|(frame, _)| *frame);
        self.capture_frames.iter().copied().chain(files).collect()
    }
}

/// Raw game screen staging from one submitted retained offscreen packet.
/// The ticket identifies the submission that fills the image. Enqueue does not guarantee GPU
/// completion; keep the ticket with the image and check completion before mapping it.
pub struct TerminalCapture {
    pub frame: u64,
    pub ticket: worldrunner_render_gpu::flight::CompletionTicket,
    pub image: worldrunner_render_program::unity::offscreen::PendingImage,
}

/// What the selected authored-producer check established for the original terminal submission.
#[cfg(feature = "test-support")]
#[derive(Debug)]
pub enum AuthoredProducerOutcome {
    /// The renderer checked the selected producer against the admitted operations.
    Checked(CheckedProducer),
    /// Play could not locate or adapt the selected writer in the original host work.
    AdaptRefused(AdaptProducerError),
    /// The renderer could not prove the selected writer in the admitted operations.
    ProducerRefused(ProducerRefusal),
    /// The selected capture did not carry an observation result.
    MissingObservation,
    /// The selected producer observation had not settled when the capture was released.
    UnsettledObservation,
}

/// How long a windowless run may go without a frame submitted, and how long a capture may take to
/// arrive. A software adapter draws a large frame in seconds; a run past this is stuck.
const STALL_LIMIT: Duration = Duration::from_mins(5);

/// Boots the player, shows its scene in a window until the window closes or `max_frames` game
/// frames are advanced, and returns the captured frames. The window does the player's offscreen
/// work as a headless run does: a script's synchronous GPU flush, such as a
/// `Texture2D.ReadPixels` after a `Graphics.Blit`, is answered, and each update's offscreen work
/// runs on the viewer's own device, in the viewer's frame.
///
/// # Errors
/// Fails naming the reason when the window asks for a frame it never plays, when the viewer's
/// device cannot be had, and when the scene cannot start or the window fails.
pub fn play_player_window(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
) -> Result<Vec<Capture>, PlayError> {
    play_player_window_from(prepared, window, Instant::now())
}

/// Runs the built player and measures startup relative to `origin`.
///
/// # Errors
/// As [`play_player_window`].
pub fn play_player_window_from(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    origin: Instant,
) -> Result<Vec<Capture>, PlayError> {
    window.validate()?;
    let mut start = crate::startup::measure("viewer_start", ViewerStart::new)
        .map_err(|error| PlayError::Invalid(format!("the viewer cannot start: {error}")))?;
    let options = viewer_options(window);
    let gpu = crate::startup::measure("window_gpu", || {
        window_gpu(
            &prepared.data,
            &prepared.gpu,
            &mut SharedDevice {
                gpu: start.gpu(),
                options: &options,
            },
        )
    })?;
    let (viewer, mut driver) = start_window(prepared, window, options, gpu)?;
    CpuProfile::start_updates();
    driver.launch_start = Some(origin);
    let ran = viewer
        .run(start, &mut driver)
        .map_err(|error| PlayError::Invalid(error.to_string()));
    finish(driver, ran)
}

/// [`play_player_window`] with no window and no display: the same driver runs on a windowless
/// retained host, at the window's size, one update at a time, and the run needs nothing a screen
/// provides. Frame N of a capture is the image after game frame N with the UI of that frame over
/// the game's screen. A capture of a frame no work had drawn the game's screen by is an error.
/// The viewer renders at a fixed time, so a frame does not depend on the wall clock.
///
/// # Errors
/// As [`play_player_window`], and when the run makes no progress for five minutes, or a capture of
/// a frame arrives after no work drew the game's screen.
pub fn play_player_windowless(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
) -> Result<Vec<Capture>, PlayError> {
    play_player_windowless_inner(
        prepared,
        window,
        None,
        #[cfg(feature = "test-support")]
        None,
    )
    .map(|run| run.captures)
}

/// Runs the original selected windowless capture with ordered top-first points: suspect, then control.
///
/// # Errors
/// Returns the ordinary run errors or an error if the selected mapped display capture and its
/// original offscreen offer cannot be joined.
#[cfg(feature = "test-support")]
pub fn play_player_windowless_display_diagnostic(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    frame: u64,
    points: [[u32; 2]; 2],
) -> Result<(Vec<Capture>, TerminalCapture, DisplayCaptureEvidence), PlayError> {
    let mut run = play_player_windowless_inner(
        prepared,
        window,
        Some(frame),
        Some(WindowlessDiagnostic::Display(points)),
    )?;
    let (terminal, display) = run.take_display(frame)?;
    Ok((run.captures, terminal, display))
}

/// Runs a windowless play and returns the terminal GPU submission for one selected frame.
///
/// # Errors
/// As [`play_player_windowless`], and if `frame` is not captured or its terminal packet is not
/// submitted.
pub fn play_player_windowless_terminal(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    frame: u64,
) -> Result<(Vec<Capture>, TerminalCapture), PlayError> {
    let run = play_player_windowless_inner(
        prepared,
        window,
        Some(frame),
        #[cfg(feature = "test-support")]
        None,
    )?;
    let terminal = run.terminal.ok_or_else(|| missing_terminal(frame))?;
    Ok((run.captures, terminal.terminal))
}

/// Runs the ordinary windowless captures and checks an authored producer on `frame`.
/// `request` selects work from that captured frame's original host snapshot.
/// The outcome is released with the original terminal capture after its receipt is enqueued.
/// This does not guarantee GPU completion.
///
/// # Errors
/// Returns the ordinary terminal capture errors.
#[cfg(feature = "test-support")]
pub fn play_player_windowless_authored_producer(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    frame: u64,
    request: &AuthoredProducerRequest,
) -> Result<(Vec<Capture>, TerminalCapture, AuthoredProducerOutcome), PlayError> {
    let run = play_player_windowless_inner(
        prepared,
        window,
        Some(frame),
        Some(WindowlessDiagnostic::Producer(request)),
    )?;
    let original = run
        .terminal
        .map(|capture| (capture.terminal, capture.producer));
    capture_offer::finalize_selected_capture(run.captures, Ok(original), frame)
}

fn missing_terminal(frame: u64) -> PlayError {
    PlayError::Invalid(format!(
        "terminal capture for frame {frame} was not delivered"
    ))
}

struct WindowlessCaptures {
    captures: Vec<Capture>,
    terminal: Option<CheckedCapture>,
    #[cfg(feature = "test-support")]
    display: Option<DisplayCaptureEvidence>,
    #[cfg(feature = "test-support")]
    paired_device: Option<wgpu::Device>,
}

#[cfg(feature = "test-support")]
impl WindowlessCaptures {
    fn take_display(
        &mut self,
        frame: u64,
    ) -> Result<(TerminalCapture, DisplayCaptureEvidence), PlayError> {
        let terminal = self
            .terminal
            .take()
            .ok_or_else(|| missing_terminal(frame))?;
        let display = self.display.take().ok_or_else(|| {
            PlayError::Invalid(format!(
                "display diagnostic for frame {frame} was not delivered"
            ))
        })?;
        Ok((terminal.terminal, display))
    }
}

#[cfg(feature = "test-support")]
#[derive(Clone, Copy)]
enum WindowlessDiagnostic<'a> {
    Display([[u32; 2]; 2]),
    Paired([[u32; 2]; 2]),
    Producer(&'a AuthoredProducerRequest),
}

fn play_player_windowless_inner(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    terminal_frame: Option<u64>,
    #[cfg(feature = "test-support")] diagnostic: Option<WindowlessDiagnostic<'_>>,
) -> Result<WindowlessCaptures, PlayError> {
    window.validate()?;
    if let Some(frame) = terminal_frame
        && !window.captured_frames().contains(&frame)
    {
        return Err(PlayError::Invalid(format!(
            "terminal frame {frame} is not among the window's captured frames"
        )));
    }
    let (viewer, mut driver, shared) = start_windowless(prepared, window)?;
    driver.terminal_frame = terminal_frame;
    #[cfg(feature = "test-support")]
    match diagnostic {
        Some(WindowlessDiagnostic::Display(points) | WindowlessDiagnostic::Paired(points)) => {
            driver.display_request = Some(crate::window_script::DisplayRequest {
                points,
                extent: window.size,
            });
        }
        Some(WindowlessDiagnostic::Producer(request)) => {
            driver.producer_request = Some(request.clone());
        }
        None => {}
    }
    driver.write_frames();
    let ran = run_windowless(viewer, &mut driver, shared);
    let terminal = driver
        .script
        .take_terminal_captures()
        .into_iter()
        .find(|capture| Some(capture.terminal.frame) == terminal_frame);
    #[cfg(feature = "test-support")]
    let display = driver.script.take_display_evidence();
    #[cfg(feature = "test-support")]
    let paired_device = matches!(diagnostic, Some(WindowlessDiagnostic::Paired(_)))
        .then(|| driver.gpu.capture_device());
    finish(driver, ran).map(|captures| WindowlessCaptures {
        captures,
        terminal,
        #[cfg(feature = "test-support")]
        display,
        #[cfg(feature = "test-support")]
        paired_device,
    })
}

/// Runs the windowless session until the script closes it.
fn run_windowless(
    viewer: RetainedHost,
    driver: &mut PlayerRetainedDriver,
    gpu: SharedGpu,
) -> Result<(), PlayError> {
    let failed = |error: ViewerError| PlayError::Invalid(error.to_string());
    let mut run = viewer
        .windowless(driver, Some(gpu))
        .map_err(|error| PlayError::Invalid(format!("the viewer cannot start: {error}")))?;
    let mut progress = Instant::now();
    while !run.is_closed() {
        if run.frame().map_err(failed)? {
            progress = Instant::now();
        } else if progress.elapsed() > STALL_LIMIT {
            return Err(PlayError::Invalid(format!(
                "the run submitted no frame in {} s",
                STALL_LIMIT.as_secs()
            )));
        } else {
            std::thread::yield_now();
        }
        if !run.is_closed() {
            run.poll().map_err(failed)?;
        }
    }
    Ok(())
}

/// Formats a viewer configuration error, naming the actual limit and required bytes on a budget
/// refusal.
fn viewer_budget_error(what: &str, error: ViewerError) -> PlayError {
    match error {
        ViewerError::Configuration(
            worldrunner_render_gpu::configuration::ConfigurationError::Budget { required, budget },
        ) => PlayError::Invalid(format!(
            "{what}: the viewer's budget is {budget} bytes and the scene requires {required}"
        )),
        other => PlayError::Invalid(other.to_string()),
    }
}

/// Reports what the run did, then gives its captures or the reason it failed.
pub(crate) fn finish(
    mut driver: PlayerRetainedDriver,
    ran: Result<(), PlayError>,
) -> Result<Vec<Capture>, PlayError> {
    if ran.is_ok() {
        eprintln!("[player] ran {} frames", driver.script.advanced());
    }
    report_times(driver.script.times());
    driver.report_gpu();
    ran?;
    driver.script.finish()
}

/// Starts a session run's viewer, driver and shared GPU, windowless. The caller
/// drives the windowless host until the session script quits.
pub(crate) fn start_driver_for_session(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
) -> Result<(RetainedHost, PlayerRetainedDriver, SharedGpu), PlayError> {
    // The client decides when the session ends, including for scheduled input and captures.
    let mut scheduled = window.clone();
    scheduled.max_frames = None;
    scheduled.validate()?;
    // Capture the composed UI even before the game draws a screen texture.
    start_windowless(prepared, &scheduled)
}

fn start_windowless(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
) -> Result<(RetainedHost, PlayerRetainedDriver, SharedGpu), PlayError> {
    let mut shared = headless_shared_gpu();
    let options = ViewerOptions {
        render_clock: RenderClock::Fixed(Duration::ZERO),
        ..viewer_options(window)
    };
    let gpu = window_gpu(
        &prepared.data,
        &prepared.gpu,
        &mut SharedDevice {
            gpu: &mut shared,
            options: &options,
        },
    )?;
    let (viewer, driver) = start_window(prepared, window, options, gpu)?;
    Ok((viewer, driver, shared))
}

/// Boots the host, loads the scene and makes the viewer and the driver that plays it. `gpu`
/// answers the scene's GPU flushes from the first one, so it is installed before the scene loads.
fn start_window(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    mut options: ViewerOptions,
    gpu: PlayerGpu,
) -> Result<(RetainedHost, PlayerRetainedDriver), PlayError> {
    let mut host = crate::startup::boot(&prepared.config)?;
    let request = crate::player::per_run_request(&prepared.request, window.fixed_dt.is_some())?;
    let request_path = request
        .as_ref()
        .map_or(prepared.request.as_path(), tempfile::NamedTempFile::path);
    // Installed before the scene loads: a script may read a render texture back while it does.
    // The screen is the window's size from the start, so a script that draws into it while the
    // scene loads draws into a screen of that size.
    gpu.install(&mut host, true)?;
    gpu.set_screen(Some(window.size));
    crate::startup::measure("run_slice", || host.run_slice(request_path))?;
    // The first frame's lights decide whether the viewer starts with shadows, which it cannot
    // add later.
    crate::startup::measure("initial_export", || {
        host.export_presentation(window.size, FIRST_COVERAGE_TEXTURE)
    })?;
    let viewer_started = Instant::now();
    let (lighting, shadows) = SceneLighting::start(&host.presentation_lights()?, options.camera)
        .map_err(PlayError::Invalid)?;
    options.shadows = shadows;
    let scene = SceneTables::initial_scene(lighting.effects().cloned())
        .map_err(|error| scene_error("the initial scene", &error))?;
    let viewer = RetainedHost::new(scene, options)
        .map_err(|error| PlayError::Invalid(format!("the viewer cannot start: {error}")))?;
    let mut driver = PlayerRetainedDriver::new(host, window, lighting, gpu, &prepared.gpu)?;
    driver.viewer_started = Some(viewer_started);
    Ok((viewer, driver))
}

fn scene_error(what: &str, error: &SceneValidationError) -> PlayError {
    PlayError::Invalid(format!("{what} cannot be drawn: {error}"))
}

/// The presentation allocation budget a player's scene is held to: its live allocation peak plus
/// 64 MiB, rounded up to 64 MiB, and never more than 2 GiB. A game's scene decides what it needs;
/// Old World's `RomeTurn42` with its units and animals drawn needs 1,115,354,872 bytes, over the
/// viewer's fixed 1 GiB default. Above the cap the viewer still refuses the configuration.
pub(crate) const PRESENTATION_BUDGET: PresentationBudgetPolicy =
    PresentationBudgetPolicy::Derived {
        headroom_bytes: 64 << 20,
        granularity_bytes: 64 << 20,
        cap_bytes: Some(2 << 30),
    };

/// The viewer's settings before the first mesh object: a view over the origin the window shows
/// until the game's own camera replaces it.
pub(crate) fn viewer_options(window: &PlayerWindow) -> ViewerOptions {
    ViewerOptions {
        activity_reason: worldrunner_scene_viewer::ActivityReason::default(),
        presentation_budget: PRESENTATION_BUDGET,
        capture_pool: CapturePoolPolicy::default(),
        window_size_unit: WindowSizeUnit::default(),
        window_mode: WindowMode::default(),
        camera_convention: LEFT_HANDED,
        ssr: None,
        title: window.title.clone(),
        size: window.size,
        pose: CameraPose {
            eye_millimeters: [0, -10_000, 5_000],
            target_millimeters: [0, 0, 0],
        },
        camera: SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 10_000_000,
        },
        orbit: orbit_limits(),
        shadows: None,
        // The window shows the game's own finished screen, so the output stage applies no curve.
        frame_profile: FrameProfile::Hdr {
            samples: 1,
            tone_map: worldrunner_scene_viewer::ToneMap::Clamp,
        },
        frames_in_flight: 2,
        gpu_timing: false,
        present_mode: PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        texture_tiers: None,
        adapter_callback: None,
        render_clock: RenderClock::default(),
        game: worldrunner_scene_viewer::GameRendering::default(),
    }
}

/// Reads the scene contents of a frame from the converted meshes and textures.
pub(super) struct Content<'a> {
    pub(super) meshes: &'a PlayerMeshes,
    pub(super) textures: &'a SpriteTextures,
    /// Which textures the managed host stored but could not convert.
    pub(super) player_textures: &'a PlayerTextures,
}

impl FrameContent for Content<'_> {
    fn mesh(&self, identity: u64) -> Option<&SceneMesh> {
        self.meshes.get(identity).map(|held| &held.mesh)
    }

    fn texture(&self, identity: u64) -> Option<&SceneTexture> {
        self.textures
            .textures
            .get(&identity)
            .map(|shared| &**shared)
    }

    fn missing_texture(&self, identity: u64) -> WhiteReason {
        if self.player_textures.conversion_failed(identity) {
            WhiteReason::ConversionFailed
        } else {
            WhiteReason::TexelsNotStored
        }
    }
}

struct ScreenOffer {
    operations: PendingOffscreen,
    image: Option<PendingImage>,
    #[cfg(feature = "test-support")]
    producer: Option<capture_offer::PendingProducer>,
}

pub(crate) struct PlayerRetainedDriver {
    pub(crate) host: DisunityHost,
    #[cfg(test)]
    drain_seen: std::sync::Arc<std::sync::Mutex<Option<bool>>>,
    accepted_base: Option<scene_frame::SceneBase>,
    launch_start: Option<Instant>,
    viewer_started: Option<Instant>,
    /// The device the window's offscreen work runs on. Declared after `host` so the host is
    /// dropped first.
    gpu: PlayerGpu,
    #[cfg(test)]
    test_frame_input: Option<crate::offscreen::tests::viewer_refusal::Pair>,
    tables: SceneTables,
    meshes: PlayerMeshes,
    player_textures: PlayerTextures,
    ui: PlayerUi,
    sprites: SpriteTextures,
    /// Whether the viewer shows the game's own screen, which it draws in place of the stock
    /// scene, so the stock scene's meshes and textures are not sent to it.
    screen_offered: bool,
    navigation: OrbitNavigation,
    lighting: SceneLighting,
    /// The game's camera the window follows.
    start: CameraStart,
    publication: CameraPublication,
    script: WindowScript,
    size: [u32; 2],
    reported: BTreeSet<u64>,
    /// Whether the GPU report is printed after every game frame, as a headless run's is.
    report_each_frame: bool,
    update_phase_timers: bool,
    /// Whether the run writes the game's own frames, as a windowless run does. Then a capture of a
    /// frame no work drew the game's screen by is an error rather than the stock scene, and a
    /// frame the GPU refuses ends the run rather than leaving the last good image to be captured.
    writes_frames: bool,
    terminal_frame: Option<u64>,
    #[cfg(feature = "test-support")]
    display_request: Option<crate::window_script::DisplayRequest>,
    #[cfg(feature = "test-support")]
    producer_request: Option<AuthoredProducerRequest>,
}

impl PlayerRetainedDriver {
    fn new(
        host: DisunityHost,
        window: &PlayerWindow,
        lighting: SceneLighting,
        gpu: PlayerGpu,
        diagnostics: &crate::gpu_player::GpuLaunch,
    ) -> Result<Self, PlayError> {
        // The opening view can be orbited until the game presents a camera, which then owns it.
        let options = viewer_options(window);
        let mut navigation = OrbitNavigation::default();
        navigation
            .start(options.pose, orbit_limits())
            .map_err(|error| PlayError::Invalid(error.to_string()))?;
        // The window's textures go to the device the player shares with the viewer.
        let player_textures = PlayerTextures::for_features(gpu.features());
        Ok(Self {
            host,
            #[cfg(test)]
            drain_seen: std::sync::Arc::new(std::sync::Mutex::new(None)),
            accepted_base: None,
            launch_start: None,
            viewer_started: None,
            gpu,
            #[cfg(test)]
            test_frame_input: None,
            tables: SceneTables::new().map_err(|error| scene_error("the tables", &error))?,
            meshes: PlayerMeshes::default(),
            player_textures,
            ui: PlayerUi::default(),
            sprites: SpriteTextures::default(),
            screen_offered: false,
            navigation,
            lighting,
            start: CameraStart::default(),
            publication: CameraPublication::new((options.pose, options.camera)),
            script: WindowScript::new(window),
            size: window.size,
            reported: BTreeSet::new(),
            report_each_frame: diagnostics.report_each_frame,
            update_phase_timers: diagnostics.update_phase_timers,
            writes_frames: false,
            terminal_frame: None,
            #[cfg(feature = "test-support")]
            display_request: None,
            #[cfg(feature = "test-support")]
            producer_request: None,
        })
    }

    /// Makes the run one that writes the game's frames: a windowless run has the viewer's stock
    /// scene in no frame it writes, and a window shows the stock scene until the game draws.
    fn write_frames(&mut self) {
        self.writes_frames = true;
    }

    /// Prints the GPU report of the run, as a headless run does when it ends, with the census of
    /// the renderers drawn white.
    fn report_gpu(&self) {
        let census = SubstitutionCensus {
            ui_game_materials: self.ui.game_material_draws().clone(),
            ..self.tables.census().clone()
        };
        self.gpu.note_retained(census);
        self.gpu.report().print(None);
    }

    /// A refused transaction cannot publish the viewer's screen or UI layers.
    fn check_refusal(&self, frame: u64) -> Result<(), PlayError> {
        self.gpu.take_refusal().map_or(Ok(()), |refusal| {
            Err(PlayError::Invalid(format!("frame {frame}: {refusal}")))
        })
    }

    /// Fails when a capture has waited for longer than a run may stall.
    fn check_waiting(&self) -> Result<(), PlayError> {
        match self.script.overdue(STALL_LIMIT) {
            Some(frame) => Err(PlayError::Invalid(format!(
                "the capture of frame {frame} did not arrive in {} s",
                STALL_LIMIT.as_secs()
            ))),
            None => Ok(()),
        }
    }

    /// Asks for the frame just shown when the script keeps it.
    fn capture(
        &mut self,
        viewer: &mut RetainedHost,
        frame: u64,
        check: Option<CaptureCheck>,
    ) -> Result<(), PlayError> {
        if let Some(frame) = self.script.due_capture()
            && self.writes_frames
            && self.gpu.drawn_screen().is_none()
        {
            return Err(PlayError::Invalid(format!(
                "no screen image after frame {frame}: no work has drawn into the screen yet"
            )));
        }
        let checked = self.terminal_frame == Some(frame);
        if checked && check.is_none() {
            return Err(PlayError::Invalid(format!(
                "terminal packet for frame {frame} was not offered"
            )));
        }
        #[cfg(feature = "test-support")]
        let display = if checked {
            self.display_request.take()
        } else {
            None
        };
        self.script.request_capture_checked(
            viewer,
            check,
            #[cfg(feature = "test-support")]
            display,
        )
    }

    pub(super) fn window_size(&self) -> [u32; 2] {
        self.size
    }

    /// The screen the UI is drawn over, on the player's device.
    pub(super) fn ui_screen(&self) -> Screen {
        Screen {
            size: self.size,
            max_texture: self.gpu.max_texture_side(),
        }
    }

    fn resize_screen(&mut self, size: [u32; 2]) {
        let size = size.map(|side| side.max(1));
        if self.size != size {
            self.lighting.allocation_changed();
        }
        self.size = size;
        // Re-ask only while a screen is still wanted: a screen taken away
        // with `set_screen(None)` stays away until it is offered again, so
        // an update whose resize changed nothing does not bring it back.
        if self.gpu.has_screen() {
            self.gpu.set_screen(Some(self.size));
        }
    }

    /// Hands the frame's offscreen work to the viewer, which runs it in its next frame, and
    /// offers the game's own frame (the screen texture) for the viewer to show in place of the
    /// stock scene. Only the selected terminal capture stages the raw screen.
    /// The offer is made every update so a texture a resize replaced or a screen taken away is
    /// withdrawn at once.
    fn show_screen(
        &mut self,
        viewer: &mut RetainedHost,
        frame: u64,
    ) -> Result<Option<CaptureCheck>, PlayError> {
        let _span = CpuProfile::span("offscreen_offer");
        self.check_refusal(frame)?;
        let offer = self.screen_offer(frame);
        self.check_refusal(frame)?;
        let check = offer?.and_then(|offer| {
            let receipt = viewer.offer_program_entries(offer.operations);
            (self.script.due_capture() == Some(frame)).then(|| {
                capture_offer::check(
                    receipt,
                    offer.image,
                    frame,
                    #[cfg(feature = "test-support")]
                    offer.producer,
                )
            })
        });
        let screen = self.gpu.game_screen();
        self.screen_offered = screen.is_some();
        viewer.show_game_screen(screen);
        viewer
            .show_ui_layers(self.gpu.ui_layers())
            .map_err(|error| PlayError::Invalid(error.to_string()))?;
        Ok(check)
    }

    fn screen_offer(&mut self, frame: u64) -> Result<Option<ScreenOffer>, PlayError> {
        let ui = self.ui.frame();
        if self.terminal_frame != Some(frame) {
            #[cfg(not(test))]
            let host = &mut self.host;
            #[cfg(test)]
            let host: &mut dyn crate::gpu_player::TestFrameHost = match &mut self.test_frame_input {
                Some(input) => input,
                None => &mut self.host,
            };
            return Ok(self
                .gpu
                .frame_for_viewer(host, ui)?
                .map(|operations| ScreenOffer {
                    operations,
                    image: None,
                    #[cfg(feature = "test-support")]
                    producer: None,
                }));
        }
        #[cfg(feature = "test-support")]
        if let Some(request) = &self.producer_request {
            let (operations, image, producer) =
                self.gpu
                    .frame_for_viewer_with_terminal_producer(&mut self.host, ui, request)?;
            return Ok(Some(ScreenOffer {
                operations,
                image: Some(image),
                producer,
            }));
        }
        let (operations, image) = self
            .gpu
            .frame_for_viewer_with_terminal(&mut self.host, ui)?;
        Ok(Some(ScreenOffer {
            operations,
            image: Some(image),
            #[cfg(feature = "test-support")]
            producer: None,
        }))
    }

    /// Offers the viewer the render textures the UI's draws read, as the player's device holds them
    /// now, and takes out the draws whose texture cannot be shown.
    pub(super) fn offer_ui_textures(&mut self, viewer: &mut RetainedHost, ui: &mut UiPresentation) {
        let offers = self.gpu.ui_offers(&self.host, ui, self.ui.gone());
        let targets = self
            .ui
            .offer_targets(ui, offers, |message| eprintln!("{message}"));
        viewer.show_ui_textures(targets);
    }

    pub(super) fn report(&mut self, skipped: &[Skipped]) {
        for skip in skipped {
            if self.reported.insert(skip.object) {
                eprintln!(
                    "object {} is left out of the window: {}",
                    skip.object, skip.reason
                );
            }
        }
    }

    /// Selects the view before offering the frame's lighting and camera to the viewer.
    pub(super) fn light_and_camera(
        &mut self,
        viewer: &mut RetainedHost,
        game: Option<CameraState>,
        mesh_count: usize,
    ) -> Result<(), PlayError> {
        let step = self.start.next(mesh_count, game.as_ref());
        if let Some(note) = step.note {
            eprintln!("{note}");
        }
        let camera = if !self.start.following() {
            let moved = self
                .navigation
                .take_moved()
                .map(|pose| (pose, self.publication.lens()));
            FrameCamera::Follow(moved)
        } else if !step.usable {
            FrameCamera::Retain
        } else {
            FrameCamera::Follow(step.start)
        };
        self.publication.offer_frame(
            &mut self.lighting,
            &self.host.presentation_lights()?,
            camera,
            self.host.presentation_render_shadows()?,
            |update| {
                let settings = matches!(&update, RetainedUpdate::Settings(_));
                viewer.apply(update).map_err(|error| {
                    if settings {
                        viewer_budget_error("the lighting update", error)
                    } else {
                        PlayError::Invalid(format!("the camera is not accepted: {error}"))
                    }
                })
            },
        )
    }
}

impl Drop for PlayerRetainedDriver {
    fn drop(&mut self) {
        if let Err(error) = self.host.unload_slice() {
            eprintln!("unloading the game failed: {error}");
        }
    }
}

impl RetainedDriver for PlayerRetainedDriver {
    fn update(&mut self, viewer: &mut RetainedHost, tick: &RetainedTick) -> Result<(), String> {
        self.step(viewer, tick).map_err(|error| error.to_string())
    }

    fn render_thread_drain(&mut self, drain: worldrunner_scene_viewer::RenderDrain) {
        #[cfg(test)]
        {
            *self.drain_seen.lock().unwrap() = Some(drain.is_attached());
        }
        self.gpu.set_render_drain(drain);
    }

    fn event(
        &mut self,
        viewer: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if matches!(
            event,
            RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. }
        ) {
            crate::update_timing::encode_counters();
            CpuProfile::complete_update();
        }
        if let Some(message) = self.publication.observe(&mut self.lighting, event, || {
            viewer.retained_camera_and_effects()
        }) {
            self.accepted_base = None;
            self.ui.invalidate_overlay();
            eprintln!("{message}");
        }
        if let RetainedEvent::Input(input) = event {
            self.navigation.accept(input, self.size);
        }
        self.script.event(&mut self.host, viewer, event)
    }
}
