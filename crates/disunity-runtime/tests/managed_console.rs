use std::path::{Path, PathBuf};
use std::process::Command;
use worldrunner_disunity_runtime::HostError;

#[path = "managed/graphics.rs"]
mod graphics;
#[path = "../src/hostfxr_path.rs"]
mod hostfxr_path;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run(command: &mut Command) {
    let output = command
        .output()
        .expect("verification tool must be installed");
    assert!(
        output.status.success(),
        "{command:?}:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("{}", String::from_utf8_lossy(&output.stdout));
}

// An ordinary Cargo/xtask run exercises the portable fixtures here. The full
// catalog is reached once via `managed.rs`; the standalone console uses this
// exact test in a separate process so it can install the typed callback.
#[test]
fn managed_console_entry() {
    let root = workspace();
    let dotnet = std::env::var_os("DOTNET_HOST_PATH").unwrap_or_else(|| "dotnet".into());
    run(Command::new(&dotnet)
        .args(["build", "--warnaserror"])
        .arg(root.join("csharp/Disunity.Tests/Disunity.Tests.csproj")));
    let tests = root.join("csharp/Disunity.Tests/bin/Debug/net8.0");
    let exact_entry = std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "managed_console_entry")
        && std::env::args_os().any(|arg| arg == "--exact");
    if let Some(case) = exact_entry
        .then(|| std::env::var_os("DISUNITY_MANAGED_CONSOLE_CASE"))
        .flatten()
    {
        let case = case
            .into_string()
            .expect("managed console case must be UTF-8");
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map_or_else(|| root.join("target"), |dir| root.join(dir));
        graphics::run(
            &tests,
            &target.join("debug"),
            (!case.is_empty()).then_some(case.as_str()),
        );
        println!("PASS: Rust typed managed console entry completed");
    } else {
        let assembly = tests.join("Disunity.Tests.dll");
        for fixture in ["graphics-snapshot-sections", "--verify-graphics-readback"] {
            run(Command::new(&dotnet).arg(&assembly).arg(fixture));
        }
    }
}

#[test]
fn managed_wire_access_is_limited_to_fixture_and_public_byte_contract_tests() {
    let directory = workspace().join("csharp/Disunity.Tests");
    let byte_tests = [
        "CommandBufferMeshArrayTests.cs",
        "GlobalArrayTests.cs",
        "MaterialBufferTests.cs",
    ];
    let mut live = Vec::new();
    for file in std::fs::read_dir(directory).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "cs") {
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap();
        let source = std::fs::read_to_string(&path).unwrap();
        let fixture = matches!(
            name,
            "GraphicsSnapshotWorkTests.cs" | "GraphicsSnapshotWorkReader.cs"
        );
        if (source.contains("CommandWireReader.") && !fixture)
            || (source.contains("NativeBindings.disunity_graphics_snapshot(")
                && name != "PublicGraphicsSnapshotBytes.cs")
            || (source.contains("PublicGraphicsSnapshotBytes.") && !byte_tests.contains(&name))
        {
            live.push(name.to_owned());
        }
    }
    live.sort();
    assert!(
        live.is_empty(),
        "unexpected managed snapshot wire access: {live:?}"
    );
}
