use std::time::Duration;

use super::parse;
use worldrunner_world_simulation::{PointerButton, PointerEvent};
#[test]
fn lifecycle_trace_selects_a_full_type_and_never_changes_game_arguments() {
    let arguments = parsed(&[
        "--player",
        "Game_Data",
        "--trace-lifecycle",
        "NetworkComponent",
        "--arg",
        "-userdata",
    ])
    .expect("parses");
    assert_eq!(
        arguments.lifecycle_trace.as_deref(),
        Some("NetworkComponent")
    );
    assert_eq!(arguments.command_line, ["-userdata"]);
    for value in ["", " "] {
        assert!(parsed(&["--player", "Game_Data", "--trace-lifecycle", value]).is_err());
    }
    let args = parsed(&[
        "--player",
        "Game_Data",
        "--trace-lifecycle",
        "Namespace.Type=Nested",
    ])
    .expect("full type names may contain punctuation");
    assert_eq!(
        args.lifecycle_trace.as_deref(),
        Some("Namespace.Type=Nested")
    );
}

fn parsed(args: &[&str]) -> Result<super::Arguments, String> {
    parse(args.iter().map(|arg| (*arg).to_owned()))
}

#[test]
fn a_player_run_takes_a_seed_like_a_game_run_does() {
    let player = parsed(&["--player", "Game_Data", "--seed", "7"]).expect("parses");
    assert_eq!(player.seed, Some(7));
    assert_eq!(
        player.player.as_deref(),
        Some(std::path::Path::new("Game_Data"))
    );
    // A seed reaches every launch shape of a player run: headless, window and screen.
    for extra in [
        &["--frames", "2"][..],
        &["--size", "64x64"][..],
        &["--screen", "1:out.png"][..],
    ] {
        let mut args = vec!["--player", "Game_Data", "--seed", "7"];
        args.extend_from_slice(extra);
        let arguments = parsed(&args).expect("parses");
        assert_eq!(arguments.seed, Some(7), "{extra:?}");
        super::check_globals(&arguments).expect("the run is a player run");
    }
    let game = parsed(&["snake", "--seed", "7"]).expect("parses");
    assert_eq!(game.seed, Some(7));
}

#[test]
fn a_player_run_still_takes_no_game_name_or_font() {
    let error = super::player(
        std::path::Path::new("Game_Data"),
        &parsed(&["snake", "--seed", "7"]).expect("parses"),
        std::time::Instant::now(),
    )
    .unwrap_err();
    assert_eq!(error, "--player takes no game name or --font", "{error}");
    let font = parsed(&["--font", "Arial.ttf"]).expect("parses");
    let error = super::player(
        std::path::Path::new("Game_Data"),
        &font,
        std::time::Instant::now(),
    )
    .unwrap_err();
    assert_eq!(error, "--player takes no game name or --font", "{error}");
}

#[test]
fn repeated_arg_options_keep_their_order_and_take_dashed_values() {
    let arguments = parsed(&[
        "--player",
        "Game_Data",
        "--arg",
        "-userdata",
        "--arg",
        "/saves",
        "--arg",
        "-headless",
        "--arg",
        "--flag",
        "--frames",
        "3",
    ])
    .expect("parses");
    assert_eq!(
        arguments.command_line,
        ["-userdata", "/saves", "-headless", "--flag"]
    );
    assert_eq!(arguments.frames, Some(3));
}

#[test]
fn stand_ins_look_declared_unless_the_run_says_magenta() {
    use worldrunner_play::StandInLook;
    let look = |extra: &[&str]| {
        let mut args = vec!["--player", "Game_Data"];
        args.extend_from_slice(extra);
        parsed(&args).expect("parses").stand_ins
    };
    assert_eq!(look(&[]), StandInLook::Declared);
    assert_eq!(look(&["--stand-ins", "declared"]), StandInLook::Declared);
    assert_eq!(look(&["--stand-ins", "magenta"]), StandInLook::Magenta);
    assert!(parsed(&["--player", "Game_Data", "--stand-ins", "pink"]).is_err());
}

#[test]
fn the_gpu_storage_budget_has_no_option_because_the_adapter_sets_it() {
    for value in ["1536", "0", "lots"] {
        let error = parsed(&["--player", "Game_Data", "--gpu-storage-mb", value])
            .map(|_| ())
            .unwrap_err();
        assert_eq!(error, "unknown option --gpu-storage-mb", "{value}");
    }
    assert!(!super::USAGE.contains("gpu-storage"));
}

#[test]
fn the_report_after_each_frame_is_a_switch_that_takes_no_value() {
    let on = parsed(&[
        "--player",
        "Game_Data",
        "--report-each-frame",
        "--frames",
        "2",
    ])
    .expect("parses");
    assert!(on.report_each_frame);
    assert_eq!(on.frames, Some(2));
    assert!(
        !parsed(&["--player", "Game_Data"])
            .expect("parses")
            .report_each_frame
    );
}

#[test]
fn global_options_supply_named_values_in_the_order_given() {
    let arguments = parsed(&[
        "--player",
        "Game_Data",
        "--global",
        "unity_LightData=1,1,1,1",
        "--global",
        "_Other=0.5,2",
    ])
    .expect("parses");
    let names: Vec<_> = arguments
        .globals
        .iter()
        .map(worldrunner_play::SuppliedGlobal::name)
        .collect();
    assert_eq!(names, ["unity_LightData", "_Other"]);
    let bits = |index: usize| arguments.globals[index].value().map(f32::to_bits);
    assert_eq!(bits(0), [1.0_f32; 4].map(f32::to_bits));
    assert_eq!(bits(1), [0.5_f32, 2.0, 0.0, 0.0].map(f32::to_bits));
    let none = parsed(&["--player", "Game_Data"]).expect("parses");
    assert!(none.globals.is_empty());
}

#[test]
fn a_malformed_global_option_is_refused_naming_the_option_and_the_value() {
    for value in [
        "unity_LightData",
        "unity_LightData=",
        "unity_LightData=1,2,3,4,5",
        "unity_LightData=1,x",
        "9name=1",
        "a b=1",
        "a=nan",
    ] {
        let error = parsed(&["--player", "Game_Data", "--global", value])
            .err()
            .unwrap_or_else(|| panic!("`{value}` parsed"));
        assert!(error.starts_with(&format!("--global `{value}`")), "{error}");
    }
    let twice = parsed(&["--global", "a=1", "--global", "a=2"])
        .err()
        .unwrap();
    assert!(
        twice.contains("`a=2`") && twice.contains("given twice"),
        "{twice}"
    );
    assert!(parsed(&["--player", "Game_Data", "--global"]).is_err());
}

#[test]
fn a_global_reaches_a_player_that_does_its_offscreen_work_headless_or_in_a_window() {
    for extra in [
        &[][..],
        &["--size", "64x64"][..],
        &["--key", "1:w:down"][..],
        &["--capture", "1:out.png"][..],
    ] {
        let mut args = vec!["--player", "Game_Data", "--global", "a=1"];
        args.extend_from_slice(extra);
        let arguments = parsed(&args).expect("parses");
        assert_eq!(super::check_globals(&arguments), Ok(()), "{extra:?}");
    }
}

#[test]
fn a_global_is_refused_for_a_run_that_is_not_a_player() {
    for args in [
        &["snake", "--global", "a=1"][..],
        &["--global", "a=1"][..],
        &["pong", "--size", "64x64", "--global", "a=1"][..],
    ] {
        let arguments = parsed(args).expect("parses");
        let error = super::check_globals(&arguments).unwrap_err();
        assert_eq!(error, "--global applies only to --player", "{args:?}");
        let error =
            super::play(parsed(args).expect("parses"), std::time::Instant::now()).unwrap_err();
        assert_eq!(error, "--global applies only to --player", "{args:?}");
    }
    let plain = parsed(&["snake", "--size", "64x64"]).expect("parses");
    assert_eq!(super::check_globals(&plain), Ok(()));
}

#[test]
fn repeated_plugins_options_keep_their_order() {
    let arguments = parsed(&[
        "--player",
        "Game_Data",
        "--plugins",
        "/a/Plugins",
        "--plugins",
        "b",
    ])
    .expect("parses");
    assert_eq!(
        arguments.plugins,
        [
            std::path::PathBuf::from("/a/Plugins"),
            std::path::PathBuf::from("b")
        ]
    );
}

#[test]
fn plugins_belong_to_a_player() {
    let game = parsed(&["snake", "--plugins", "/a"]).expect("parses");
    assert!(super::check_plugins(&game).is_err());
    let player = parsed(&["--player", "Game_Data", "--plugins", "/a"]).expect("parses");
    assert!(super::check_plugins(&player).is_ok());
    assert!(super::check_plugins(&parsed(&["snake"]).expect("parses")).is_ok());
}

#[test]
fn repeated_screen_options_keep_their_frames_and_files_in_order() {
    let arguments = parsed(&[
        "--player",
        "Game_Data",
        "--screen",
        "3:a.png",
        "--screen",
        "10:dir/b.png",
    ])
    .expect("parses");
    assert_eq!(
        arguments.screens,
        [
            (3, std::path::PathBuf::from("a.png")),
            (10, std::path::PathBuf::from("dir/b.png"))
        ]
    );
    assert!(parsed(&["--player", "Game_Data", "--screen", "a.png"]).is_err());
    assert!(parsed(&["--player", "Game_Data", "--screen", "x:a.png"]).is_err());
}

fn checked(args: &[&str]) -> Result<(), String> {
    super::check_screens(&parsed(args).expect("parses"))
}

#[test]
fn click_expands_to_a_move_press_and_next_frame_release() {
    let arguments = parsed(&[
        "--move",
        "2",
        "23",
        "17",
        "--button",
        "2:right:down",
        "--move",
        "3",
        "31",
        "19",
        "--button",
        "4:right:up",
        "--button",
        "5:middle:down",
        "--button",
        "6:middle:up",
        "--button",
        "7:left:down",
        "--button",
        "8:left:up",
        "--frames",
        "9",
    ])
    .expect("parses button edges at the current pointer position");
    let edge = |button, pressed| PointerEvent::Button { button, pressed };
    let events: Vec<_> = arguments
        .pointer_events
        .iter()
        .map(|event| (event.frame, event.event))
        .collect();
    assert_eq!(
        events,
        [
            (2, PointerEvent::Moved([23., 17.])),
            (2, edge(PointerButton::Right, true)),
            (3, PointerEvent::Moved([31., 19.])),
            (4, edge(PointerButton::Right, false)),
            (5, edge(PointerButton::Middle, true)),
            (6, edge(PointerButton::Middle, false)),
            (7, edge(PointerButton::Left, true)),
            (8, edge(PointerButton::Left, false)),
        ]
    );
    super::check_pointer_scripts(&arguments).unwrap();

    for (bad, reason) in [
        ("1:left", "FRAME:BUTTON:down|up"),
        ("bad:left:down", "frame `bad`"),
        ("1:other:down", "other"),
        ("1:left:hold", "down or up"),
        ("1:left:up:extra", "FRAME:BUTTON:down|up"),
    ] {
        let Err(error) = parsed(&["--button", bad]) else {
            panic!("accepted --button {bad}");
        };
        assert!(
            error.contains("--button") && error.contains(reason),
            "{error}"
        );
    }
    let outside = parsed(&["--button", "2:left:down", "--frames", "2"]).unwrap();
    assert_eq!(
        super::check_pointer_scripts(&outside).unwrap_err(),
        "pointer event at frame 2 is outside --frames 2"
    );
    let mut session = outside;
    session.player = Some("Game_Data".into());
    session.session_socket = Some("run.sock".into());
    super::check_pointer_scripts(&session).unwrap();

    let arguments = parsed(&["--click", "4", "23", "17", "--frames", "6"]).unwrap();
    assert_eq!(arguments.pointer_events.len(), 3);
    assert_eq!(arguments.pointer_events[0].frame, 4);
    assert_eq!(
        arguments.pointer_events[0].event,
        PointerEvent::Moved([23., 17.])
    );
    assert_eq!(
        arguments.pointer_events[1].event,
        PointerEvent::Button {
            button: PointerButton::Left,
            pressed: true
        }
    );
    assert_eq!(arguments.pointer_events[2].frame, 5);
    assert_eq!(
        arguments.pointer_events[2].event,
        PointerEvent::Button {
            button: PointerButton::Left,
            pressed: false
        }
    );
    assert!(super::check_pointer_scripts(&arguments).is_ok());
}

#[test]
fn move_schedules_only_position_on_its_requested_frame() {
    let options = parsed(&["--move", "4", "23.5", "17", "--frames", "5"]).unwrap();
    assert!(super::check_pointer_scripts(&options).is_ok());
    assert_eq!(options.pointer_events.len(), 1);
    assert_eq!(options.pointer_events[0].frame, 4);
    assert_eq!(
        options.pointer_events[0].event,
        PointerEvent::Moved([23.5, 17.])
    );
}

#[test]
fn session_pointer_scripts_ignore_window_frame_limits_but_check_coordinates() {
    let mut options = parsed(&[
        "--player",
        "Game_Data",
        "--session",
        "run.sock",
        "--frames",
        "1",
        "--move",
        "1",
        "16",
        "8",
    ])
    .unwrap();
    super::check_pointer_scripts(&options).unwrap();
    options.size = Some([16, 16]);
    assert!(
        super::check_pointer_scripts(&options)
            .unwrap_err()
            .contains("outside the 16x16 client")
    );
}

#[test]
fn session_pointer_scripts_allow_a_click_release_beyond_the_window_limit() {
    let click = ["--frames", "1", "--click", "0", "32", "32"];
    let player = ["--player", "Game_Data"];
    let socket = ["--session", "run.sock"];
    let session = parsed(&[&player[..], &socket, &click].concat()).unwrap();
    super::check_pointer_scripts(&session).unwrap();
    for mode in [player, socket] {
        let ordinary = parsed(&[&mode[..], &click].concat()).unwrap();
        assert_eq!(
            super::check_pointer_scripts(&ordinary).unwrap_err(),
            "pointer event at frame 1 is outside --frames 1"
        );
    }
}

#[test]
fn pointer_scripts_reject_bad_coordinates_frames_and_headless_modes() {
    for args in [
        &["--move", "0", "-1", "2"][..],
        &["--move", "0", "2", "NaN"][..],
        &["--move", "0", "1"][..],
        &["--move", "3", "1", "1", "--frames", "3"][..],
        &["--move", "0", "1", "1", "--screen", "0:x.png"][..],
        &["--click", "0", "-1", "2"][..],
        &["--click", "0", "NaN", "2"][..],
        &["--wheel", "0", "Infinity", "1"][..],
        &["--click", "2", "1", "1", "--frames", "3"][..],
        &["--wheel", "0", "1", "1", "--read-target", "0:0:x.png"][..],
        &["--click", "0", "1", "1", "--screen", "0:x.png"][..],
    ] {
        assert!(
            parsed(args).is_err() || {
                let options = parsed(args).unwrap();
                super::check_pointer_scripts(&options).is_err()
                    || super::check_screens(&options).is_err()
                    || super::check_reads(&options).is_err()
            },
            "{args:?}"
        );
    }

    let check = |args: &[&str]| super::check_pointer_scripts(&parsed(args).unwrap());
    check(&["--player", "Game_Data", "--move", "0", "1919", "1079"]).unwrap();
    assert_eq!(
        check(&["--player", "Game_Data", "--move", "0", "1920", "0"]).unwrap_err(),
        "pointer position (1920,0) is outside the 1920x1080 client"
    );
    for mode in [&["pong"][..], &["--player", "Game_Data"]] {
        check(&[mode, &["--size", "64x32", "--move", "0", "63", "31"]].concat()).unwrap();
        let outside = [mode, &["--size", "64x32", "--move", "0", "64", "0"]].concat();
        assert_eq!(
            check(&outside).unwrap_err(),
            "pointer position (64,0) is outside the 64x32 client"
        );
    }

    check(&["pong", "--move", "0", "959", "539"]).unwrap();
    let right = check(&["pong", "--move", "0", "960", "0"]);
    let bottom = check(&["pong", "--click", "0", "0", "540"]);
    assert_eq!(
        [right, bottom],
        [
            Err("pointer position (960,0) is outside the 960x540 client".to_owned()),
            Err("pointer position (0,540) is outside the 960x540 client".to_owned()),
        ]
    );
}
#[test]
fn a_screen_belongs_to_a_windowless_player_run() {
    let screen = ["--player", "Game_Data", "--screen", "0:a.png"];
    assert!(checked(&screen).is_ok());
    assert!(checked(&[&screen[..], &["--size", "64x32", "--frames", "2"]].concat()).is_ok());
    assert!(
        checked(&["snake", "--screen", "0:a.png"]).is_err(),
        "not a game's"
    );
    for window in [["--capture", "0:w.png"], ["--key", "0:w:down"]] {
        assert!(
            checked(&[&screen[..], &window[..]].concat()).is_err(),
            "{window:?}"
        );
    }
    assert!(checked(&["--player", "Game_Data", "--capture", "0:w.png"]).is_ok());
}

#[test]
fn arg_needs_a_value() {
    assert!(parsed(&["--player", "Game_Data", "--arg"]).is_err());
}

fn assert_option_errors(cases: &[(&[&str], &str)]) {
    for (args, expected) in cases {
        let error = parsed(args)
            .err()
            .unwrap_or_else(|| panic!("{args:?} parsed"));
        assert_eq!(error, *expected, "{args:?}");
    }
}

#[test]
fn option_errors_name_the_option_and_value_and_keep_error_order() {
    assert_option_errors(&[
        (&["--size", "640"][..], "--size `640` is not WxH"),
        (
            &["--size", "widex720"][..],
            "--size width `wide` is not a number",
        ),
        (
            &["--size", "640xtall"][..],
            "--size height `tall` is not a number",
        ),
        (&["--frames", "many"][..], "--frames `many` is not a number"),
        (
            &["--fixed-dt", "soon"][..],
            "--fixed-dt `soon` is not a number",
        ),
        (
            &["--seed", "several"][..],
            "--seed `several` is not a number",
        ),
        (
            &["--capture", "out.png"][..],
            "--capture `out.png` is not FRAME:FILE",
        ),
        (
            &["--capture", "later:out.png"][..],
            "--capture frame `later` is not a number",
        ),
        (
            &["--screen", "later:out.png"][..],
            "--screen frame `later` is not a number",
        ),
        (
            &["--key", "1:w"][..],
            "--key `1:w` is not FRAME:KEY:down|up",
        ),
        (
            &["--key", "1:w:sideways"][..],
            "--key `1:w:sideways`: the state is down or up",
        ),
        (
            &["--key", "1:banana:down"][..],
            "--key `1:banana:down`: the engine has no key `banana`",
        ),
        (&["--seed"][..], "--seed needs a value"),
        (&["--bogus", "1"][..], "unknown option --bogus"),
        (&["--fixed-dt", "10", "--seed"][..], "--seed needs a value"),
        (
            &["--seed", "bad", "--frames"][..],
            "--seed `bad` is not a number",
        ),
    ]);
}

#[test]
fn option_errors_for_fonts_stand_ins_and_pointer_scripts() {
    assert_option_errors(&[
        (
            &["--player-font", "Arial"][..],
            "--player-font `Arial` is not NAME=FILE",
        ),
        (
            &["--player-font", "=Arial.ttf"][..],
            "--player-font `=Arial.ttf` needs a nonempty font name",
        ),
        (
            &["--player-font", "Arial="][..],
            "--player-font `Arial=` needs a file path",
        ),
        (
            &["--player-font", "Arial= "][..],
            "--player-font `Arial= ` needs a file path",
        ),
        (
            &["--stand-ins", "pink"][..],
            "--stand-ins `pink` is declared or magenta",
        ),
        (
            &["--trace-lifecycle", " "][..],
            "--trace-lifecycle needs a full script type",
        ),
        (&["--move", "1", "2"][..], "--move needs FRAME X Y"),
        (&["--wheel", "1", "2"][..], "--wheel needs FRAME DX DY"),
        (
            &["--move", "1", "wide", "2"][..],
            "--move X `wide` is not a number",
        ),
        (
            &["--wheel", "1", "1", "wide"][..],
            "--wheel DY `wide` is not a number",
        ),
    ]);
}

#[test]
fn numeric_option_values_parse() {
    let ok = parsed(&["--size", "640x480", "--fixed-dt", "16.6", "--seed", "-3"]).unwrap();
    assert_eq!(ok.size, Some([640, 480]));
    assert_eq!(ok.seed, Some(-3));
    assert_eq!(ok.fixed_dt, Some(Duration::from_secs_f64(16.6 / 1000.)));
}

#[test]
fn timing_switch_windowed_combinations_follow_the_player_window_rule() {
    // `player_is_windowed` is the guard `player` uses: pointer events open a
    // window, screens and reads do not, and every other shape still applies.
    let windowed = |args: &[&str]| super::player_is_windowed(&parsed(args).expect("parses"));
    for extra in [
        &["--size", "64x64"][..],
        &["--key", "0:w:down"][..],
        &["--capture", "0:out.png"][..],
        &["--move", "0", "1", "1"][..],
        &["--click", "0", "1", "1"][..],
        &["--wheel", "0", "1", "1"][..],
    ] {
        assert!(
            windowed(&[&["--player", "Game_Data"][..], extra].concat()),
            "{extra:?}"
        );
    }
    for extra in [
        &[][..],
        &["--frames", "3"][..],
        &["--screen", "0:out.png"][..],
        &["--screen", "0:out.png", "--size", "64x64"][..],
        &["--read-target", "0:0:out.png"][..],
    ] {
        assert!(
            !windowed(&[&["--player", "Game_Data"][..], extra].concat()),
            "{extra:?}"
        );
    }
    // Pointer events open a window, but do not by themselves allow the timers.
    let moved = parsed(&[
        "--player",
        "Game_Data",
        "--move",
        "0",
        "1",
        "1",
        "--update-phase-timers",
    ])
    .expect("parses");
    assert_eq!(
        super::play(moved, std::time::Instant::now()).unwrap_err(),
        "--update-phase-timers requires a windowed --player run"
    );
}

#[test]
fn player_guard_errors_precede_the_timing_check() {
    // The game/font guard fires before the windowed-timing guard, which fires
    // before any preparation would be attempted.
    let error = super::player(
        std::path::Path::new("Game_Data"),
        &parsed(&["snake", "--update-phase-timers"]).expect("parses"),
        std::time::Instant::now(),
    )
    .unwrap_err();
    assert_eq!(error, "--player takes no game name or --font", "{error}");
    let error = super::player(
        std::path::Path::new("Game_Data"),
        &parsed(&["--player", "Game_Data", "--update-phase-timers"]).expect("parses"),
        std::time::Instant::now(),
    )
    .unwrap_err();
    assert_eq!(
        error, "--update-phase-timers requires a windowed --player run",
        "{error}"
    );
}

#[test]
fn session_mode_requires_player_even_when_a_game_name_is_given() {
    for args in [
        &["--session", "run.sock"][..],
        &["snake", "--session", "run.sock"][..],
    ] {
        let error =
            super::play(parsed(args).expect("parses"), std::time::Instant::now()).unwrap_err();
        assert_eq!(error, "--session requires --player", "{args:?}");
    }
}

#[test]
fn session_mode_rejects_screen_and_read_target_before_player_preparation() {
    for (option, file) in [("--screen", "0:out.png"), ("--read-target", "0:0:out.png")] {
        let args = [
            "--player",
            "Game_Data",
            "--session",
            "run.sock",
            option,
            file,
        ];
        let error =
            super::play(parsed(&args).expect("parses"), std::time::Instant::now()).unwrap_err();
        assert!(
            error.contains("--session") && error.contains(option),
            "{error}"
        );
    }
}

#[test]
fn session_mode_rejects_update_phase_timers_with_every_window_selector() {
    for extra in [
        &[][..],
        &["--size", "64x64"][..],
        &["--capture", "0:out.png"][..],
        &["--key", "0:w:down"][..],
    ] {
        let mut args = vec![
            "--player",
            "Game_Data",
            "--session",
            "run.sock",
            "--update-phase-timers",
        ];
        args.extend_from_slice(extra);
        let arguments = parsed(&args).expect("parses");
        assert_eq!(
            arguments.check_update_timings().unwrap_err(),
            "--update-phase-timers requires a windowed --player run",
            "{extra:?}"
        );
    }
}

#[test]
fn session_mode_selects_the_default_extent_without_changing_other_launches() {
    let screen = |extra: &[&str]| {
        let mut args = vec!["--player", "Game_Data"];
        args.extend_from_slice(extra);
        super::launch_screen(&parsed(&args).expect("parses"))
    };
    assert_eq!(screen(&[]), None);
    assert_eq!(screen(&["--session", "run.sock"]), Some([1920, 1080]));
    assert_eq!(
        screen(&["--session", "run.sock", "--size", "64x32"]),
        Some([64, 32])
    );
    assert_eq!(screen(&["--size", "64x32"]), Some([64, 32]));
    assert_eq!(screen(&["--screen", "0:out.png"]), Some([1920, 1080]));
    assert_eq!(
        screen(&["--read-target", "0:0:out.png"]),
        Some([1920, 1080])
    );
    assert_eq!(screen(&["--move", "0", "12", "15"]), Some([1920, 1080]));
}
