//! `play <snake|pong|breakout>`: plays an original game in a window.
//! `play --player <data directory>`: starts a built Unity player's scene, in a window that draws
//! its 3D objects when `--size`, `--capture` or `--key` is given, in a windowless host that writes
//! the frames `--screen` names, and with no viewer otherwise.
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use worldrunner_play::Game;
use worldrunner_play::PlayerLaunch;
use worldrunner_play::PlayerWindow;
use worldrunner_play::ScheduledKey;
use worldrunner_play::ScheduledPointer;
use worldrunner_play::StandInLook;
use worldrunner_play::SuppliedGlobal;
use worldrunner_play::TargetRead;
use worldrunner_play::key_code;
use worldrunner_play::play_game_window;
use worldrunner_play::play_player_windowless;
use worldrunner_play::prepare;
use worldrunner_play::prepare_player;
use worldrunner_play::run_player;
use worldrunner_world_simulation::{PointerButton, PointerEvent};

#[cfg(test)]
mod player_font_tests;
mod update_timings;

/// The window a player opens in when `--size` is not given.
const WINDOW_SIZE: [u32; 2] = [1920, 1080];

const USAGE: &str = "usage: play <snake|pong|breakout> [--size WxH] [--frames N] [--fixed-dt MS]
            [--key FRAME:KEY:down|up]... [--capture FRAME:FILE.png]... [--font FILE.ttf] [--seed N]
            [--move FRAME X Y]... [--button FRAME:BUTTON:down|up]... [--click FRAME X Y]... [--wheel FRAME DX DY]...
       play shader-census <player data directory> [texture property]...
       play compute-census <player data directory>
       play --player <player data directory> [--scene FILE] [--frames N] [--fixed-dt MS]
            [--size WxH] [--key FRAME:KEY:down|up]... [--capture FRAME:FILE.png]... [--arg VALUE]...
            [--move FRAME X Y]... [--button FRAME:BUTTON:down|up]... [--click FRAME X Y]... [--wheel FRAME DX DY]...
            [--session SOCKET] [--screen FRAME:FILE.png]... [--stand-ins declared|magenta]
            [--report-each-frame] [--update-phase-timers] [--trace-lifecycle SCRIPT] [--global NAME=v0,v1,v2,v3]...
            [--player-font NAME=FILE]... [--read-target FRAME:RECORD:FILE.png]... [--plugins DIRECTORY]...";

#[derive(Default)]
struct Arguments {
    game: Option<Game>,
    size: Option<[u32; 2]>,
    frames: Option<u64>,
    fixed_dt: Option<Duration>,
    keys: Vec<ScheduledKey>,
    pointer_events: Vec<ScheduledPointer>,
    captures: Vec<(u64, PathBuf)>,
    /// The frames of a windowless player run whose image is written, and the files.
    screens: Vec<(u64, PathBuf)>,
    /// The reads of a record's target that `--read-target` asks for, in the order given.
    reads: Vec<TargetRead>,
    font: Option<PathBuf>,
    /// Extra native plugin directories for a player, in the order given.
    plugins: Vec<PathBuf>,
    /// Exact-name font files supplied to a built player, in the order given.
    player_fonts: Vec<(String, PathBuf)>,
    seed: Option<i32>,
    player: Option<PathBuf>,
    session_socket: Option<PathBuf>,
    scene: Option<String>,
    /// The globals `--global` supplies for the run, in the order given.
    globals: Vec<SuppliedGlobal>,
    /// How the stand-in textures look: `--stand-ins`.
    stand_ins: StandInLook,
    /// Whether `--report-each-frame` was given.
    report_each_frame: bool,
    update_phase_timers: bool,
    /// A host-only exact full script-type filter for managed lifecycle rows.
    lifecycle_trace: Option<String>,
    /// The player's command line after its executable path, in the order given.
    command_line: Vec<String>,
}

impl Arguments {
    fn player_windowed(&self) -> bool {
        self.session_socket.is_none()
            && self.screens.is_empty()
            && self.reads.is_empty()
            && (self.size.is_some() || !self.keys.is_empty() || !self.captures.is_empty())
    }

    fn check_update_timings(&self) -> Result<(), String> {
        if self.update_phase_timers && (self.player.is_none() || !self.player_windowed()) {
            return Err("--update-phase-timers requires a windowed --player run".into());
        }
        Ok(())
    }
}

fn number<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("{what} `{text}` is not a number"))
}

/// `FRAME:KEY:down|up`, with KEY a key name such as `w`, `space` or `arrowup`.
fn key(text: &str) -> Result<ScheduledKey, String> {
    let [frame, key, state] = text.split(':').collect::<Vec<_>>()[..] else {
        return Err(format!("--key `{text}` is not FRAME:KEY:down|up"));
    };
    let Some(code) = key_code(key) else {
        return Err(format!("--key `{text}`: the engine has no key `{key}`"));
    };
    let pressed = match state {
        "down" => true,
        "up" => false,
        _ => return Err(format!("--key `{text}`: the state is down or up")),
    };
    Ok(ScheduledKey {
        frame: number(frame, "--key frame")?,
        code,
        pressed,
    })
}

fn pointer_move(option: &str, frame: u64, x: f64, y: f64) -> Result<ScheduledPointer, String> {
    if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
        return Err(format!(
            "{option} coordinates must be finite nonnegative client pixels"
        ));
    }
    Ok(ScheduledPointer {
        frame,
        event: PointerEvent::Moved([x, y]),
    })
}

/// `FRAME:BUTTON:down|up`, with BUTTON `left`, `middle` or `right`.
fn button(text: &str) -> Result<ScheduledPointer, String> {
    let [frame, button, state] = text.split(':').collect::<Vec<_>>()[..] else {
        return Err(format!("--button `{text}` is not FRAME:BUTTON:down|up"));
    };
    let button = match button {
        "left" => PointerButton::Left,
        "middle" => PointerButton::Middle,
        "right" => PointerButton::Right,
        _ => return Err(format!("--button `{text}`: unknown button `{button}`")),
    };
    let pressed = match state {
        "down" => true,
        "up" => false,
        _ => return Err(format!("--button `{text}`: the state is down or up")),
    };
    Ok(ScheduledPointer {
        frame: number(frame, "--button frame")?,
        event: PointerEvent::Button { button, pressed },
    })
}

fn click(frame: u64, x: f64, y: f64) -> Result<[ScheduledPointer; 3], String> {
    let movement = pointer_move("--click", frame, x, y)?;
    let release = frame
        .checked_add(1)
        .ok_or("--click frame is out of range")?;
    Ok([
        movement,
        ScheduledPointer {
            frame,
            event: PointerEvent::Button {
                button: PointerButton::Left,
                pressed: true,
            },
        },
        ScheduledPointer {
            frame: release,
            event: PointerEvent::Button {
                button: PointerButton::Left,
                pressed: false,
            },
        },
    ])
}

fn wheel(frame: u64, dx: f64, dy: f64) -> Result<ScheduledPointer, String> {
    if !dx.is_finite() || !dy.is_finite() {
        return Err("--wheel deltas must be finite line units".into());
    }
    Ok(ScheduledPointer {
        frame,
        event: PointerEvent::Wheel(worldrunner_world_simulation::PointerWheel::Lines([dx, dy])),
    })
}

fn frame_file(option: &str, value: &str) -> Result<(u64, PathBuf), String> {
    let (frame, file) = value
        .split_once(':')
        .ok_or_else(|| format!("{option} `{value}` is not FRAME:FILE"))?;
    Ok((number(frame, &format!("{option} frame"))?, file.into()))
}

fn option(arguments: &mut Arguments, name: &str, value: &str) -> Result<(), String> {
    match name {
        "--size" => {
            let (width, height) = value
                .split_once('x')
                .ok_or_else(|| format!("--size `{value}` is not WxH"))?;
            arguments.size = Some([
                number(width, "--size width")?,
                number(height, "--size height")?,
            ]);
        }
        "--frames" => arguments.frames = Some(number(value, "--frames")?),
        "--fixed-dt" => {
            arguments.fixed_dt = Some(Duration::from_secs_f64(
                number::<f64>(value, "--fixed-dt")? / 1000.,
            ));
        }
        "--key" => arguments.keys.push(key(value)?),
        "--button" => arguments.pointer_events.push(button(value)?),
        "--capture" => arguments.captures.push(frame_file("--capture", value)?),
        "--screen" => arguments.screens.push(frame_file("--screen", value)?),
        "--read-target" => {
            let read = TargetRead::parse(value)
                .and_then(|read| read.check_new(&arguments.reads).map(|()| read))
                .map_err(|reason| format!("--read-target `{value}`: {reason}"))?;
            arguments.reads.push(read);
        }
        "--font" => arguments.font = Some(value.into()),
        "--player-font" => {
            let (name, path) = player_font(value)?;
            if arguments.player_fonts.iter().any(|(held, _)| held == &name) {
                return Err(format!("--player-font `{value}`: {name} is given twice"));
            }
            arguments.player_fonts.push((name, path));
        }
        "--plugins" => arguments.plugins.push(value.into()),
        "--seed" => arguments.seed = Some(number(value, "--seed")?),
        "--player" => arguments.player = Some(value.into()),
        "--session" => arguments.session_socket = Some(value.into()),
        "--scene" => arguments.scene = Some(value.to_owned()),
        "--stand-ins" => {
            arguments.stand_ins = StandInLook::from_name(value)
                .ok_or_else(|| format!("--stand-ins `{value}` is declared or magenta"))?;
        }
        "--global" => option_global(arguments, value)?,
        "--trace-lifecycle" => {
            if value.trim().is_empty() {
                return Err("--trace-lifecycle needs a full script type".into());
            }
            arguments.lifecycle_trace = Some(value.to_owned());
        }
        "--arg" => arguments.command_line.push(value.to_owned()),
        _ => return Err(format!("unknown option {name}")),
    }
    Ok(())
}

fn option_global(arguments: &mut Arguments, value: &str) -> Result<(), String> {
    let global =
        SuppliedGlobal::parse(value).map_err(|reason| format!("--global `{value}`: {reason}"))?;
    if arguments
        .globals
        .iter()
        .any(|held| held.name() == global.name())
    {
        return Err(format!(
            "--global `{value}`: {} is given twice",
            global.name()
        ));
    }
    arguments.globals.push(global);
    Ok(())
}

fn player_font(value: &str) -> Result<(String, PathBuf), String> {
    let (name, path) = value
        .split_once('=')
        .ok_or_else(|| format!("--player-font `{value}` is not NAME=FILE"))?;
    if name.trim().is_empty() || name.chars().any(char::is_control) {
        return Err(format!(
            "--player-font `{value}` needs a nonempty font name"
        ));
    }
    if path.trim().is_empty() {
        return Err(format!("--player-font `{value}` needs a file path"));
    }
    Ok((name.to_owned(), PathBuf::from(path)))
}

fn parse_pointer(
    option: &str,
    args: &mut impl Iterator<Item = String>,
    events: &mut Vec<ScheduledPointer>,
) -> Result<(), String> {
    let (first, second) = if option == "--wheel" {
        ("DX", "DY")
    } else {
        ("X", "Y")
    };
    let mut next = || {
        args.next()
            .ok_or_else(|| format!("{option} needs FRAME {first} {second}"))
    };
    let frame = number(&next()?, &format!("{option} frame"))?;
    let x = number(&next()?, &format!("{option} {first}"))?;
    let y = number(&next()?, &format!("{option} {second}"))?;
    match option {
        "--move" => events.push(pointer_move(option, frame, x, y)?),
        "--click" => events.extend(click(frame, x, y)?),
        "--wheel" => events.push(wheel(frame, x, y)?),
        _ => unreachable!("not a pointer option"),
    }
    Ok(())
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Arguments, String> {
    let mut arguments = Arguments::default();
    while let Some(arg) = args.next() {
        if arg == "--report-each-frame" {
            arguments.report_each_frame = true;
        } else if arg == "--update-phase-timers" {
            arguments.update_phase_timers = true;
        } else if matches!(arg.as_str(), "--move" | "--click" | "--wheel") {
            parse_pointer(&arg, &mut args, &mut arguments.pointer_events)?;
        } else if arg.starts_with("--") {
            let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
            option(&mut arguments, &arg, &value)?;
        } else if arguments.game.is_none() {
            arguments.game = Some(arg.parse().map_err(|error| format!("{error}"))?);
        } else {
            return Err(format!("unexpected argument {arg}"));
        }
    }
    Ok(arguments)
}

/// Pointer events also open a player window, but do not by themselves enable timers.
fn player_is_windowed(arguments: &Arguments) -> bool {
    arguments.player_windowed()
        || (arguments.session_socket.is_none()
            && !arguments.pointer_events.is_empty()
            && arguments.screens.is_empty()
            && arguments.reads.is_empty())
}

struct PlayerRun<'a> {
    data: &'a std::path::Path,
    arguments: &'a Arguments,
    origin: std::time::Instant,
    /// The screen the player reads as its own; `None` when nothing displays or reads it.
    screen: Option<[u32; 2]>,
    dt: Duration,
    windowed: bool,
}

impl PlayerRun<'_> {
    /// Builds the run's launch, preparing the player.
    fn prepare(&self, scene: &str) -> Result<worldrunner_play::PreparedPlayer, String> {
        let launch = PlayerLaunch {
            arguments: &self.arguments.command_line,
            screen: self.screen,
            plugins: &self.arguments.plugins,
            player_fonts: &self.arguments.player_fonts,
            globals: &self.arguments.globals,
            stand_ins: self.arguments.stand_ins,
            report_each_frame: self.arguments.report_each_frame,
            update_phase_timers: self.arguments.update_phase_timers,
            lifecycle_trace: self.arguments.lifecycle_trace.as_deref(),
            read_targets: &self.arguments.reads,
            seed: self.arguments.seed,
        };
        worldrunner_play::startup::measure("prepare_player", || {
            prepare_player(self.data, scene, launch).map_err(|error| error.to_string())
        })
    }

    fn window(
        &self,
        frames: Option<u64>,
        requested: &[(u64, PathBuf)],
        fixed_dt: Option<Duration>,
    ) -> PlayerWindow {
        PlayerWindow {
            title: format!("Disunity: {}", self.data.display()),
            size: self.screen.unwrap_or(WINDOW_SIZE),
            fixed_dt,
            max_frames: frames,
            capture_frames: BTreeSet::new(),
            capture_files: requested.to_vec(),
            keys: self.arguments.keys.clone(),
            pointer_events: self.arguments.pointer_events.clone(),
        }
    }

    fn run(&self, prepared: &worldrunner_play::PreparedPlayer) -> Result<(), String> {
        if let Some(path) = &self.arguments.session_socket {
            return self.session(prepared, path);
        }
        if !self.arguments.screens.is_empty() {
            let window = self.window(
                Some(self.arguments.frames.unwrap_or(1)),
                &self.arguments.screens,
                Some(self.dt),
            );
            return play_player_windowless(prepared, &window)
                .map(drop)
                .map_err(|error| error.to_string());
        }
        if self.windowed {
            return self.windowed_run(prepared);
        }
        run_player(prepared, self.arguments.frames.unwrap_or(1), self.dt)
            .map_err(|error| error.to_string())
    }

    fn session(
        &self,
        prepared: &worldrunner_play::PreparedPlayer,
        path: &std::path::Path,
    ) -> Result<(), String> {
        let session_window = self.window(None, &self.arguments.captures, self.arguments.fixed_dt);
        worldrunner_play::play_player_windowless_session(prepared, &session_window, path, self.dt)
            .map(drop)
            .map_err(|error| error.to_string())
    }

    fn windowed_run(&self, prepared: &worldrunner_play::PreparedPlayer) -> Result<(), String> {
        let _profile = if self.arguments.update_phase_timers {
            Some(update_timings::begin()?)
        } else {
            None
        };
        let window = self.window(
            self.arguments.frames,
            &self.arguments.captures,
            self.arguments.fixed_dt,
        );
        worldrunner_play::play_player_window_from(prepared, &window, self.origin)
            .map(drop)
            .map_err(|error| error.to_string())
    }
}

fn launch_screen(arguments: &Arguments) -> Option<[u32; 2]> {
    (arguments.session_socket.is_some()
        || arguments.player_windowed()
        || !arguments.pointer_events.is_empty()
        || !arguments.screens.is_empty()
        || !arguments.reads.is_empty())
    .then_some(arguments.size.unwrap_or(WINDOW_SIZE))
}

/// Starts a player's scene, `level0` unless `--scene` names another. `--session` gives the
/// socket client control of the windowless player. Otherwise, with `--size`,
/// `--capture` or `--key` it plays in a window like an original game; with `--screen` it plays
/// the same driver in a windowless host, at `--size` (else the window's default) with no display,
/// for `--frames` frames (one by default) of `--fixed-dt` (60 Hz by default), and writes the
/// frame each `--screen` names: the image after that game frame, the screen the player's
/// offscreen work drew into with the game's UI over it. Otherwise it runs with no viewer for
/// `--frames` frames of the same step, which is also how `--read-target` writes its reads, at
/// `--size` (else the window's default). Each `--arg` is one argument of the player's command line,
/// after its executable path.
fn player(
    data: &std::path::Path,
    arguments: &Arguments,
    origin: std::time::Instant,
) -> Result<(), String> {
    if arguments.game.is_some() || arguments.font.is_some() {
        return Err("--player takes no game name or --font".into());
    }
    let windowed = player_is_windowed(arguments);
    if arguments.update_phase_timers && !windowed {
        return Err("--update-phase-timers requires a windowed --player run".into());
    }
    let run = PlayerRun {
        data,
        arguments,
        origin,
        screen: launch_screen(arguments),
        dt: arguments
            .fixed_dt
            .unwrap_or(Duration::from_nanos(1_000_000_000 / 60)),
        windowed,
    };
    let prepared = run.prepare(arguments.scene.as_deref().unwrap_or("level0"))?;
    run.run(&prepared)
}

/// Plays `prepared` in a window of `--size` (else `size`) and writes the requested captures.
fn play_game(
    prepared: worldrunner_play::Prepared,
    title: String,
    size: [u32; 2],
    arguments: Arguments,
) -> Result<(), String> {
    let window = PlayerWindow {
        title,
        size: arguments.size.unwrap_or(size),
        fixed_dt: arguments.fixed_dt,
        max_frames: arguments.frames,
        capture_frames: BTreeSet::new(),
        capture_files: arguments.captures,
        keys: arguments.keys,
        pointer_events: arguments.pointer_events,
    };
    play_game_window(prepared, &window)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// A screen image comes from a windowless player run.
fn check_screens(arguments: &Arguments) -> Result<(), String> {
    if arguments.screens.is_empty() {
        return Ok(());
    }
    if arguments.player.is_none() {
        return Err("--screen applies only to --player".into());
    }
    if !arguments.keys.is_empty()
        || !arguments.pointer_events.is_empty()
        || !arguments.captures.is_empty()
    {
        return Err(
            "--screen writes from a windowless run, which takes no --key, --move, --button, --click, --wheel or --capture".into(),
        );
    }
    Ok(())
}

fn check_session_mode(arguments: &Arguments) -> Result<(), String> {
    if arguments.session_socket.is_none() {
        return Ok(());
    }
    if arguments.player.is_none() {
        return Err("--session requires --player".into());
    }
    if !arguments.screens.is_empty() || !arguments.reads.is_empty() {
        return Err("--session cannot be combined with --screen or --read-target".into());
    }
    Ok(())
}

/// Native plugin directories apply to a player's imports; an original game has none.
fn check_plugins(arguments: &Arguments) -> Result<(), String> {
    if arguments.player.is_none() && !arguments.plugins.is_empty() {
        return Err("--plugins applies only to --player".into());
    }
    Ok(())
}

fn check_player_fonts(arguments: &Arguments) -> Result<(), String> {
    if arguments.player.is_none() && !arguments.player_fonts.is_empty() {
        return Err("--player-font applies only to --player".into());
    }
    Ok(())
}

/// `--global` values start the offscreen work of a player's frames, in a window and headless
/// alike, so it needs a player.
fn check_globals(arguments: &Arguments) -> Result<(), String> {
    if !arguments.globals.is_empty() && arguments.player.is_none() {
        return Err("--global applies only to --player".into());
    }
    Ok(())
}

/// A read of a record's target comes from a headless player run that plays its frame.
fn check_reads(arguments: &Arguments) -> Result<(), String> {
    if arguments.reads.is_empty() {
        return Ok(());
    }
    if arguments.player.is_none() {
        return Err("--read-target applies only to --player".into());
    }
    if !arguments.keys.is_empty()
        || !arguments.pointer_events.is_empty()
        || !arguments.captures.is_empty()
        || !arguments.screens.is_empty()
    {
        return Err(
            "--read-target reads from a headless run, which takes no --screen, --key, --move, --button, --click, --wheel or --capture"
                .into(),
        );
    }
    TargetRead::check_frames(&arguments.reads, arguments.frames.unwrap_or(1))
}

fn play(arguments: Arguments, origin: std::time::Instant) -> Result<(), String> {
    check_session_mode(&arguments)?;
    arguments.check_update_timings()?;
    check_plugins(&arguments)?;
    check_screens(&arguments)?;
    check_reads(&arguments)?;
    check_player_fonts(&arguments)?;
    check_globals(&arguments)?;
    check_pointer_scripts(&arguments)?;
    if let Some(data) = arguments.player.clone() {
        return player(&data, &arguments, origin);
    }
    let game = arguments.game.ok_or("name a game")?;
    let prepared = prepare(game, arguments.font.as_deref(), arguments.seed)
        .map_err(|error| error.to_string())?;
    play_game(
        prepared,
        format!("Disunity: {}", game.name()),
        [960, 540],
        arguments,
    )
}

fn check_pointer_scripts(arguments: &Arguments) -> Result<(), String> {
    let session = arguments.player.is_some() && arguments.session_socket.is_some();
    if !session
        && let Some(frames) = arguments.frames
        && let Some(event) = arguments
            .pointer_events
            .iter()
            .find(|event| event.frame >= frames)
    {
        return Err(format!(
            "pointer event at frame {} is outside --frames {frames}",
            event.frame
        ));
    }
    let size = arguments.size.unwrap_or(WINDOW_SIZE);
    for event in &arguments.pointer_events {
        if let PointerEvent::Moved([x, y]) = event.event
            && (x >= f64::from(size[0]) || y >= f64::from(size[1]))
        {
            return Err(format!(
                "pointer position ({x},{y}) is outside the {}x{} client",
                size[0], size[1]
            ));
        }
    }
    Ok(())
}

/// `play shader-census <player data directory>`: loads every shader of the player through the
/// offscreen adapter's loader and prints counts.
fn shader_census(directory: &str, properties: &[String]) -> ExitCode {
    match worldrunner_play::offscreen::shader_census(std::path::Path::new(directory)) {
        Ok(census) => {
            println!(
                "{} shader objects, {} loaded with {} passes, failed by error: {:?}",
                census.shaders, census.loaded, census.passes, census.failed
            );
            println!(
                "{} loaded shaders have no pass with a LightMode tag; passes by LightMode: {:?}",
                census.shaders_without_light_mode, census.light_modes
            );
            for property in properties {
                println!(
                    "{property}: shaders by declared default {:?}",
                    census.declared_defaults.get(property)
                );
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// `play compute-census <player data directory>`: builds every compute kernel variant of the
/// player on the headless player's device and prints counts.
fn compute_census(directory: &str) -> ExitCode {
    match worldrunner_play::compute_census(std::path::Path::new(directory)) {
        Ok((device, census)) => {
            println!(
                "{} compute shader objects, {} kernel variants, {} built as compute programs on {device}, \
                 left out by cause: {:?}",
                census.shaders, census.variants, census.programs, census.failed
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let origin = std::time::Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [command, directory] = args.as_slice()
        && command == "compute-census"
    {
        return compute_census(directory);
    }
    if let [command, directory, properties @ ..] = args.as_slice()
        && command == "shader-census"
    {
        return shader_census(directory, properties);
    }
    match parse(std::env::args().skip(1)).and_then(|arguments| play(arguments, origin)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "main_read_target_tests.rs"]
mod read_target_tests;
