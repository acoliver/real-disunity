use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use super::{Metadata, canonical, facade_graph_with_cargo, read_with_cargo};
use crate::scratch::Directory;
use serde_json::json;

const CRATE_NAME: &str = "facade-probe-fixture";
const VERSION: &str = "0.1.0";
const CHECKSUM: &str = "def0ca9ebece387c76222b3c6b8dc17b841a5460245787aa2bc296320d8bebb6";

#[test]
fn facade_probe_resolves_a_yanked_release_only_with_the_workspace_lock() {
    let fixture = Directory::new("yanked-facade-test").unwrap();
    let root = fixture.path().join("source");
    write_workspace(&fixture);
    write_registry(&fixture);

    // Resolve the live release in the source workspace before yanking it.
    write_index(&fixture, false);
    read_with_cargo(
        &root,
        &["--offline", "--all-features"],
        cargo(&fixture, "seed-home"),
    )
    .unwrap();
    let lock = root.join("Cargo.lock");
    let original = fs::read(&lock).unwrap();
    fs::remove_file(&lock).unwrap();
    let live = facade_graph_with_cargo(&root, cargo(&fixture, "seed-home")).unwrap();
    assert_cpu_consumer(&live, &root);
    assert!(!lock.exists());

    // The probes get a separate Cargo home that has never seen the live index.
    write_index(&fixture, true);
    let error = facade_graph_with_cargo(&root, cargo(&fixture, "probe-home")).unwrap_err();
    assert!(error.contains(CRATE_NAME), "{error}");
    assert!(error.contains("version 0.1.0 is yanked"), "{error}");
    assert!(!lock.exists());

    fs::write(&lock, &original).unwrap();
    let seeded = facade_graph_with_cargo(&root, cargo(&fixture, "probe-home")).unwrap();
    assert_eq!(fs::read(&lock).unwrap(), original);
    assert_cpu_consumer(&seeded, &root);
}

fn assert_cpu_consumer(graph: &Metadata, root: &Path) {
    assert_ne!(graph.workspace_root, canonical(root).unwrap());
    assert_eq!(graph.workspace_members.len(), 1);
    let packages: BTreeSet<_> = graph.packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        packages,
        BTreeSet::from([CRATE_NAME, "quality-facade-probe", "worldrunner"])
    );
}

fn write_workspace(fixture: &Directory) {
    fixture
        .write(
            "source/Cargo.toml",
            "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"3\"\n",
        )
        .unwrap();
    write_package(
        fixture,
        "worldrunner",
        "worldrunner",
        &format!(
            "[dependencies]\n{CRATE_NAME} = {VERSION:?}\n\
             worldrunner-render-scene = {{ path = \"../gfx\", optional = true }}\n\
             [features]\ndefault = [\"dep:worldrunner-render-scene\"]\n"
        ),
    );
    write_package(fixture, "gfx", "worldrunner-render-scene", "");
}

fn write_package(fixture: &Directory, folder: &str, name: &str, extra: &str) {
    let folder = format!("source/crates/{folder}");
    fixture
        .write(
            &format!("{folder}/Cargo.toml"),
            &format!(
                "[package]\nname = {name:?}\nversion = \"0.1.0\"\nedition = \"2024\"\n{extra}"
            ),
        )
        .unwrap();
    fixture.write(&format!("{folder}/src/lib.rs"), "").unwrap();
}

fn write_registry(fixture: &Directory) {
    fixture
        .write(
            ".cargo/config.toml",
            "[source.crates-io]\nreplace-with = \"facade-fixture\"\n\
             [source.facade-fixture]\nlocal-registry = \"registry\"\n",
        )
        .unwrap();
    let registry = fixture.path().join("registry");
    fs::create_dir(&registry).unwrap();
    fs::write(
        registry.join(format!("{CRATE_NAME}-{VERSION}.crate")),
        ARCHIVE,
    )
    .unwrap();
}

fn write_index(fixture: &Directory, yanked: bool) {
    let entry = json!({
        "name": CRATE_NAME, "vers": VERSION, "deps": [], "cksum": CHECKSUM,
        "features": {}, "yanked": yanked,
    });
    fixture
        .write(
            &format!("registry/index/fa/ca/{CRATE_NAME}"),
            &format!("{entry}\n"),
        )
        .unwrap();
}

fn cargo(fixture: &Directory, home: &str) -> Command {
    let root = canonical(fixture.path()).unwrap();
    let cargo = Path::new(env!("CARGO"));
    let rustc = cargo.with_file_name(format!("rustc{}", std::env::consts::EXE_SUFFIX));
    let mut command = Command::new(cargo);
    command
        .env_clear()
        .env("RUSTC", rustc)
        .env("CARGO_HOME", root.join(home))
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_INCREMENTAL", "0")
        .arg("--config")
        .arg(root.join(".cargo/config.toml"));
    for name in ["TMPDIR", "TMP", "TEMP"] {
        command.env(name, &root);
    }
    command
}

// Gzipped .crate containing the name/version/edition manifest and a one-line src/lib.rs.
// Keeping the bytes fixed lets Cargo verify the index checksum without a test dependency.
const ARCHIVE: &[u8] = b"\
    \x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xff\xed\xd3\xb1\x8a\xc2\x40\x10\xc6\
    \xf1\xad\xf3\x14\x4b\x2a\xaf\x48\xdc\x5d\x83\x56\x56\xf7\x18\x87\xc5\x26\
    \xee\x4a\xb8\x98\x84\x4d\x22\x07\x87\xef\x6e\x0c\x62\x21\x5a\xc9\x09\x72\
    \xff\x5f\x33\xc3\x30\x30\xcd\x7c\xde\x16\x76\xeb\x92\x36\x34\xb9\x4b\x7c\
    \xf9\xd3\x0f\xc1\x25\x2a\xd5\xa9\x9a\x7f\xda\xb0\x6b\xd2\xbe\xd9\x57\xe2\
    \x39\x6a\xb4\xcc\xb2\xa9\x8e\x6e\xab\xd2\x7a\x71\xed\xa7\xb9\xce\x16\x7a\
    \x29\xa4\x12\x2f\x30\x74\xbd\x0d\xe3\x79\xf1\x3f\x7d\xb5\xb6\xf8\xb6\x3b\
    \xb7\x89\x6a\xbb\x77\x72\x2d\x63\x7f\xe7\x23\xe2\xe8\xe0\x42\x57\x36\xf5\
    \x79\x61\xfa\x8e\x38\x72\xdb\xb2\xbf\x4c\x8c\x32\x59\x1c\x09\xbc\x1f\xff\
    \x38\xff\x5d\x28\xe6\x55\x99\xa7\xa1\xfb\xe3\xfc\x2b\x63\x6e\xf3\x6f\x56\
    \x8a\xfc\xbf\x42\x3b\xe4\xd2\xd7\xf2\x60\xab\xc1\xcd\x3e\xe4\xef\x91\x18\
    \x03\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\xbc\x95\x13\x3e\xf9\x02\
    \xd7\x00\x28\x00\x00";
