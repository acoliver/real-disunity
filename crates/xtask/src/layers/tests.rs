use super::*;
use crate::scratch::Directory;

fn workspace() -> Directory {
    let dir = Directory::new("layers-test").unwrap();
    dir.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"vendor/wgpu\", \"vendor/other\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    dir
}

fn package(dir: &Directory, folder: &str, name: &str, extra: &str) {
    dir.write(
        &format!("{folder}/Cargo.toml"),
        &format!("[package]\nname = {name:?}\nversion = \"0.1.0\"\nedition = \"2024\"\n{extra}"),
    )
    .unwrap();
    dir.write(&format!("{folder}/src/lib.rs"), "pub fn value() {}\n")
        .unwrap();
}

fn graph(dir: &Directory) -> Metadata {
    write_rules(dir, "");
    metadata::read(dir.path(), &["--offline", "--all-features"]).unwrap()
}

#[test]
fn concrete_cpu_packages_pass_without_name_heuristics() {
    let dir = workspace();
    package(&dir, "crates/asset", "worldrunner-asset-id", "");
    package(
        &dir,
        "crates/world",
        "worldrunner-world-model",
        "[dependencies]\nrenamed = { package = \"worldrunner-asset-id\", path = \"../asset\" }",
    );
    check(&graph(&dir)).unwrap();
}

#[test]
fn target_optional_renamed_and_build_layer_edges_are_rejected() {
    for section in [
        "dependencies",
        "build-dependencies",
        "dev-dependencies",
        "target.'cfg(windows)'.dependencies",
    ] {
        let dir = workspace();
        package(&dir, "crates/gfx", "worldrunner-render-scene", "");
        let optional = if section.ends_with(".dependencies") || section == "dependencies" {
            ", optional = true"
        } else {
            ""
        };
        package(
            &dir,
            "crates/world",
            "worldrunner-world-model",
            &format!(
                "[{section}]\nrenamed = {{ package = \"worldrunner-render-scene\", path = \"../gfx\"{optional} }}"
            ),
        );
        let error = check(&graph(&dir)).unwrap_err();
        assert!(error.contains("layer violation"), "{error}");
    }
}

#[test]
fn transitive_gpu_and_clr_dependencies_are_rejected_with_chain() {
    for forbidden in ["wgpu", "netcorehost"] {
        let dir = workspace();
        package(
            &dir,
            "crates/asset",
            "worldrunner-asset-id",
            "[dependencies]\nhelper = { path = \"../../vendor/helper\" }",
        );
        package(
            &dir,
            "vendor/helper",
            "helper",
            &format!(
                "[dependencies]\nbackend = {{ package = {forbidden:?}, path = \"../backend\" }}"
            ),
        );
        package(&dir, "vendor/backend", forbidden, "");
        dir.write("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"vendor/helper\", \"vendor/backend\"]\nresolver = \"2\"\n").unwrap();
        let error = check(&graph(&dir)).unwrap_err();
        assert!(
            error.contains(&format!("worldrunner-asset-id -> helper -> {forbidden}")),
            "{error}"
        );
    }
}

#[test]
fn local_paths_cannot_escape_even_through_nonmember_dependencies() {
    let parent = Directory::new("outside-test").unwrap();
    package(&parent, "outside", "helper", "[workspace]");
    parent
        .write(
            "inside/Cargo.toml",
            "[workspace]\nmembers = [\"crates/*\"]\n",
        )
        .unwrap();
    package(
        &parent,
        "inside/crates/asset",
        "worldrunner-asset-id",
        "[dependencies]\nhelper = { path = \"../../../outside\" }",
    );
    write_rules(&parent, "");
    // write_rules writes at parent root; the check reads rules from the inside root.
    let inside_rules =
        std::fs::read_to_string(parent.path().join(".hn/quality-rules.toml")).unwrap();
    std::fs::create_dir_all(parent.path().join("inside/.hn")).unwrap();
    std::fs::write(
        parent.path().join("inside/.hn/quality-rules.toml"),
        inside_rules,
    )
    .unwrap();
    let data = metadata::read(&parent.path().join("inside"), &["--offline"]).unwrap();
    assert!(check(&data).unwrap_err().contains("escapes workspace"));
}

#[test]
fn engine_cannot_depend_on_tool_and_unknown_members_fail_closed() {
    let dir = workspace();
    package(&dir, "crates/tool", "worldrunner-content-tool", "");
    package(
        &dir,
        "crates/asset",
        "worldrunner-asset-id",
        "[dependencies]\nworldrunner-content-tool = { path = \"../tool\" }",
    );
    assert!(check(&graph(&dir)).unwrap_err().contains("layer violation"));
    package(&dir, "crates/unknown", "unclassified", "");
    assert!(
        check(&graph(&dir))
            .unwrap_err()
            .contains("unclassified workspace package")
    );
}

#[test]
fn facade_probe_distinguishes_optional_gpu_from_unconditional_gpu() {
    let dir = workspace();
    write_rules(&dir, "");
    package(&dir, "crates/gfx", "worldrunner-render-scene", "");
    let dependencies = "[dependencies]\nworldrunner-render-scene = { path = \"../gfx\", optional = true }\n[features]\ndefault = [\"gpu\"]\ngpu = [\"dep:worldrunner-render-scene\"]\n";
    package(&dir, "crates/worldrunner", "worldrunner", dependencies);
    check_facade(dir.path()).unwrap();
    package(
        &dir,
        "crates/worldrunner",
        "worldrunner",
        "[dependencies]\nworldrunner-render-scene = { path = \"../gfx\" }",
    );
    let error = check_facade(dir.path()).unwrap_err();
    assert!(
        error.contains("worldrunner -> worldrunner-render-scene"),
        "{error}"
    );
}

#[test]
fn game_only_consumes_facade_and_engine_never_consumes_game() {
    let dir = workspace();
    dir.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\", \"games/*\"]\n",
    )
    .unwrap();
    package(&dir, "crates/asset", "worldrunner-asset-id", "");
    package(
        &dir,
        "games/example",
        "example",
        "[dependencies]\nworldrunner-asset-id = { path = \"../../crates/asset\" }",
    );
    assert!(check(&graph(&dir)).unwrap_err().contains("layer violation"));
    package(&dir, "games/example", "example", "");
    package(
        &dir,
        "crates/asset",
        "worldrunner-asset-id",
        "[dependencies]\nexample = { path = \"../../games/example\" }",
    );
    assert!(check(&graph(&dir)).unwrap_err().contains("layer violation"));
}

#[test]
fn ci_profiles_select_disjoint_managed_and_gpu_requirements() {
    use crate::commands::{Profile, selection};
    let dir = workspace();
    for (folder, name) in [
        ("asset", "worldrunner-asset-id"),
        ("ffi", "worldrunner-disunity-ffi"),
        ("gfx", "worldrunner-render-scene"),
        ("shadow", "worldrunner-render-shadow"),
        ("host", "worldrunner-scene-viewer"),
        ("managed", "worldrunner-disunity-runtime"),
        ("tool", "xtask"),
        ("worldrunner", "worldrunner"),
    ] {
        package(&dir, &format!("crates/{folder}"), name, "");
    }
    let data = graph(&dir);
    let cpu = selection(&data, Profile::Cpu).unwrap();
    assert!(cpu.contains(&"worldrunner-asset-id".into()));
    assert!(cpu.contains(&"xtask".into()));
    for absent in [
        "worldrunner-render-scene",
        "worldrunner-render-shadow",
        "worldrunner-scene-viewer",
        "worldrunner-disunity-runtime",
        "--workspace",
    ] {
        assert!(!cpu.contains(&absent.into()), "{cpu:?}");
    }
    let gpu = selection(&data, Profile::Gpu).unwrap();
    assert!(gpu.contains(&"worldrunner-render-scene".into()));
    assert!(gpu.contains(&"worldrunner-render-shadow".into()));
    assert!(gpu.contains(&"worldrunner-scene-viewer".into()));
    assert!(gpu.contains(&"worldrunner".into()));
    assert!(!gpu.contains(&"worldrunner-disunity-runtime".into()));
    let managed = selection(&data, Profile::Managed).unwrap();
    assert!(managed.contains(&"worldrunner-disunity-runtime".into()));
    assert!(!managed.contains(&"worldrunner-render-scene".into()));
    assert!(!managed.contains(&"worldrunner-render-shadow".into()));
}

#[test]
fn shared_shadow_backend_is_graphics_and_rejected_from_cpu_graphs() {
    let dir = workspace();
    package(&dir, "crates/shadow", "worldrunner-render-shadow", "");
    package(
        &dir,
        "crates/scene",
        "worldrunner-render-scene",
        "[dependencies]\nworldrunner-render-shadow = { path = \"../shadow\" }",
    );
    let data = graph(&dir);
    assert_eq!(
        workspace_layers(&data).unwrap()["worldrunner-render-shadow"],
        Layer::Graphics
    );
    check(&data).unwrap();
    assert!(forbidden(&rules(dir.path()), "worldrunner-render-shadow"));
    assert!(forbidden(&rules(dir.path()), "worldrunner-render-program"));

    package(
        &dir,
        "crates/asset",
        "worldrunner-asset-id",
        "[dependencies]\nhelper = { path = \"../../vendor/helper\" }",
    );
    package(
        &dir,
        "vendor/helper",
        "helper",
        "[dependencies]\nrenamed = { package = \"worldrunner-render-shadow\", path = \"../../crates/shadow\" }",
    );
    dir.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"vendor/helper\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    let error = check(&graph(&dir)).unwrap_err();
    assert!(
        error.contains("worldrunner-asset-id -> helper -> worldrunner-render-shadow"),
        "{error}"
    );
}

#[test]
fn excluded_game_paths_are_not_an_engine_dependency_escape_hatch() {
    let dir = workspace();
    dir.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"games/example\"]\n",
    )
    .unwrap();
    package(&dir, "games/example", "example", "");
    package(
        &dir,
        "crates/asset",
        "worldrunner-asset-id",
        "[dependencies]\nexample = { path = \"../../games/example\" }",
    );
    let error = check(&graph(&dir)).unwrap_err();
    assert!(error.contains("games/tools path"), "{error}");
}

#[test]
fn facade_probe_uses_the_workspace_lock_without_rewriting_it() {
    let dir = workspace();
    write_rules(&dir, "");
    package(&dir, "crates/worldrunner", "worldrunner", "");
    graph(&dir);
    let lock = dir.path().join("Cargo.lock");
    let original = std::fs::read(&lock).unwrap();
    check_facade(dir.path()).unwrap();
    assert_eq!(std::fs::read(&lock).unwrap(), original);

    // Cargo must actually see the seed, even when its path-only graph could
    // resolve from scratch. A corrupt lock must not silently go unused.
    dir.write("Cargo.lock", "version = 999999\n").unwrap();
    let error = check_facade(dir.path()).unwrap_err();
    assert!(
        error.contains("lock file") || error.contains("lockfile"),
        "{error}"
    );
}

fn with_wgpu(dir: &Directory, folder: &str, name: &str, extra: &str) {
    // A nested-workspace path dependency, like a vendored crates.io wgpu.
    package(dir, "vendor/wgpu", "wgpu", "[workspace]");
    package(dir, folder, name, extra);
}

#[test]
fn engine_wgpu_allowed_for_graphics_viewer_and_play() {
    for (folder, name) in [
        ("crates/gfx", "worldrunner-render-scene"),
        ("crates/host", "worldrunner-scene-viewer"),
        ("crates/play", "worldrunner-play"),
    ] {
        let dir = workspace();
        with_wgpu(
            &dir,
            folder,
            name,
            r#"[dependencies]
wgpu = { path = "../../vendor/wgpu" }"#,
        );
        check(&graph(&dir)).unwrap();
    }
}

#[test]
fn engine_wgpu_rejected_for_tools_facade_managed_and_cpu() {
    for (folder, name) in [
        ("crates/tool", "worldrunner-content-tool"),
        ("crates/xtask", "xtask"),
        ("crates/worldrunner", "worldrunner"),
        ("crates/runtime", "worldrunner-disunity-runtime"),
        ("crates/asset", "worldrunner-asset-id"),
        ("crates/world", "worldrunner-world-model"),
    ] {
        let dir = workspace();
        with_wgpu(
            &dir,
            folder,
            name,
            r#"[dependencies]
wgpu = { path = "../../vendor/wgpu" }"#,
        );
        let error = check(&graph(&dir)).unwrap_err();
        assert!(error.contains(name) && error.contains("wgpu"), "{error}");
    }
}

#[test]
fn engine_wgpu_rejected_across_dependency_kinds() {
    let cases = [
        r#"[dependencies]
gpu = { package = "wgpu", path = "../../vendor/wgpu" }"#,
        r#"[dependencies]
wgpu = { path = "../../vendor/wgpu", optional = true }"#,
        r#"[dev-dependencies]
wgpu = { path = "../../vendor/wgpu" }"#,
        r#"[build-dependencies]
wgpu = { path = "../../vendor/wgpu" }"#,
        r#"[target.'cfg(windows)'.dependencies]
wgpu = { path = "../../vendor/wgpu" }"#,
    ];
    for extra in cases {
        let dir = workspace();
        with_wgpu(&dir, "crates/tool", "worldrunner-content-tool", extra);
        let error = check(&graph(&dir)).unwrap_err();
        assert!(error.contains("wgpu"), "{error}");
    }
}

#[test]
fn engine_wgpu_rejected_when_inherited_from_workspace() {
    let dir = Directory::new("layers-test").unwrap();
    dir.write(
        "Cargo.toml",
        r#"[workspace]
members = ["crates/*"]
exclude = ["vendor/wgpu"]
resolver = "2"
[workspace.dependencies]
wgpu = { path = "vendor/wgpu" }
"#,
    )
    .unwrap();
    with_wgpu(
        &dir,
        "crates/tool",
        "worldrunner-content-tool",
        "[dependencies]
wgpu = { workspace = true }",
    );
    let error = check(&graph(&dir)).unwrap_err();
    assert!(error.contains("wgpu"), "{error}");
}

#[test]
fn wgpu_check_ignores_games_and_non_crates_workspace_members() {
    let dir = workspace();
    dir.write(
        "Cargo.toml",
        r#"[workspace]
members = ["crates/*", "tools/*"]
exclude = ["vendor/wgpu"]
resolver = "2"
"#,
    )
    .unwrap();
    package(&dir, "crates/asset", "worldrunner-asset-id", "");
    with_wgpu(
        &dir,
        "tools/content-tool",
        "worldrunner-content-tool",
        r#"[dependencies]
wgpu = { path = "../../vendor/wgpu" }"#,
    );
    check(&graph(&dir)).unwrap();

    let dir = workspace();
    dir.write(
        "Cargo.toml",
        r#"[workspace]
members = ["crates/*", "games/*"]
exclude = ["vendor/wgpu"]
resolver = "2"
"#,
    )
    .unwrap();
    package(&dir, "crates/asset", "worldrunner-asset-id", "");
    with_wgpu(
        &dir,
        "games/example",
        "example",
        r#"[dependencies]
wgpu = { path = "../../vendor/wgpu" }"#,
    );
    check(&graph(&dir)).unwrap();
}

#[test]
fn unrelated_package_aliased_as_wgpu_is_not_flagged() {
    let dir = workspace();
    package(&dir, "vendor/other", "other-gpu", "[workspace]");
    package(
        &dir,
        "crates/tool",
        "worldrunner-content-tool",
        r#"[dependencies]
wgpu = { package = "other-gpu", path = "../../vendor/other" }"#,
    );
    check(&graph(&dir)).unwrap();
}

fn rules(root: &std::path::Path) -> crate::quality_rules::Layers {
    crate::quality_rules::read(root).unwrap().layers
}

fn write_rules(dir: &Directory, extra: &str) {
    dir.write(
        ".hn/quality-rules.toml",
        &format!(
            "[complexity]\nallow = []\ndeny = [\"clippy::all\"]\n[source_size]\nwarn = 1\nhard = 2\n[shards]\nmax_count = 256\n[formatting]\ncommand_line_budget = 30000\n[layers]\ncpu = [\"foundation\", \"world\", \"bridge\"]\npackages = {{ \"worldrunner-asset-id\" = \"foundation\", \"worldrunner-world-model\" = \"world\", \"worldrunner-render-scene\" = \"graphics\", \"worldrunner-render-shadow\" = \"graphics\", \"worldrunner-render-gpu\" = \"graphics\", \"worldrunner-render-lighting\" = \"graphics\", \"worldrunner-render-post\" = \"graphics\", \"worldrunner-render-program\" = \"graphics\", \"worldrunner-scene-viewer\" = \"host\", \"worldrunner-disunity-runtime\" = \"managed\", \"worldrunner-disunity-ffi\" = \"foundation\", \"worldrunner-content-tool\" = \"tool\", \"xtask\" = \"tool\", \"worldrunner\" = \"facade\", \"worldrunner-play\" = \"tool\" }}\nallowed = {{ foundation = [\"foundation\"], world = [\"foundation\", \"world\"], bridge = [\"foundation\", \"world\", \"bridge\"], graphics = [\"foundation\", \"bridge\", \"graphics\"], facade = [\"foundation\", \"world\", \"bridge\", \"graphics\", \"host\", \"managed\"], host = [\"foundation\", \"world\", \"bridge\", \"graphics\", \"host\", \"managed\"], managed = [\"foundation\", \"managed\"], tool = [\"foundation\", \"world\", \"bridge\", \"graphics\", \"facade\", \"host\", \"managed\", \"tool\"], game = [\"facade\"] }}\nforbidden_prefixes = [\"wgpu\", \"netcorehost\"]\nforbidden_names = [\"worldrunner-render-scene\", \"worldrunner-render-shadow\", \"worldrunner-render-gpu\", \"worldrunner-render-lighting\", \"worldrunner-render-post\", \"worldrunner-render-program\", \"worldrunner-scene-viewer\", \"worldrunner-disunity-runtime\"]\n[[boundaries]]\npackage = \"worldrunner-render-program\"\nadapter = \"unity\"\nfeature = \"unity\"\nforeign_package = \"worldrunner-unity-serialized\"\nforeign_crate = \"worldrunner_unity_serialized\"\nfeature_users = [\"worldrunner-play\"]\n[explicit]\nfile = \".hn/explicit.toml\"\n{extra}"
        ),
    )
    .unwrap();
}

#[test]
fn rules_file_flips_layer_verdict() {
    // Same workspace, same edge: world -> graphics is a violation under the
    // shipped matrix, allowed when the rules file permits it.
    let dir = workspace();
    write_rules(&dir, "");
    package(&dir, "crates/gfx", "worldrunner-render-scene", "");
    package(
        &dir,
        "crates/world",
        "worldrunner-world-model",
        "[dependencies]\nworldrunner-render-scene = { path = \"../gfx\" }",
    );
    assert!(
        check(&graph(&dir)).unwrap_err().contains("layer violation"),
        "baseline rules must reject world -> graphics"
    );
    // Relax only the matrix in the rules file.
    let text = std::fs::read_to_string(dir.path().join(".hn/quality-rules.toml")).unwrap();
    let relaxed = text
        .replace(
            "world = [\"foundation\", \"world\"]",
            "world = [\"foundation\", \"world\", \"graphics\"]",
        )
        .replace(
            "forbidden_names = [\"worldrunner-render-scene\", \"worldrunner-render-shadow\", \"worldrunner-render-gpu\", \"worldrunner-render-lighting\", \"worldrunner-render-post\", \"worldrunner-render-program\", \"worldrunner-scene-viewer\", \"worldrunner-disunity-runtime\"]",
            "forbidden_names = [\"unrelated-name\"]",
        );
    assert_ne!(relaxed, text);
    dir.write(".hn/quality-rules.toml", &relaxed).unwrap();
    check(&metadata::read(dir.path(), &["--offline", "--all-features"]).unwrap()).unwrap();
}

#[test]
fn rules_file_controls_forbidden_cpu_dependencies() {
    let dir = workspace();
    write_rules(&dir, "");
    package(&dir, "crates/asset", "worldrunner-asset-id", "");
    assert!(forbidden(&rules(dir.path()), "worldrunner-render-scene"));
    assert!(forbidden(&rules(dir.path()), "wgpu"));
    let text = std::fs::read_to_string(dir.path().join(".hn/quality-rules.toml")).unwrap();
    // Empty forbidden_names is invalid (fail loud), so use a different name.
    let relaxed = text.replace(
        "forbidden_names = [\"worldrunner-render-scene\", \"worldrunner-render-shadow\", \"worldrunner-render-gpu\", \"worldrunner-render-lighting\", \"worldrunner-render-post\", \"worldrunner-render-program\", \"worldrunner-scene-viewer\", \"worldrunner-disunity-runtime\"]",
        "forbidden_names = [\"something-else\"]",
    );
    dir.write(".hn/quality-rules.toml", &relaxed).unwrap();
    assert!(!forbidden(&rules(dir.path()), "worldrunner-render-scene"));
    assert!(forbidden(&rules(dir.path()), "wgpu"));
}
