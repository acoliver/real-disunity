use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;

use crate::logical::{LogicalCatalogBuilder, LogicalCatalogError, LogicalEntry};
use worldrunner_package::{DirHandle, MountPlacement, MountTable, RealHostFs};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TestKind {
    Texture,
    Audio,
}

fn test_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("rd2d-logical-{name}-{}", std::process::id()))
}

fn mounted_handle(name: &str) -> (MountTable, DirHandle, PathBuf) {
    let dir = test_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("payload.bin"), b"payload bytes").unwrap();
    let mut table = MountTable::new(Arc::new(RealHostFs));
    table
        .mount_dir(
            "",
            &dir,
            worldrunner_package::MountAccess::ReadWrite,
            MountPlacement::Top,
        )
        .unwrap();
    let handle = table.root();
    (table, handle, dir)
}

fn entry(
    key: &str,
    kind: TestKind,
    descriptor: &str,
    source: &DirHandle,
    index_name: &str,
) -> LogicalEntry<TestKind> {
    LogicalEntry {
        key: key.to_owned(),
        kind,
        descriptor: descriptor.to_owned(),
        source: source.clone(),
        index_name: index_name.to_owned(),
    }
}

#[test]
fn later_entry_replaces_earlier_including_kind() {
    let (_table, handle, dir) = mounted_handle("replace");
    let mut builder = LogicalCatalogBuilder::new();
    builder.add(entry(
        "asset.one",
        TestKind::Texture,
        "first",
        &handle,
        "index-a",
    ));
    builder.add(entry(
        "asset.one",
        TestKind::Audio,
        "second",
        &handle,
        "index-b",
    ));
    let catalog = builder.finish();
    let resolved = catalog.resolve("asset.one", &TestKind::Audio).unwrap();
    assert_eq!(resolved.descriptor, "second");
    assert_eq!(resolved.index_name, "index-b");
    assert_eq!(resolved.revision, catalog.id());
    assert_eq!(resolved.kind, TestKind::Audio);
    assert!(matches!(
        catalog.resolve("asset.one", &TestKind::Texture),
        Err(LogicalCatalogError::WrongKind { .. })
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn missing_key_and_wrong_kind_are_distinct_and_name_the_revision() {
    let (_table, handle, dir) = mounted_handle("errors");
    let mut builder = LogicalCatalogBuilder::new();
    builder.add(entry(
        "asset.one",
        TestKind::Texture,
        "desc",
        &handle,
        "index",
    ));
    let catalog = builder.finish();
    match catalog.resolve("asset.missing", &TestKind::Texture) {
        Err(LogicalCatalogError::NotFound { key, revision }) => {
            assert_eq!(key, "asset.missing");
            assert_eq!(revision, catalog.id());
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
    match catalog.resolve("asset.one", &TestKind::Audio) {
        Err(LogicalCatalogError::WrongKind { key, revision, .. }) => {
            assert_eq!(key, "asset.one");
            assert_eq!(revision, catalog.id());
        }
        other => panic!("expected WrongKind, got {other:?}"),
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn remove_reports_whether_the_key_was_present() {
    let (_table, handle, dir) = mounted_handle("remove");
    let mut builder = LogicalCatalogBuilder::new();
    builder.add(entry(
        "asset.one",
        TestKind::Texture,
        "desc",
        &handle,
        "index",
    ));
    assert!(builder.remove("asset.one"));
    assert!(!builder.remove("asset.one"));
    assert!(!builder.remove("asset.never"));
    let catalog = builder.finish();
    assert!(catalog.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn sibling_revisions_have_distinct_ids_and_trace_to_the_base() {
    let (_table, handle, dir) = mounted_handle("siblings");
    let mut builder = LogicalCatalogBuilder::new();
    builder.add(entry(
        "asset.one",
        TestKind::Texture,
        "base",
        &handle,
        "index",
    ));
    let base = builder.finish();
    let mut left = base.revise();
    left.add(entry(
        "asset.left",
        TestKind::Texture,
        "left",
        &handle,
        "index",
    ));
    let left = left.finish();
    let mut right = base.revise();
    right.add(entry(
        "asset.right",
        TestKind::Texture,
        "right",
        &handle,
        "index",
    ));
    let right = right.finish();
    assert_ne!(left.id(), right.id());
    assert_ne!(left.id(), base.id());
    assert_eq!(left.base(), Some(base.id()));
    assert_eq!(right.base(), Some(base.id()));
    assert_eq!(base.base(), None);
    assert!(!base.contains("asset.left"));
    assert!(!base.contains("asset.right"));
    assert!(left.contains("asset.left"));
    assert!(!left.contains("asset.right"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn resolved_resource_stays_readable_after_catalog_drop_and_unmount() {
    let dir = test_dir("drop");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("payload.bin"), b"payload bytes").unwrap();
    let mut table = MountTable::new(Arc::new(RealHostFs));
    let id = table
        .mount_dir(
            "",
            &dir,
            worldrunner_package::MountAccess::ReadWrite,
            MountPlacement::Top,
        )
        .unwrap();
    let mut builder = LogicalCatalogBuilder::new();
    builder.add(entry(
        "asset.one",
        TestKind::Texture,
        "payload.bin",
        &table.root(),
        "index",
    ));
    let catalog = builder.finish();
    let resolved = catalog.resolve("asset.one", &TestKind::Texture).unwrap();
    drop(catalog);
    table.unmount(id).unwrap();
    let mut stream = resolved.source.open_file(&resolved.descriptor).unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"payload bytes");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn stale_revision_does_not_see_later_edits() {
    let (_table, handle, dir) = mounted_handle("stale");
    let mut builder = LogicalCatalogBuilder::new();
    builder.add(entry(
        "asset.one",
        TestKind::Texture,
        "base",
        &handle,
        "index",
    ));
    let base = builder.finish();
    let mut revised = base.revise();
    revised.add(entry("asset.two", TestKind::Audio, "new", &handle, "index"));
    let revised = revised.finish();
    assert!(matches!(
        base.resolve("asset.two", &TestKind::Audio),
        Err(LogicalCatalogError::NotFound { .. })
    ));
    assert_eq!(
        revised
            .resolve("asset.two", &TestKind::Audio)
            .unwrap()
            .descriptor,
        "new"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
