use std::{cell::Cell, fs, io, path::Path, time::SystemTime};

use super::identity::BuildIdentity;
use super::{Catalog, Input, Summary, reuse};
use crate::PlayError;

struct Fixture {
    temp: tempfile::TempDir,
    calls: Cell<usize>,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("Data/Resources")).unwrap();
        for path in [
            "globalgamemanagers",
            "sharedassets0.assets.resS",
            "Resources/external",
        ] {
            fs::write(temp.path().join("Data").join(path), b"original").unwrap();
        }
        Self {
            temp,
            calls: Cell::new(0),
        }
    }

    fn cache(&self) -> std::path::PathBuf {
        self.temp.path().join("resource-cache")
    }

    fn get(&self, layout: &[u8], revision: u32) -> Catalog {
        reuse(
            &self.cache(),
            &Input {
                data: &self.temp.path().join("Data"),
                layout,
                revision,
                build: BuildIdentity::test("play", 1),
            },
            |stage| {
                self.calls.set(self.calls.get() + 1);
                fs::create_dir_all(stage.join("resources")).unwrap();
                fs::write(stage.join("resources/0.json"), br#"{"data":"example"}"#).unwrap();
                fs::write(
                    stage.join("resources.json"),
                    br#"{"entries":[],"assets":[],"differences":[]}"#,
                )
                .unwrap();
                Ok(Summary {
                    entries: 0,
                    assets: 0,
                    differences: vec!["kept diagnostic".into()],
                })
            },
        )
        .unwrap()
    }
}

fn output(catalog: &Catalog) -> [Vec<u8>; 2] {
    let directory = catalog.path.parent().unwrap();
    ["resources.json", "resources/0.json"].map(|file| fs::read(directory.join(file)).unwrap())
}

#[test]
fn complete_generation_hits_without_planning_and_keeps_bytes_and_diagnostics() {
    let fixture = Fixture::new();
    let cold = fixture.get(b"{}", 1);
    let expected = output(&cold);
    assert!(!cold.hit);
    let warm = fixture.get(b"{}", 1);
    assert_eq!(fixture.calls.get(), 1, "hit ran the planner");
    assert!(warm.hit);
    assert_eq!(warm.path, cold.path);
    assert_eq!(output(&warm), expected);
    assert_eq!(warm.summary.differences, ["kept diagnostic"]);
}

#[test]
fn layout_bytes_importer_revision_and_input_lookup_changes_get_new_generations() {
    let fixture = Fixture::new();
    let first = fixture.get(b"{}", 1);
    let layout = fixture.get(b"{}\n", 1);
    let version = fixture.get(b"{}\n", 2);
    assert_ne!(first.path, layout.path, "layout bytes were ignored");
    assert_ne!(layout.path, version.path, "importer revision was ignored");
    let data = fixture.temp.path().join("Data");
    fs::write(data.join("external"), b"original").unwrap();
    let lookup = fixture.get(b"{}\n", 2);
    assert_ne!(
        version.path, lookup.path,
        "a new higher-priority external was ignored"
    );
    let stream = data.join("sharedassets0.assets.resS");
    fs::write(&stream, b"replaced").unwrap();
    fs::File::options()
        .write(true)
        .open(&stream)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    let changed = fixture.get(b"{}\n", 2);
    assert_ne!(
        lookup.path, changed.path,
        "same-sized stream replacement was ignored"
    );
    fs::write(data.join("globalgamemanagers"), b"changed serialized file").unwrap();
    let managers = fixture.get(b"{}\n", 2);
    assert_ne!(
        changed.path, managers.path,
        "serialized file replacement was ignored"
    );
    assert_eq!(fixture.calls.get(), 6);
}

#[test]
fn missing_or_damaged_sidecars_and_catalogs_rebuild() {
    let fixture = Fixture::new();
    let cold = fixture.get(b"{}", 1);
    let expected = output(&cold);
    let sidecar = cold.path.parent().unwrap().join("resources/0.json");
    fs::remove_file(&sidecar).unwrap();
    let repaired = fixture.get(b"{}", 1);
    assert!(!repaired.hit);
    assert_eq!(output(&repaired), expected);
    fs::write(&sidecar, b"too short").unwrap();
    let repaired = fixture.get(b"{}", 1);
    assert!(!repaired.hit);
    assert_eq!(output(&repaired), expected);
    fs::write(&cold.path, b"invalid catalog").unwrap();
    let repaired = fixture.get(b"{}", 1);
    assert!(!repaired.hit);
    assert_eq!(output(&repaired), expected);
    assert_eq!(fixture.calls.get(), 4);
    assert!(
        fixture.get(b"{}", 1).hit,
        "repaired generation was not reusable"
    );
}

#[test]
fn failed_plans_do_not_publish_a_generation() {
    let fixture = Fixture::new();
    let data = fixture.temp.path().join("Data");
    let result = reuse(
        &fixture.cache(),
        &Input {
            data: &data,
            layout: b"{}",
            revision: 1,
            build: BuildIdentity::test("play", 1),
        },
        |stage: &Path| {
            fs::write(stage.join("resources.json"), b"partial").unwrap();
            Err(PlayError::Io(
                stage.to_owned(),
                io::Error::other("failed plan"),
            ))
        },
    );
    assert!(result.is_err());
    assert!(
        !fs::read_dir(fixture.cache()).unwrap().any(|entry| entry
            .unwrap()
            .file_type()
            .unwrap()
            .is_dir())
    );
    assert!(!fixture.get(b"{}", 1).hit);
}

#[test]
fn build_identity_hits_same_build_and_rebuilds_for_a_changed_build() {
    let fixture = Fixture::new();
    let first = fixture.get(b"{}", 1);
    assert!(fixture.get(b"{}", 1).hit);
    let changed = reuse(
        &fixture.cache(),
        &Input {
            data: &fixture.temp.path().join("Data"),
            layout: b"{}",
            revision: 1,
            build: BuildIdentity::test("play", 2),
        },
        |stage| {
            fixture.calls.set(fixture.calls.get() + 1);
            fs::create_dir_all(stage.join("resources")).unwrap();
            fs::write(stage.join("resources/0.json"), b"sidecar").unwrap();
            fs::write(stage.join("resources.json"), b"catalog").unwrap();
            Ok(Summary {
                entries: 0,
                assets: 0,
                differences: Vec::new(),
            })
        },
    )
    .unwrap();
    assert!(!changed.hit, "changed build identity reused a plan");
    assert_ne!(first.path, changed.path);
    assert_eq!(fixture.calls.get(), 2);
}

#[test]
fn publishing_generation_removes_prior_children_without_following_symlinks() {
    let fixture = Fixture::new();
    let outside = fixture.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), b"safe").unwrap();
    let first = fixture.get(b"{}", 1);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, fixture.cache().join("external-link")).unwrap();
    let second = fixture.get(b"{}\n", 1);
    assert!(!first.path.parent().unwrap().exists(), "key A was retained");
    assert!(second.path.exists(), "key B is missing");
    assert!(outside.join("keep").exists(), "cleanup followed a symlink");
    #[cfg(unix)]
    assert!(!fixture.cache().join("external-link").exists());
}
