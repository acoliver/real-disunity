use super::*;
use std::fs;

const STAMP: &str = ".disunity-build-stamp";
const DEPS: &str = "Disunity.Play.deps.json";
const CECIL: &str = "Mono.Cecil.dll";
const ASSEMBLIES: [&str; 5] = [
    "Disunity.Play.dll",
    "Disunity.Engine.dll",
    CECIL,
    "System.Configuration.ConfigurationManager.dll",
    "Extra.Runtime.DLL",
];

fn write_bridge(output: &Path) {
    fs::create_dir_all(output).expect("bridge directory");
    for name in ASSEMBLIES {
        fs::write(output.join(name), "assembly").expect("asset");
    }
    fs::write(output.join("Disunity.Play.runtimeconfig.json"), "{}").expect("config");
    let manifest = serde_json::json!({
        "runtimeTarget": {"name": "active"},
        "targets": {
            "active": {
                "Disunity.Play/1": {"runtime": {"Disunity.Play.dll": {}}},
                "Disunity.Engine/1": {"runtime": {"Disunity.Engine.dll": {}}},
                "Mono.Cecil/1": {"runtime": {"lib/netstandard2.0/Mono.Cecil.dll": {}}},
                "Config/1": {"runtime": {"System.Configuration.ConfigurationManager.dll": {}}},
                "Extra/1": {
                    "runtime": {"lib/Extra.Runtime.DLL": {}},
                    "runtimeTargets": {"runtimes/other/Other.dll": {"rid":"other", "assetType":"runtime"}}
                }
            }
        }
    });
    fs::write(output.join(DEPS), manifest.to_string()).expect("manifest");
}

fn stamped_bridge() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("project");
    let root = dir.path();
    let project = root.join("csharp/Disunity.Play/Disunity.Play.csproj");
    fs::create_dir_all(root.join("csharp/Disunity.Play")).expect("project directory");
    fs::write(&project, "<Project />").expect("project");
    fs::create_dir_all(root.join("crates/disunity-ffi/abi")).expect("ABI directory");
    fs::write(root.join("crates/disunity-ffi/abi/surface.g.txt"), "abi").expect("ABI");
    let bridge = root.join("bridge");
    let built = build_bridge(root, root, |command| {
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args[0], "build");
        assert!(args.ends_with(&[project.as_os_str(), "-o".as_ref(), bridge.as_os_str()]));
        write_bridge(&bridge);
        Ok(String::new())
    })
    .expect("initial build");
    assert_eq!(built, bridge);
    assert!(bridge.join(STAMP).is_file());
    dir
}

fn incomplete_rebuild(root: &Path, missing: &str) {
    let stamp = root.join("bridge").join(STAMP);
    let mut ran = false;
    let error = build_bridge(root, root, |_| {
        assert!(!stamp.exists());
        ran = true;
        Ok(String::new())
    })
    .expect_err("incomplete build returned a bridge");
    assert!(ran, "incomplete cache skipped the build");
    assert!(error.to_string().contains(missing), "{error}");
    assert!(!stamp.exists());
}

#[test]
fn missing_cecil_file() {
    let dir = stamped_bridge();
    fs::remove_file(dir.path().join("bridge").join(CECIL)).expect("remove Cecil");
    incomplete_rebuild(dir.path(), CECIL);
}

fn remove_cecil_entry(output: &Path) {
    let path = output.join(DEPS);
    let mut deps: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("manifest")).expect("json");
    deps["targets"]["active"]
        .as_object_mut()
        .expect("target")
        .remove("Mono.Cecil/1")
        .expect("Cecil");
    fs::write(path, deps.to_string()).expect("incomplete manifest");
}

#[test]
fn missing_cecil_entry_with_file_present() {
    let dir = stamped_bridge();
    let output = dir.path().join("bridge");
    remove_cecil_entry(&output);
    assert!(output.join(CECIL).is_file());
    incomplete_rebuild(dir.path(), CECIL);
}

#[test]
fn missing_cecil_file_and_entry_are_retried_then_reused_after_repair() {
    let dir = stamped_bridge();
    let root = dir.path();
    let output = root.join("bridge");
    fs::remove_file(output.join(CECIL)).expect("remove Cecil");
    remove_cecil_entry(&output);
    incomplete_rebuild(root, CECIL);
    build_bridge(root, root, |_| {
        write_bridge(&output);
        Ok(String::new())
    })
    .expect("repair");
    assert!(output.join(STAMP).is_file());
    assert!(output.join(CECIL).is_file());
    let cached = build_bridge(root, root, |_| panic!("rebuilt complete bridge"));
    assert_eq!(cached.expect("cache hit"), output);
}

#[test]
fn bridge_requires_local_assemblies_and_host_files() {
    for name in ASSEMBLIES
        .into_iter()
        .chain(["Disunity.Play.runtimeconfig.json", DEPS])
    {
        let out = stamped_bridge();
        fs::remove_file(out.path().join("bridge").join(name)).expect("remove file");
        incomplete_rebuild(out.path(), name);
    }
}

#[test]
fn bridge_requires_exact_assemblies_in_the_active_runtime() {
    for (package, name) in [
        "Disunity.Play/1",
        "Disunity.Engine/1",
        "Mono.Cecil/1",
        "Config/1",
    ]
    .into_iter()
    .zip(ASSEMBLIES)
    {
        let out = stamped_bridge();
        let path = out.path().join("bridge").join(DEPS);
        let mut deps: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).expect("manifest")).expect("json");
        deps["targets"]["foreign"] = deps["targets"]["active"].clone();
        deps["targets"]["active"][package]["runtimeTargets"] = serde_json::json!({
            (format!("runtimes/other/{name}")): {"rid":"other", "assetType":"runtime"}
        });
        deps["libraries"] = serde_json::json!({(package): {"type":"package"}});
        let decoy = format!("Other.{name}");
        fs::write(out.path().join("bridge").join(&decoy), "other").expect("decoy");
        deps["targets"]["active"][package]["runtime"] = serde_json::json!({(decoy): {}});
        fs::write(path, deps.to_string()).expect("incomplete manifest");
        incomplete_rebuild(out.path(), name);
    }
}

#[test]
fn bridge_rejects_unreadable_or_unselected_manifest() {
    for deps in [
        "{",
        r#"{"targets":{}}"#,
        r#"{"runtimeTarget":{"name":"missing"},"targets":{}}"#,
    ] {
        let out = stamped_bridge();
        fs::write(out.path().join("bridge").join(DEPS), deps).expect("bad manifest");
        incomplete_rebuild(out.path(), DEPS);
    }
}

#[test]
fn repaired_bridge_reuses_flattened_runtime_files() {
    let dir = stamped_bridge();
    let root = dir.path();
    let cecil = root.join("bridge").join(CECIL);
    fs::remove_file(&cecil).expect("remove assembly");
    build_bridge(root, root, |_| {
        fs::write(&cecil, "restored").expect("repair");
        Ok(String::new())
    })
    .expect("repair");
    assert!(cecil.is_file());
    build_bridge(root, root, |_| panic!("unexpected build")).expect("cache hit");
}

#[test]
fn complete_bridge_and_layouts_skip_the_build() {
    let dir = stamped_bridge();
    let root = dir.path();
    build_bridge(root, root, |_| panic!("rebuilt complete bridge")).expect("bridge hit");
    let tool = root.join("layouts-tool");
    let product = "Disunity.Layouts.dll";
    let project = "csharp/Disunity.Layouts/Disunity.Layouts.csproj";
    dotnet_project_with(root, project, &tool, product, |_| {
        fs::create_dir(&tool).expect("tool directory");
        fs::write(tool.join(product), "assembly").expect("layouts");
        Ok(String::new())
    })
    .expect("layouts build");
    dotnet_project_with(root, project, &tool, product, |_| panic!("rebuilt layouts"))
        .expect("layouts hit");
}
