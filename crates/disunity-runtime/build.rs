#[path = "src/nethost_discovery.rs"]
mod nethost_discovery;

use std::path::PathBuf;
use std::process::Command;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for name in [
        "DOTNET_ROOT",
        "PATH",
        "HOME",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let os = std::env::var("CARGO_CFG_TARGET_OS")?;
    let target_env = match std::env::var("CARGO_CFG_TARGET_ENV") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => String::new(),
        Err(error) => return Err(error.into()),
    };
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH")?;
    let rid = nethost_discovery::target_rid(&os, &target_env, &arch)?;
    let dotnet_root = std::env::var_os("DOTNET_ROOT")
        .filter(|root| !root.is_empty())
        .map(PathBuf::from);
    let explicit_roots = nethost_discovery::sdk_roots(dotnet_root.clone(), "", &[]);
    for root in &explicit_roots {
        watch_pack_root(&root.path, rid);
    }
    let archive = discover_archive(rid, &os, dotnet_root, &explicit_roots)?;
    stage_archive(&archive)?;
    export_dynamic_symbols(&os);
    let linker_name = if os == "windows" {
        "libnethost"
    } else {
        "nethost"
    };
    println!("cargo:rustc-link-lib=static={linker_name}");
    match os.as_str() {
        "linux" => println!("cargo:rustc-link-lib=dylib=stdc++"),
        "macos" => println!("cargo:rustc-link-lib=dylib=c++"),
        "windows" => println!("cargo:rustc-link-lib=dylib=advapi32"),
        other => return Err(format!("unsupported target OS {other}").into()),
    }
    println!("cargo:rerun-if-changed={}", archive.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/nethost_discovery.rs");
    Ok(())
}

/// The executable that boots a managed host is the engine image: the managed side binds its
/// imports to the executable's own `disunity_*` functions, so the executable must export them.
/// Link arguments do not reach dependents; every executable that boots a host (`play`,
/// `worldrunner` and this crate's tests) repeats this in its own build script. A Windows MSVC
/// executable needs no flag: the linker directives that export each function are carried by the
/// `disunity-ffi` object it links.
fn export_dynamic_symbols(os: &str) {
    match os {
        "linux" => println!("cargo:rustc-link-arg=-rdynamic"),
        "macos" => println!("cargo:rustc-link-arg=-Wl,-export_dynamic"),
        _ => {}
    }
}

fn stage_archive(archive: &std::path::Path) -> std::io::Result<()> {
    // Keep the shared library out of the link search path. In particular, ld64
    // can prefer the SDK's sibling dylib when linking this crate's unit tests.
    let output = std::env::var_os("OUT_DIR")
        .ok_or_else(|| std::io::Error::other("Cargo did not provide OUT_DIR"))?;
    let staging = PathBuf::from(output).join("nethost-static");
    std::fs::create_dir_all(&staging)
        .map_err(|error| std::io::Error::other(format!("create {}: {error}", staging.display())))?;
    let filename = archive.file_name().ok_or_else(|| {
        std::io::Error::other(format!(
            "nethost archive has no filename: {}",
            archive.display()
        ))
    })?;
    std::fs::copy(archive, staging.join(filename))
        .map_err(|error| std::io::Error::other(format!("stage {}: {error}", archive.display())))?;
    println!("cargo:rustc-link-search=native={}", staging.display());
    Ok(())
}

fn discover_archive(
    rid: &str,
    os: &str,
    dotnet_root: Option<PathBuf>,
    explicit_roots: &[nethost_discovery::PackRoot],
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let explicit_error = if explicit_roots.is_empty() {
        None
    } else {
        match nethost_discovery::discover_nethost(rid, explicit_roots) {
            Ok(archive) => return Ok(archive),
            Err(error) => Some(error),
        }
    };
    let command_reason = match Command::new("dotnet")
        .arg("--list-sdks")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .output()
    {
        Ok(output) if output.status.success() => {
            let sdk_output = String::from_utf8_lossy(&output.stdout).into_owned();
            let roots = nethost_discovery::sdk_roots(dotnet_root, &sdk_output, &standard_roots(os));
            for root in &roots {
                watch_pack_root(&root.path, rid);
            }
            return nethost_discovery::include_discovery_errors(
                nethost_discovery::discover_nethost(rid, &roots),
                explicit_error.as_deref(),
            )
            .map_err(Into::into);
        }
        Ok(output) => format!(
            "exit status {}; stderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => format!("could not start dotnet --list-sdks: {error}"),
    };
    let roots = nethost_discovery::sdk_roots(dotnet_root, "", &standard_roots(os));
    for root in &roots {
        watch_pack_root(&root.path, rid);
    }
    let result = nethost_discovery::discover_with_command_reason(rid, &roots, &command_reason);
    nethost_discovery::include_discovery_errors(result, explicit_error.as_deref())
        .map_err(Into::into)
}

fn watch_pack_root(root: &std::path::Path, rid: &str) {
    let packs = nethost_discovery::apphost_packs(root, rid);
    if packs.is_dir() {
        println!("cargo:rerun-if-changed={}", packs.display());
    }
}

fn standard_roots(os: &str) -> Vec<PathBuf> {
    let mut standard = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        standard.push(PathBuf::from(home).join(".dotnet"));
    }
    match os {
        "linux" => standard.extend(
            [
                "/usr/share/dotnet",
                "/usr/lib/dotnet",
                "/usr/local/share/dotnet",
            ]
            .map(PathBuf::from),
        ),
        "macos" => standard
            .extend(["/usr/local/share/dotnet", "/opt/homebrew/share/dotnet"].map(PathBuf::from)),
        "windows" => {
            standard.extend(
                ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
                    .into_iter()
                    .filter_map(std::env::var_os)
                    .map(|root| PathBuf::from(root).join("dotnet")),
            );
        }
        _ => unreachable!(),
    }
    standard
}
