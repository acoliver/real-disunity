use super::*;
use std::{cell::RefCell, rc::Rc};
use worldrunner_scene_viewer::entry_observation::{
    ColorTarget, Observation, PassEntry, PassSlot, Record, Recording, observe,
};

const TERRAIN_MIP_SHADER: &str = "
struct Material { tint: vec4<f32> }
struct Draw { place: vec4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var albedo: texture_2d<f32>;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position.xy * draw.place.xy + draw.place.zw, position.z, 1.0);
    out.uv = uv;
    return out;
}
@fragment fn fs_pattern(in: VOut) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(in.position.xy);
    if pixel.x % 2u == 0u && pixel.y % 2u == 0u { return material.tint; }
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}
@fragment fn fs_lod1(in: VOut) -> @location(0) vec4<f32> {
    return textureLoad(albedo, vec2<i32>(in.uv * 4.0), 1) * material.tint;
}
@fragment fn fs_lod1_second(in: VOut) -> @location(0) vec4<f32> {
    return textureLoad(albedo, vec2<i32>(in.uv * 4.0), 1) * material.tint;
}
@fragment fn fs_lod0(in: VOut) -> @location(0) vec4<f32> {
    return textureLoad(albedo, vec2<i32>(in.uv * 4.0), 0) * material.tint;
}
@fragment fn fs_base(in: VOut) -> @location(0) vec4<f32> {
    let base_texel = vec2<i32>(in.uv * 4.0) * vec2<i32>(2);
    return textureLoad(albedo, base_texel, 0) * material.tint;
}";

/// `_Tint`, `_Place` and the albedo texture with no sampler: the fixture's texture passes read
/// exact texels with `textureLoad`, so their modules bind the texture and no sampler, and every
/// declared parameter must be in the module's binding table.
fn texel_load_parameters() -> worldrunner_unity_serialized::shader_parameters::VariantParameters {
    use worldrunner_unity_serialized::shader_parameters::ResourceKind;
    let mut parameters = worldrunner_render_program::unity::synthetic::shaders::albedo_parameters();
    parameters
        .bindings
        .retain(|binding| !matches!(binding.kind, ResourceKind::Sampler { .. }));
    for binding in &mut parameters.bindings {
        if let ResourceKind::Texture { sampler, .. } = &mut binding.kind {
            *sampler = None;
        }
    }
    parameters
}

fn terrain_mip_shader() -> worldrunner_render_program::unity::synthetic::SyntheticShader {
    use worldrunner_render_program::unity::synthetic::shaders::{
        POSITION_AND_UV, no_cull, tint_parameters, variant,
    };
    use worldrunner_render_program::unity::synthetic::{PassSpec, shader};

    let passes = [
        "fs_pattern",
        "fs_lod1",
        "fs_lod0",
        "fs_base",
        "fs_lod1_second",
    ]
    .map(|entry| {
        let parameters = if entry == "fs_pattern" {
            tint_parameters()
        } else {
            texel_load_parameters()
        };
        let mut program = variant(&[], TERRAIN_MIP_SHADER, entry, parameters);
        program.channels = POSITION_AND_UV.to_vec();
        PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants: vec![program],
        }
    });
    no_cull(shader(&[], &passes))
}

fn terrain_mip_fixture(file: &str) -> (tempfile::TempDir, PathBuf) {
    use crate::shader_fixture::{SHADER_FILE, executable_shader};
    const MIP_SHADER: i64 = 7113;
    let resources = serde_json::json!({
        "entries": [{"path": "fixture/terrain-mip", "class": "Material", "asset": 1}],
        "assets": [
            {"type": "Shader", "name": "fixture/terrain-mip-shader", "render_queue": 2000,
             "pass_count": 5, "pass_names": ["", "", "", "", ""], "subshader_count": 1,
             "tags": [], "fallback": "", "file": SHADER_FILE, "path_id": MIP_SHADER},
            {"type": "Material", "name": "fixture/terrain-mip", "shader": 0,
             "render_queue": 2000, "keywords": [], "tags": [], "disabled_passes": [],
             "floats": [], "ints": [], "colors": [], "textures": []}
        ]
    });
    stage_fixture(
        file,
        &resources,
        vec![executable_shader(MIP_SHADER, &terrain_mip_shader())],
    )
}

// The witnesses hold linear values: a level-1 box average of one red-252 texel in every 2x2 block
// is 63, and the base texel is 252. The screen is sRGB, so the composed capture shows them encoded:
// 63 as 136 and 252 as 254.
const FIRST_MIP_ON_SCREEN: [u8; 4] = [136, 0, 0, 255];
const SECOND_MIP_ON_SCREEN: [u8; 4] = [0, 0, 136, 255];
const SECOND_BASE_ON_SCREEN: [u8; 4] = [0, 0, 254, 255];

fn run_terrain_mip_fixture(file: &str) -> (Vec<Capture>, Observation) {
    let (stage, request) = terrain_mip_fixture(file);
    run_stack_fixture(&stage, request, false, &[0, 1])
}

#[test]
fn retained_terrain_mip_history_is_visible_in_raw_and_load_composed_witnesses() {
    let _turn = fixture_turn();
    let (captures, trace) = run_terrain_mip_fixture("retained-terrain-mips.fixture");
    let composed = capture_of(&captures, 0);
    assert_mip_pixels(composed);
    let transaction = recordings(&trace, 0);
    let draws: Vec<_> = transaction
        .iter()
        .filter_map(|event| match event {
            Recording::Draw {
                color_targets,
                entry,
                ..
            } => Some((color_targets, *entry)),
            _ => None,
        })
        .collect();
    assert_raw_witness_entries(&draws);
}

fn assert_mip_pixels(composed: &Capture) {
    assert_eq!(
        composed.pixel(16, 32),
        FIRST_MIP_ON_SCREEN,
        "first generated mip witness"
    );
    assert_eq!(
        composed.pixel(48, 32),
        SECOND_MIP_ON_SCREEN,
        "second generated mip witness"
    );
    assert_eq!(
        composed.pixel(32, 32),
        [255, 0, 255, 255],
        "untouched sentinel"
    );
}

fn assert_raw_witness_entries(draws: &[(&Vec<ColorTarget>, Option<PassEntry>)]) {
    let raw_entries: Vec<_> = draws
        .iter()
        .filter_map(|(targets, entry)| {
            targets
                .contains(&ColorTarget {
                    extent: [4, 4],
                    levels: 1,
                })
                .then_some(*entry)
        })
        .collect();
    assert_eq!(
        raw_entries.len(),
        2,
        "both raw witnesses belong to the capture ticket"
    );
    assert!(
        raw_entries.iter().all(Option::is_some),
        "raw witnesses use authored entries"
    );
    assert_ne!(
        raw_entries[0], raw_entries[1],
        "each source version has its own authored entry"
    );
    let source_entries: Vec<_> = draws
        .iter()
        .filter_map(|(targets, entry)| targets.contains(&INTERMEDIATE).then_some(*entry))
        .collect();
    assert_eq!(
        source_entries.len(),
        2,
        "the retained source is rewritten twice"
    );
}

#[test]
fn retained_terrain_mip_negative_controls_discriminate_the_second_read() {
    let _turn = fixture_turn();
    for file in [
        "retained-terrain-mips-no-second-generation.fixture",
        "retained-terrain-mips-base-only.fixture",
    ] {
        let (captures, trace) = run_terrain_mip_fixture(file);
        let capture = capture_of(&captures, 0);
        assert_eq!(
            capture.pixel(16, 32),
            FIRST_MIP_ON_SCREEN,
            "{file} preserves the first grab"
        );
        assert_eq!(
            capture.pixel(32, 32),
            [255, 0, 255, 255],
            "{file} preserves the sentinel"
        );
        let expected_second = if file.contains("no-second-generation") {
            FIRST_MIP_ON_SCREEN
        } else {
            SECOND_BASE_ON_SCREEN
        };
        assert_eq!(
            capture.pixel(48, 32),
            expected_second,
            "{file} second witness"
        );
        assert!(trace.captures[0].ticket.is_complete());
        assert!(
            !recordings(&trace, 0).is_empty(),
            "{file} must bind evidence to its ticket"
        );
    }
}

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];
// Only the intermediate has a mip chain. The grab matches its base extent for an exact copy.
const INTERMEDIATE: ColorTarget = ColorTarget {
    extent: [8, 8],
    levels: 4,
};
const UI_SCRATCH: ColorTarget = ColorTarget {
    extent: [SIZE, SIZE],
    levels: 1,
};
const MARKER_ENTRY: PassEntry = PassEntry::nth(PassSlot::GameProgram, 2);
/// The UI run's vertices are screen pixels, so a new screen width moves the overlay's. Their upload into the buffer
/// the run already has comes before the marker.
const RESIZED_MARKER_ENTRY: PassEntry = PassEntry::nth(PassSlot::GameProgram, 3);
const OPAQUE: PassEntry = PassEntry::new(PassSlot::Opaque);

fn camera_fixture(stock: bool) -> (tempfile::TempDir, PathBuf) {
    use crate::shader_fixture::{SHADER_FILE, executable_shader};
    use worldrunner_render_program::unity::synthetic::shaders::{
        POSITION_AND_UV, TINT, camera_pass_reading, camera_passes,
    };
    const MARKER: i64 = 7103;
    const OVERLAY: i64 = 7104;
    let overlay = TINT.replace(
        "position.xy * draw.place.xy",
        "(uv * 2.0 - 1.0) * draw.place.xy",
    );
    let overlay = camera_pass_reading(&overlay, &POSITION_AND_UV);
    let file = if stock {
        "retained-camera-stock.fixture"
    } else {
        "retained-camera-stack.fixture"
    };
    let resources = serde_json::json!({
        "entries": [
            {"path": "fixture/camera-marker", "class": "Material", "asset": 1},
            {"path": "fixture/camera-overlay", "class": "Material", "asset": 3}
        ],
        "assets": [
            {"type": "Shader", "name": "fixture/camera-marker-shader", "render_queue": 2000,
             "pass_count": 2, "pass_names": ["", ""], "subshader_count": 1,
             "tags": [], "fallback": "", "file": SHADER_FILE, "path_id": MARKER},
            {"type": "Material", "name": "fixture/camera-marker", "shader": 0,
             "render_queue": 2000, "keywords": [], "tags": [], "disabled_passes": [],
             "floats": [], "ints": [], "colors": [], "textures": []},
            {"type": "Shader", "name": "fixture/camera-overlay-shader", "render_queue": 3000,
             "pass_count": 1, "pass_names": [""], "subshader_count": 1,
             "tags": [], "fallback": "", "file": SHADER_FILE, "path_id": OVERLAY},
            {"type": "Material", "name": "fixture/camera-overlay", "shader": 2,
             "render_queue": 3000, "keywords": [], "tags": [], "disabled_passes": [],
             "floats": [], "ints": [], "colors": [], "textures": []}
        ]
    });
    stage_fixture(
        file,
        &resources,
        vec![
            executable_shader(MARKER, &camera_passes()),
            executable_shader(OVERLAY, &overlay),
        ],
    )
}

fn recordings(observation: &Observation, index: usize) -> Vec<Recording> {
    let capture = &observation.captures[index];
    assert!(capture.ticket.is_complete());
    observation
        .recordings
        .iter()
        .filter(|r| r.frame.same_transaction(&capture.frame))
        .map(|r| r.recording.clone())
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum CameraRouteError {
    ContextFreeMarker,
    MissingMarker,
    RepeatedMarker,
    WrongEntry,
    WrongOrder,
}

fn camera_route(recordings: &[Recording], expected: PassEntry) -> Result<(), CameraRouteError> {
    if recordings.iter().any(|event| {
        matches!(event, Recording::Draw { color_targets, entry: None, .. }
            if color_targets.contains(&INTERMEDIATE))
    }) {
        return Err(CameraRouteError::ContextFreeMarker);
    }
    let mut marker = recordings
        .iter()
        .enumerate()
        .filter_map(|(index, event)| match event {
            Recording::Draw {
                color_targets,
                entry,
                ..
            } if color_targets.contains(&INTERMEDIATE) => Some((index, *entry)),
            _ => None,
        });
    let (draw, entry) = marker.next().ok_or(CameraRouteError::MissingMarker)?;
    if marker.next().is_some() {
        return Err(CameraRouteError::RepeatedMarker);
    }
    if entry != Some(expected) {
        return Err(CameraRouteError::WrongEntry);
    }
    let consumer = recordings
        .iter()
        .position(|event| *event == Recording::Entry(OPAQUE));
    match consumer {
        Some(consumer) if draw < consumer => Ok(()),
        _ => Err(CameraRouteError::WrongOrder),
    }
}

fn assert_camera_route(recordings: &[Recording]) {
    assert_marker_at(recordings, MARKER_ENTRY);
}

fn assert_marker_at(recordings: &[Recording], expected: PassEntry) {
    assert_eq!(camera_route(recordings, expected), Ok(()), "{recordings:?}");
}

fn draw_count(recordings: &[Recording]) -> usize {
    recordings
        .iter()
        .filter(|event| matches!(event, Recording::Draw { .. }))
        .count()
}

fn assert_pixels(capture: &Capture, marker: [u8; 3]) {
    assert_eq!(
        capture.rgb(capture.width / 2, capture.height / 2),
        marker,
        "frame {}",
        capture.frame
    );
    assert_eq!(
        capture.rgb(capture.width / 2 - 16, capture.height / 2 - 8),
        GREEN,
        "overlay in frame {}",
        capture.frame
    );
}

fn run_stack(resize: bool) -> (Vec<Capture>, Observation) {
    let (stage, request) = camera_fixture(false);
    run_stack_fixture(&stage, request, resize, &[0, 1, 2, 3, 4])
}

fn run_stack_fixture(
    stage: &tempfile::TempDir,
    request: PathBuf,
    resize: bool,
    frames: &[u64],
) -> (Vec<Capture>, Observation) {
    checked_captures(run_held_stack(stage, request, resize, frames, None))
}

/// Which capture's finished readback the fixture keeps back.
#[derive(Clone, Copy, PartialEq)]
enum Hold {
    /// The one before the last, while its frame is drawn.
    Earlier,
    /// The last one, through shutdown.
    Last,
}

impl Hold {
    fn frame(self, last: u64) -> u64 {
        match self {
            Self::Earlier => last - 1,
            Self::Last => last,
        }
    }
}

/// What the window script had done when it last ran.
#[derive(Clone, Debug, Default)]
struct Progress {
    advanced: u64,
    pending: Vec<u64>,
}

/// The player's driver, with the script's progress readable while the run borrows it.
struct Watched<'a> {
    driver: &'a mut PlayerRetainedDriver,
    progress: Rc<RefCell<Progress>>,
}

impl Watched<'_> {
    fn note(&self) {
        *self.progress.borrow_mut() = Progress {
            advanced: self.driver.script.advanced(),
            pending: self.driver.script.pending_frames(),
        };
    }
}

impl RetainedDriver for Watched<'_> {
    fn update(&mut self, host: &mut RetainedHost, tick: &RetainedTick) -> Result<(), String> {
        let result = self.driver.update(host, tick);
        self.note();
        result
    }

    fn render_thread_drain(&mut self, drain: worldrunner_scene_viewer::RenderDrain) {
        self.driver.render_thread_drain(drain);
    }

    fn render_clock(&self) -> Option<worldrunner_scene_viewer::RenderClock> {
        self.driver.render_clock()
    }

    fn event(
        &mut self,
        host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        let result = self.driver.event(host, event);
        self.note();
        result
    }
}

fn draw_stack_frame(
    run: &mut worldrunner_scene_viewer::WindowlessRetained<'_>,
    authority: &SubmissionAuthority,
    deadline: Instant,
    frame: u64,
) {
    let before = authority.submitted_serial();
    while !run.frame_settled().unwrap() {
        assert!(Instant::now() < deadline, "frame {frame} was not submitted");
        std::thread::yield_now();
    }
    let serial = before + 1;
    assert_eq!(
        authority.submitted_serial(),
        serial,
        "one enqueue for frame {frame}"
    );
    while !authority.settled_through(serial) {
        run.poll_settled().unwrap();
        assert!(Instant::now() < deadline, "frame {frame} did not complete");
        std::thread::yield_now();
    }
    if !run.is_closed() {
        run.poll().unwrap();
    }
}

/// Waits, drawing nothing, until the script has played `frame` and holds no capture. While one is
/// outstanding the script holds the game, so a frame drawn then would play no game frame.
fn wait_for_script(
    run: &mut worldrunner_scene_viewer::WindowlessRetained<'_>,
    progress: &RefCell<Progress>,
    deadline: Instant,
    frame: u64,
) {
    while progress.borrow().advanced <= frame || !progress.borrow().pending.is_empty() {
        assert!(
            Instant::now() < deadline,
            "the script did not finish frame {frame}: {:?}",
            progress.borrow()
        );
        run.poll_settled().unwrap();
        std::thread::yield_now();
    }
}

/// Draws `frame` and waits for the script, keeping back the frame's readback as `held` asks.
fn play_stack_frame(
    run: &mut worldrunner_scene_viewer::WindowlessRetained<'_>,
    authority: &SubmissionAuthority,
    progress: &RefCell<Progress>,
    deadline: Instant,
    frame: u64,
    held: Option<Hold>,
) {
    if held.is_some() {
        run.hold_capture_readback(true).unwrap();
    }
    draw_stack_frame(run, authority, deadline, frame);
    if held.is_some() {
        assert_eq!(progress.borrow().pending, [frame], "not held");
    }
    if held == Some(Hold::Earlier) {
        run.hold_capture_readback(false).unwrap();
    }
    // The last readback stays held through shutdown, so nothing can wait for it.
    if held != Some(Hold::Last) {
        wait_for_script(run, progress, deadline, frame);
    }
}

/// A stack run that has shut down, before its captures are read.
struct StackRun {
    driver: PlayerRetainedDriver,
    authority: SubmissionAuthority,
    observation: Observation,
    last: u64,
    at_shutdown: Progress,
}

fn run_held_stack(
    stage: &tempfile::TempDir,
    request: PathBuf,
    resize: bool,
    frames: &[u64],
    hold: Option<Hold>,
) -> StackRun {
    let last = *frames.last().unwrap();
    let mut settings = window(frames);
    settings.max_frames = Some(last + 1);
    let data = stage.path().join("player-data");
    std::fs::create_dir(&data).unwrap();
    std::fs::rename(stage.path().join("Resources"), data.join("Resources")).unwrap();
    let (viewer, mut driver, (gpu, authority)) = start_prepared_fixture(request, &data, &settings);
    driver.terminal_frame = Some(last);
    let progress = Rc::new(RefCell::new(Progress::default()));
    let mut at_shutdown = Progress::default();
    let observation = observe(|| {
        let mut watched = Watched {
            driver: &mut driver,
            progress: Rc::clone(&progress),
        };
        let mut run = viewer.windowless(&mut watched, Some(gpu)).unwrap();
        let deadline = Instant::now() + Duration::from_mins(1);
        for frame in 0..=last {
            let active = hold.filter(|hold| hold.frame(last) == frame);
            play_stack_frame(&mut run, &authority, &progress, deadline, frame, active);
            if resize && frame == 0 {
                run.resize([SIZE * 2, SIZE]).unwrap();
            }
        }
        // Shutdown cancels what is still pending, so read it first.
        at_shutdown = progress.borrow().clone();
        run.shutdown().unwrap();
    });
    StackRun {
        driver,
        authority,
        observation,
        last,
        at_shutdown,
    }
}

fn checked_captures(run: StackRun) -> (Vec<Capture>, Observation) {
    let StackRun {
        mut driver,
        authority,
        observation,
        last,
        at_shutdown,
    } = run;
    let report = driver.gpu.report();
    assert!(report.errors.is_empty(), "GPU errors: {:?}", report.errors);
    assert!(
        report.failures.is_empty(),
        "GPU refusals: {:?}",
        report.failures
    );
    assert_eq!(report.refused_works, 0, "GPU work refusals");
    assert!(
        report.pixel_reads_refused.is_empty(),
        "pixel read refusals: {:?}",
        report.pixel_reads_refused
    );
    let captures = driver
        .script
        .finish()
        .unwrap_or_else(|error| panic!("{error}; before shutdown: {at_shutdown:?}"));
    let terminal = driver
        .script
        .take_terminal_captures()
        .pop()
        .unwrap_or_else(|| panic!("no capture of frame {last}; before shutdown: {at_shutdown:?}"))
        .terminal;
    assert_eq!(terminal.frame, last);
    assert_eq!(
        observation.captures.len(),
        captures.len(),
        "before shutdown: {at_shutdown:?}"
    );
    assert!(
        observation
            .captures
            .last()
            .unwrap()
            .ticket
            .same_callback_owner(&terminal.ticket)
    );
    for (i, capture) in observation.captures.iter().enumerate() {
        assert!(capture.frame.authority().same_authority(&authority));
        assert!(authority.settled_through(capture.serial));
        if i > 0 {
            assert_eq!(capture.serial, observation.captures[i - 1].serial + 1);
        }
    }
    (captures, observation)
}

#[test]
fn retained_camera_stack_records_authored_entry_once_in_the_composed_submission() {
    let _turn = fixture_turn();
    let (captures, trace) = run_stack(false);
    for (frame, marker) in [(0, RED), (1, BLUE)] {
        assert_pixels(capture_of(&captures, frame), marker);
    }
    for index in [0, 1] {
        let events = recordings(&trace, index);
        assert_eq!(
            draw_count(&events),
            3,
            "marker, screen sample and atlas: {events:?}"
        );
        assert_camera_route(&events);
    }
}

#[test]
fn retained_camera_stack_distinguishes_same_frame_and_prior_frame_reads_and_idle_screen() {
    let _turn = fixture_turn();
    let (captures, trace) = run_stack(false);
    for (frame, marker) in [(0, RED), (1, BLUE), (2, BLUE), (3, BLUE), (4, YELLOW)] {
        assert_pixels(capture_of(&captures, frame), marker);
    }
    assert_eq!(
        draw_count(&recordings(&trace, 2)),
        2,
        "prior frame sample and atlas"
    );
    assert_eq!(
        draw_count(&recordings(&trace, 3)),
        1,
        "only atlas while idle"
    );
    assert_camera_route(&recordings(&trace, 1));
}

#[test]
fn retained_camera_stack_replaces_the_screen_after_resize() {
    let _turn = fixture_turn();
    let (captures, trace) = run_stack(true);
    let first = capture_of(&captures, 0);
    let replacement = capture_of(&captures, 1);
    assert_eq!((first.width, replacement.width), (SIZE, SIZE * 2));
    assert_pixels(first, RED);
    assert_pixels(replacement, BLUE);
    assert_marker_at(&recordings(&trace, 1), RESIZED_MARKER_ENTRY);
}

#[test]
fn a_late_earlier_capture_does_not_cost_the_last_frame_its_capture() {
    let _turn = fixture_turn();
    let (stage, request) = camera_fixture(false);
    let run = run_held_stack(&stage, request, true, &[0, 1, 2, 3, 4], Some(Hold::Earlier));
    let (captures, _) = checked_captures(run);
    assert_pixels(capture_of(&captures, 4), YELLOW);
}

#[test]
fn shutdown_reports_a_last_capture_still_in_readback() {
    let _turn = fixture_turn();
    let (stage, request) = camera_fixture(false);
    let mut run = run_held_stack(&stage, request, true, &[0, 1, 2, 3, 4], Some(Hold::Last));
    assert_eq!(run.at_shutdown.advanced, 5, "{:?}", run.at_shutdown);
    assert_eq!(run.at_shutdown.pending, [4], "{:?}", run.at_shutdown);
    let error = run.driver.script.finish().unwrap_err().to_string();
    assert!(error.contains("frame 4 cancelled at shutdown"), "{error}");
}

#[test]
fn retained_camera_stack_records_offscreen_work_alongside_stock_scene() {
    let _turn = fixture_turn();
    let (stage, request) = camera_fixture(true);
    let (viewer, mut driver, gpu) = start_prepared_fixture(request, stage.path(), &window(&[0, 3]));
    let trace = observe(|| {
        run_frames(viewer, &mut driver, gpu);
    });
    assert!(driver.gpu.drawn_screen().is_none());
    let captures = driver.script.finish().unwrap();
    let first = capture_of(&captures, 0);
    let idle = capture_of(&captures, 3);
    assert_eq!(first.rgb(16, 24), GREEN);
    assert_eq!(
        first.pixels, idle.pixels,
        "stock and overlay survive offscreen draw"
    );
    let active = recordings(&trace, 0);
    let idle = recordings(&trace, 1);
    // The scratch depth/stencil clear adds one game entry before the UI draw in either frame.
    assert_stock_draws(
        &active,
        &[
            (MARKER_ENTRY, INTERMEDIATE),
            (PassEntry::nth(PassSlot::GameProgram, 6), UI_SCRATCH),
        ],
    );
    assert_stock_draws(
        &idle,
        &[(PassEntry::nth(PassSlot::GameProgram, 4), UI_SCRATCH)],
    );
    assert_camera_route(&active);
}

fn assert_stock_draws(recordings: &[Recording], expected: &[(PassEntry, ColorTarget)]) {
    let draws: Vec<_> = recordings
        .iter()
        .filter_map(|event| match event {
            Recording::Draw {
                entry,
                color_targets,
                ..
            } => Some((*entry, color_targets.as_slice())),
            _ => None,
        })
        .collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(entry, target)| (Some(*entry), std::slice::from_ref(target)))
        .collect();
    assert_eq!(draws, expected, "{recordings:?}");
}

#[test]
fn authored_resize_reuses_the_flushed_writer_on_the_new_screen_and_idle() {
    use crate::gpu_player::authored_flush_tests::marker_resources;
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = marker_resources(stage.path(), "resize");
    let (viewer, mut driver, (gpu, authority)) =
        start_prepared_fixture(request, stage.path(), &window(&[0, 1, 2, 3]));
    let progress = Rc::new(RefCell::new(Progress::default()));
    let trace = observe(|| {
        let mut watched = Watched {
            driver: &mut driver,
            progress: Rc::clone(&progress),
        };
        let mut run = viewer.windowless(&mut watched, Some(gpu)).unwrap();
        let deadline = Instant::now() + Duration::from_mins(1);
        for (frame, submissions) in (0..).zip([2, 1, 2, 1]) {
            let before = authority.submitted_serial();
            while !run.frame_settled().unwrap() {
                run.poll().unwrap();
                assert!(Instant::now() < deadline, "frame {frame} did not submit");
            }
            assert_eq!(authority.submitted_serial(), before + submissions);
            while !authority.settled_through(before + submissions) {
                run.poll_settled().unwrap();
                assert!(Instant::now() < deadline, "frame {frame} did not settle");
            }
            wait_for_script(&mut run, &progress, deadline, frame);
            if frame == 0 {
                run.resize([SIZE * 2, SIZE]).unwrap();
            }
        }
        run.shutdown().unwrap();
    });
    let captures = driver.script.finish().unwrap();
    assert_authored_resize(&captures, &trace);
}

fn assert_authored_resize(captures: &[Capture], trace: &Observation) {
    let center = |frame| {
        let image = capture_of(captures, frame);
        image.rgb(image.width / 2, image.height / 2)
    };
    assert_eq!(center(0), RED);
    assert_ne!(
        center(1),
        RED,
        "resize cannot inherit the retired screen's readiness"
    );
    assert_eq!(capture_of(captures, 2).width, SIZE * 2);
    assert_eq!(center(2), BLUE);
    assert_eq!(center(3), BLUE);
    let draws: Vec<_> = trace
        .recordings
        .iter()
        .filter(|r| {
            matches!(r.recording,
        Recording::Draw { workload, .. } if workload.stage.name == "offscreen list")
        })
        .collect();
    assert_eq!(draws.len(), 2);
    assert!(!draws[0].frame.same_transaction(&draws[1].frame));
    assert_resized_draws(draws, trace);
}

fn assert_resized_draws(draws: Vec<&Record>, trace: &Observation) {
    for draw in draws {
        assert!(
            matches!(draw.recording, Recording::Draw { entry: Some(entry), .. } if entry.slot() == PassSlot::GameProgram)
        );
        assert_eq!(
            draw.frame.status(),
            worldrunner_render_gpu::submission::TransactionStatus::Submitted
        );
        assert!(trace.captures.iter().all(|capture| {
            capture.ticket.is_complete() && !capture.frame.same_transaction(&draw.frame)
        }));
    }
}
