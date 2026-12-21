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

// An ordinary Cargo/xtask run checks the readback error case here. The full
// catalog is reached once via `managed.rs`; its child uses this exact test
// in a separate process for live graphics and Rust-owned snapshot checks.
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
        // The fixture child target: managed.rs builds the silent Wwise library
        // there, so the artifact directory must name the same child. The
        // parent target may hold a stale or missing substitute, and a nested
        // build in the parent target would rewrite the outer run's FFI
        // artifacts.
        let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
            || root.join("target"),
            |dir| {
                let dir = PathBuf::from(dir);
                if dir.is_absolute() {
                    dir
                } else {
                    root.join(dir)
                }
            },
        );
        graphics::run(
            &tests,
            &target.join("fixture").join("debug"),
            (!case.is_empty()).then_some(case.as_str()),
        );
        println!("PASS: Rust typed managed console entry completed");
    } else {
        run(Command::new(&dotnet)
            .arg(tests.join("Disunity.Tests.dll"))
            .arg("--verify-graphics-readback"));
    }
}
