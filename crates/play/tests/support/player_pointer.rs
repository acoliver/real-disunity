//! A minimal built player that records Input from an actual managed Update.

use std::{fs, path::Path, process::Command};

use worldrunner_unity_serialized::write::FileContents;

pub fn run(root: &Path) {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("Pointer_Data");
    stage_player(root, &data);
    let before = temp.path().join("before.png");
    let down = temp.path().join("down.png");
    let after = temp.path().join("after.png");
    let output = Command::new(env!("CARGO_BIN_EXE_play"))
        .current_dir(root)
        .env_remove("WAYLAND_DISPLAY")
        .env("CARGO_TARGET_DIR", temp.path().join("output"))
        .arg("--player")
        .arg(&data)
        .args(["--size", "1280x720", "--frames", "61", "--fixed-dt", "100"])
        .arg("--update-phase-timers")
        .arg("--capture")
        .arg(format!("39:{}", before.display()))
        .arg("--capture")
        .arg(format!("40:{}", down.display()))
        .arg("--capture")
        .arg(format!("58:{}", after.display()))
        .args(["--move", "37", "85", "699"])
        .args(["--click", "40", "1079", "12", "--click", "55", "85", "699"])
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert_f30_parser_cases();
    assert_startup(&stderr, 61);
    assert_update_report(&stderr);
    assert!(before.is_file() && down.is_file() && after.is_file());
    let observations: Vec<_> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("[player-pointer] "))
        .collect();
    assert_eq!(observations.len(), 61, "{stdout}\n{stderr}");
    let expected: Vec<_> = (0..61)
        .map(|frame| {
            let (x, y) = match frame {
                0..37 => (0, 0),
                40..55 => (1079, 708),
                _ => (85, 21),
            };
            let flag = |edge| if edge { "True" } else { "False" };
            format!(
                "{frame} {x} {y} 0 {} {}",
                flag(matches!(frame, 40 | 55)),
                flag(matches!(frame, 41 | 56))
            )
        })
        .collect();
    assert_eq!(observations, expected, "{stderr}\n{stdout}");
    for frame in [37, 40, 41, 55, 56] {
        println!("[player-pointer] {}", observations[frame]);
    }
}

/// The printed update lines name the time of each stage the run went through.
fn assert_update_report(log: &str) {
    let updates: Vec<Vec<(&str, f64)>> = log
        .lines()
        .filter(|line| line.starts_with("[upd] F"))
        .map(|line| {
            line.split_whitespace()
                .filter_map(|word| word.split_once('='))
                .filter_map(|(key, value)| Some((key, value.parse().ok()?)))
                .collect()
        })
        .collect();
    assert!(!updates.is_empty(), "no update lines:\n{log}");
    let sum = |key: &str| -> f64 {
        updates
            .iter()
            .flatten()
            .filter(|(name, _)| *name == key)
            .map(|(_, value)| value)
            .sum()
    };
    for stage in [
        "driver_step",
        "game_loop",
        "host_advance",
        "play_scene",
        "viewer_render",
        "viewer_submit",
    ] {
        assert!(sum(stage) > 0.0, "no time reported for {stage}:\n{log}");
    }
}

fn assert_startup(log: &str, frames: u64) {
    let stages = [
        "vulkan_shader_check",
        "layout_build",
        "layout_run",
        "scene_read",
        "scene_decode",
        "scene_plan",
        "resource_cache_lookup",
        "resource_read",
        "resource_decode",
        "resource_plan",
        "resource_cache",
        "plan_writes",
        "bridge_build",
        "prepare_player",
        "viewer_start",
        "window_gpu",
        "hostfxr",
        "bridge_binding",
        "boot",
        "callback_cache",
        "resource_parse",
        "resource_build",
        "scene_construct",
        "scene_bind",
        "scene_activate",
        "scene_load",
        "run_slice",
        "initial_export",
        "viewer_startup",
        "shader_decode",
        "shader_modules",
        "shader_pipelines",
        "pre_first_update",
        "first_dispatch",
    ];
    let mut lines = log
        .lines()
        .filter_map(|line| line.strip_prefix("[startup] "));
    for stage in stages {
        let line = lines
            .next()
            .unwrap_or_else(|| panic!("missing startup stage {stage}:\n{log}"));
        let (name, rest) = line.split_once(' ').unwrap();
        assert_eq!(name, stage, "unexpected startup stage: {line}");
        if stage == "resource_cache" {
            assert_eq!(rest, "miss", "the fixture launches with an empty cache");
            continue;
        }
        let (millis, _) = rest.split_once(" ms").unwrap();
        let millis: f64 = millis.parse().unwrap();
        assert!(
            millis.is_finite() && millis >= 0.0,
            "invalid startup span: {line}"
        );
    }
    assert_f30(lines, frames, log);
}

fn assert_f30<'a>(mut lines: impl Iterator<Item = &'a str>, frames: u64, log: &str) {
    let line = lines.next();
    if frames > 30 {
        let line = line.unwrap_or_else(|| panic!("missing startup F30 line:\n{log}"));
        let (name, rest) = line.split_once(' ').unwrap();
        assert_eq!(name, "f30", "unexpected startup stage: {line}");
        let (millis, _) = rest.split_once(" ms").unwrap();
        let millis: f64 = millis.parse().unwrap();
        assert!(
            millis.is_finite() && millis >= 0.0,
            "invalid startup span: {line}"
        );
        assert_eq!(lines.next(), None, "startup stages must be reported once");
    } else {
        assert_eq!(
            line, None,
            "F30 must not be reported before update 30: {log}"
        );
    }
}

fn assert_f30_parser_cases() {
    assert_f30(std::iter::empty(), 30, "");
    assert_f30(["f30 12.345 ms"].into_iter(), 31, "[startup] f30 12.345 ms");
}

fn stage_player(root: &Path, data: &Path) {
    let managed = data.join("Managed");
    fs::create_dir_all(&managed).unwrap();
    let assembly = data.with_file_name("fixture-build");
    let build = Command::new("dotnet")
        .current_dir(root)
        .args([
            "build",
            "csharp/PortableFixture/PortableFixture.csproj",
            "--warnaserror",
            "-o",
        ])
        .arg(&assembly)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    fs::copy(
        assembly.join("PortableFixture.dll"),
        managed.join("PortableFixture.dll"),
    )
    .unwrap();
    fs::write(
        data.join("ScriptingAssemblies.json"),
        r#"{"names":["PortableFixture.dll"],"types":[16]}"#,
    )
    .unwrap();
    fs::write(data.join("RuntimeInitializeOnLoads.json"), r#"{"root":[{"assemblyName":"PortableFixture","nameSpace":"PortableFixture","className":"PlayerPointerFixture","methodName":"Install","loadTypes":0}]}"#).unwrap();
    let empty = FileContents {
        version: 22,
        big_endian: false,
        unity_version: "6000.3.15f1".into(),
        target_platform: 19,
        type_trees: false,
        types: Vec::new(),
        objects: Vec::new(),
        scripts: Vec::new(),
        externals: Vec::new(),
        ref_types: Vec::new(),
        user_information: String::new(),
    }
    .write()
    .unwrap();
    for file in ["globalgamemanagers", "level0"] {
        fs::write(data.join(file), &empty).unwrap();
    }
}
