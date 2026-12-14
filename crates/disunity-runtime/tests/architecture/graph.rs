use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

fn output(command: &mut Command) -> Value {
    let output = command.output().expect("graph tool installed");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("graph JSON")
}
fn runtime_graph(graph: &Value) -> Result<(), String> {
    let packages: BTreeMap<_, _> = graph["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    let root = packages
        .iter()
        .find(|(_, name)| **name == "worldrunner-disunity-runtime")
        .unwrap()
        .0;
    let nodes: BTreeMap<_, _> = graph["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["id"].as_str().unwrap(), n))
        .collect();
    let mut pending = vec![*root];
    let mut seen = BTreeSet::new();
    let mut images = 0;
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        if packages[id] == "worldrunner-disunity-ffi" {
            images += 1;
        }
        pending.extend(
            nodes[id]["deps"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|edge| {
                    edge["dep_kinds"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|kind| kind["kind"] != "dev")
                })
                .map(|edge| edge["pkg"].as_str().unwrap()),
        );
    }
    match images {
        1 => Ok(()),
        0 => Err("runtime does not link the FFI image its host process runs".into()),
        _ => Err("runtime links more than one FFI image".into()),
    }
}
pub fn assert_runtime_graph(root: &Path) {
    let graph = output(
        Command::new("cargo")
            .args(["metadata", "--locked", "--offline", "--format-version", "1"])
            .current_dir(root),
    );
    runtime_graph(&graph).unwrap();
}
fn managed_graph(graph: &Value) -> Result<(), String> {
    let projects = graph["Items"]["ProjectReference"].as_array().unwrap();
    if projects.len() != 1 || projects[0]["Filename"] != "Disunity.Engine" {
        return Err("the consumer must reference exactly Disunity.Engine".into());
    }
    Ok(())
}
pub fn assert_managed_graph(root: &Path) {
    let restore = Command::new("dotnet")
        .arg("restore")
        .arg(root.join("csharp/UnityConsumer/UnityConsumer.csproj"))
        .output()
        .expect("dotnet installed");
    assert!(
        restore.status.success(),
        "managed restore failed:
{}
{}",
        String::from_utf8_lossy(&restore.stdout),
        String::from_utf8_lossy(&restore.stderr)
    );
    let graph = output(
        Command::new("dotnet")
            .arg("msbuild")
            .arg(root.join("csharp/UnityConsumer/UnityConsumer.csproj"))
            .args(["-getItem:ProjectReference", "-v:q", "-nologo"]),
    );
    managed_graph(&graph).unwrap();
}
#[test]
fn an_aliased_resolved_dependency_is_the_one_image() {
    let graph = serde_json::json!({"packages":[{"id":"host","name":"worldrunner-disunity-runtime"},{"id":"image","name":"worldrunner-disunity-ffi"}],"resolve":{"nodes":[{"id":"host","deps":[{"name":"hidden_alias","pkg":"image","dep_kinds":[{"kind":null}]}]},{"id":"image","deps":[]}]}});
    assert!(runtime_graph(&graph).is_ok());
    let without = serde_json::json!({"packages":[{"id":"host","name":"worldrunner-disunity-runtime"}],"resolve":{"nodes":[{"id":"host","deps":[]}]}});
    assert!(runtime_graph(&without).is_err());
}
#[test]
fn a_consumer_reference_other_than_the_engine_is_rejected() {
    let mut graph =
        serde_json::json!({"Items":{"ProjectReference":[{"Filename":"Disunity.Engine"}]}});
    assert!(managed_graph(&graph).is_ok());
    graph["Items"]["ProjectReference"] = serde_json::json!([{"Filename":"RequestTransport","DefiningProjectFullPath":"Imported.props"}]);
    assert!(managed_graph(&graph).is_err());
    graph["Items"]["ProjectReference"] = serde_json::json!([]);
    assert!(managed_graph(&graph).is_err());
}

fn fixture(name: &str) -> std::path::PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/validation")
        .join(format!("graph-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    root
}
#[test]
fn cargo_metadata_resolves_an_actual_aliased_image() {
    let root = fixture("alias");
    for (name, manifest) in [
        (
            "host",
            "[workspace]\n[package]\nname='worldrunner-disunity-runtime'\nversion='0.0.0'\nedition='2024'\n[dependencies]\nhidden_image={package='worldrunner-disunity-ffi',path='../image'}\n",
        ),
        (
            "image",
            "[package]\nname='worldrunner-disunity-ffi'\nversion='0.0.0'\nedition='2024'\n",
        ),
    ] {
        std::fs::create_dir_all(root.join(name).join("src")).unwrap();
        std::fs::write(root.join(name).join("Cargo.toml"), manifest).unwrap();
        std::fs::write(root.join(name).join("src/lib.rs"), "").unwrap();
    }
    let graph = output(
        Command::new("cargo")
            .args(["metadata", "--offline", "--format-version", "1"])
            .current_dir(root.join("host")),
    );
    assert!(runtime_graph(&graph).is_ok());
}
#[test]
fn evaluated_imported_reference_is_rejected() {
    let root = fixture("import");
    std::fs::write(root.join("Consumer.csproj"), "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup><Import Project=\"Injected.props\" /></Project>").unwrap();
    std::fs::write(root.join("Injected.props"), "<Project><ItemGroup><ProjectReference Include=\"RequestTransport.csproj\" /></ItemGroup></Project>").unwrap();
    let graph = output(
        Command::new("dotnet")
            .arg("msbuild")
            .arg(root.join("Consumer.csproj"))
            .args(["-getItem:ProjectReference", "-v:q", "-nologo"]),
    );
    assert!(managed_graph(&graph).is_err());
}
