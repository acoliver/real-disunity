use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::test_support::{FakeMountExt, ZipSpec, build_zip, fake_table, read_all};
use super::*;
use crate::mounts::{MountAccess, MountPlacement};

#[test]
fn every_spelling_of_the_root_is_the_same() {
    for spelling in ["", ".", "/", "./"] {
        assert_eq!(
            VirtualPath::parse(spelling).unwrap().segments(),
            &[] as &[String]
        );
    }
    for spelling in ["a", "/a", "./a/", "a/.", "a//"] {
        assert_eq!(
            VirtualPath::parse(spelling).unwrap().segments(),
            &["a".to_owned()]
        );
    }
}

#[test]
fn paths_cannot_climb_above_the_root() {
    assert!(matches!(
        VirtualPath::parse("../x"),
        Err(SourceError::PathEscapesRoot(_))
    ));
    assert!(matches!(
        VirtualPath::parse("a/../../x"),
        Err(SourceError::PathEscapesRoot(_))
    ));
    assert_eq!(
        VirtualPath::parse("a/../b").unwrap().segments(),
        &["b".to_owned()]
    );
}

#[test]
fn mounts_at_root_spellings_serve_the_same_files() {
    for spelling in ["", ".", "/", "./"] {
        let (host, mut table) = fake_table();
        host.add_dir(Path::new("root"));
        host.add_file(Path::new("root/file.txt"), b"data");
        table
            .mount_dir(
                spelling,
                "root",
                MountAccess::ReadWrite,
                MountPlacement::Top,
            )
            .unwrap();
        assert_eq!(read_all(&table.root(), "file.txt"), b"data");
    }
}

#[test]
fn missing_file_falls_through_to_the_next_mount() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("upper"));
    host.add_dir(Path::new("lower"));
    host.add_file(Path::new("lower/only.txt"), b"from lower");
    table
        .mount_dir("", "upper", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
        .mount_dir("", "lower", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    assert_eq!(read_all(&table.root(), "only.txt"), b"from lower");
}

#[test]
fn top_and_bottom_control_priority() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("first"));
    host.add_dir(Path::new("second"));
    host.add_file(Path::new("first/shared.txt"), b"first");
    host.add_file(Path::new("second/shared.txt"), b"second");
    table
        .mount_dir("", "first", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
        .mount_dir("", "second", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    assert_eq!(read_all(&table.root(), "shared.txt"), b"first");

    let (host, mut table) = fake_table();
    host.add_dir(Path::new("first"));
    host.add_dir(Path::new("second"));
    host.add_file(Path::new("first/shared.txt"), b"first");
    host.add_file(Path::new("second/shared.txt"), b"second");
    table
        .mount_dir("", "first", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    table
        .mount_dir("", "second", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    assert_eq!(read_all(&table.root(), "shared.txt"), b"second");
}

#[test]
fn above_and_below_place_relative_to_an_anchor() {
    let (host, mut table) = fake_table();
    for name in ["a", "b", "c"] {
        host.add_dir(Path::new(name));
        host.add_file(Path::new(&format!("{name}/shared.txt")), name.as_bytes());
    }
    let anchor = table
        .mount_dir("", "a", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    let above = table
        .mount_dir(
            "",
            "b",
            MountAccess::ReadWrite,
            MountPlacement::Above(anchor),
        )
        .unwrap();
    table
        .mount_dir(
            "",
            "c",
            MountAccess::ReadWrite,
            MountPlacement::Below(anchor),
        )
        .unwrap();
    assert_eq!(read_all(&table.root(), "shared.txt"), b"b");
    table.unmount(above).unwrap();
    assert_eq!(read_all(&table.root(), "shared.txt"), b"a");
    table.unmount(anchor).unwrap();
    assert_eq!(read_all(&table.root(), "shared.txt"), b"c");
    assert!(matches!(
        table.mount_dir(
            "",
            "a",
            MountAccess::ReadWrite,
            MountPlacement::Above(anchor)
        ),
        Err(SourceError::MountNotFound(_))
    ));
}

#[test]
fn equal_position_prefers_more_specific_then_earlier_creation() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("anchor"));
    host.add_dir(Path::new("root"));
    host.add_dir(Path::new("sub"));
    host.add_file(Path::new("root/sub/file.txt"), b"from root");
    host.add_file(Path::new("sub/file.txt"), b"from sub");
    let anchor = table
        .mount_dir("", "anchor", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    table
        .mount_dir(
            "",
            "root",
            MountAccess::ReadWrite,
            MountPlacement::Above(anchor),
        )
        .unwrap();
    table
        .mount_dir(
            "sub",
            "sub",
            MountAccess::ReadWrite,
            MountPlacement::Above(anchor),
        )
        .unwrap();
    assert_eq!(read_all(&table.root(), "sub/file.txt"), b"from sub");

    let (host, mut table) = fake_table();
    host.add_dir(Path::new("anchor"));
    host.add_dir(Path::new("first"));
    host.add_dir(Path::new("second"));
    host.add_file(Path::new("first/shared.txt"), b"first");
    host.add_file(Path::new("second/shared.txt"), b"second");
    let anchor = table
        .mount_dir("", "anchor", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    table
        .mount_dir(
            "",
            "first",
            MountAccess::ReadWrite,
            MountPlacement::Above(anchor),
        )
        .unwrap();
    table
        .mount_dir(
            "",
            "second",
            MountAccess::ReadWrite,
            MountPlacement::Above(anchor),
        )
        .unwrap();
    assert_eq!(read_all(&table.root(), "shared.txt"), b"first");
}

#[test]
fn second_top_mount_wins_over_the_first() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("first"));
    host.add_dir(Path::new("second"));
    host.add_file(Path::new("first/shared.txt"), b"first");
    host.add_file(Path::new("second/shared.txt"), b"second");
    table
        .mount_dir("", "first", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
        .mount_dir("", "second", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    assert_eq!(read_all(&table.root(), "shared.txt"), b"second");
}

#[test]
fn second_bottom_mount_loses_to_the_first() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("first"));
    host.add_dir(Path::new("second"));
    host.add_file(Path::new("first/shared.txt"), b"first");
    host.add_file(Path::new("second/shared.txt"), b"second");
    table
        .mount_dir("", "first", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    table
        .mount_dir("", "second", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    assert_eq!(read_all(&table.root(), "shared.txt"), b"first");
}

#[test]
fn unmount_works_once_and_old_ids_do_not_remove_new_mounts() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_file(Path::new("root/file.txt"), b"data");
    let old = table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table.unmount(old).unwrap();
    assert!(matches!(
        table.unmount(old),
        Err(SourceError::MountNotFound(_))
    ));
    let new = table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    assert_ne!(old, new);
    assert!(matches!(
        table.unmount(old),
        Err(SourceError::MountNotFound(_))
    ));
    assert_eq!(read_all(&table.root(), "file.txt"), b"data");
    table.unmount(new).unwrap();
}

#[test]
fn a_directory_can_be_mounted_at_a_second_virtual_path() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_file(Path::new("root/file.txt"), b"data");
    table
        .mount_dir("one", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
        .mount_dir("two", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let handle = table.root();
    assert_eq!(read_all(&handle, "one/file.txt"), b"data");
    assert_eq!(read_all(&handle, "two/file.txt"), b"data");
}

#[test]
fn listings_merge_dedupe_and_keep_first_encounter_order() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("upper"));
    host.add_dir(Path::new("lower"));
    host.add_file(Path::new("upper/a.txt"), b"a");
    host.add_file(Path::new("upper/shared.txt"), b"upper");
    host.add_file(Path::new("lower/shared.txt"), b"lower");
    host.add_file(Path::new("lower/b.txt"), b"b");
    table
        .mount_dir("", "upper", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
        .mount_dir("", "lower", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    let listing = table.root().read_dir().unwrap();
    assert_eq!(
        listing,
        vec![
            DirEntry {
                name: "a.txt".to_owned(),
                kind: EntryKind::File
            },
            DirEntry {
                name: "shared.txt".to_owned(),
                kind: EntryKind::File
            },
            DirEntry {
                name: "b.txt".to_owned(),
                kind: EntryKind::File
            },
        ]
    );
}

#[test]
fn stat_reports_size_and_kind() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_dir(Path::new("root/sub"));
    host.add_file(Path::new("root/file.txt"), b"hello");
    table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let handle = table.root();
    assert_eq!(
        handle.stat("file.txt").unwrap(),
        Stat {
            size: 5,
            kind: EntryKind::File
        }
    );
    assert_eq!(
        handle.stat("sub").unwrap(),
        Stat {
            size: 0,
            kind: EntryKind::Directory
        }
    );
}

#[test]
fn permission_error_in_upper_mount_stops_the_search() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("upper"));
    host.add_dir(Path::new("lower"));
    host.add_file(Path::new("upper/file.txt"), b"upper");
    host.add_file(Path::new("lower/file.txt"), b"lower");
    host.fail_open(
        Path::new("upper/file.txt"),
        std::io::ErrorKind::PermissionDenied,
    );
    table
        .mount_dir("", "upper", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
        .mount_dir("", "lower", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    match table.root().open_file("file.txt") {
        Err(SourceError::Lookup { source, .. }) => {
            assert!(
                matches!(source, crate::error::LookupSource::Io(ref inner) if inner.kind() == std::io::ErrorKind::PermissionDenied)
            );
        }
        other => panic!("expected a lookup error, got {other:?}"),
    }
}

#[test]
fn kept_handle_reads_after_unmount() {
    let dir = real_dir("kept-handle");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("file.txt"), b"kept").unwrap();
    let mut table = MountTable::new(Arc::new(RealHostFs));
    let id = table
        .mount_dir("", &dir, MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let handle = table.root();
    table.unmount(id).unwrap();
    assert_eq!(read_all(&handle, "file.txt"), b"kept");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn kept_handle_ignores_a_replacement_mount() {
    let first = real_dir("replacement-first");
    let second = real_dir("replacement-second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(first.join("file.txt"), b"first").unwrap();
    std::fs::write(second.join("file.txt"), b"second").unwrap();
    let mut table = MountTable::new(Arc::new(RealHostFs));
    let old = table
        .mount_dir("", &first, MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let handle = table.root();
    table.unmount(old).unwrap();
    table
        .mount_dir("", &second, MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    assert_eq!(read_all(&handle, "file.txt"), b"first");
    assert_eq!(read_all(&table.root(), "file.txt"), b"second");
    std::fs::remove_dir_all(&first).unwrap();
    std::fs::remove_dir_all(&second).unwrap();
}

#[test]
fn kept_handle_survives_table_drop() {
    let dir = real_dir("table-drop");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("file.txt"), b"survives").unwrap();
    let handle = {
        let mut table = MountTable::new(Arc::new(RealHostFs));
        table
            .mount_dir("", &dir, MountAccess::ReadWrite, MountPlacement::Top)
            .unwrap();
        table.root()
    };
    assert_eq!(read_all(&handle, "file.txt"), b"survives");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cloned_handle_keeps_working_after_unmount() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_file(Path::new("root/file.txt"), b"data");
    let id = table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let snapshot = table.root();
    table.unmount(id).unwrap();
    assert_eq!(read_all(&snapshot, "file.txt"), b"data");
}

#[test]
fn read_only_handle_stays_read_only_through_clone_and_subdirectory() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_dir(Path::new("root/sub"));
    host.add_file(Path::new("root/sub/file.txt"), b"data");
    table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let handle = table.root().read_only();
    assert!(handle.is_read_only());
    assert!(handle.clone().is_read_only());
    assert!(handle.subdirectory("sub").unwrap().is_read_only());
    assert!(matches!(
        handle.create_write("new.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        handle.write_atomic("new.txt", b"x"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        handle.replace("new.txt", b"x"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        handle.remove("sub/file.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
}

#[test]
fn zip_mount_can_be_shadowed_by_directory_mount() {
    let bytes = build_zip(&[ZipSpec::stored("file.txt", b"from zip")]);
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_file(Path::new("root/file.txt"), b"from dir");
    host.add_file(Path::new("archive.zip"), &bytes);
    table
        .mount_zip_path(
            "",
            "archive.zip",
            MountPlacement::Bottom,
            ZipLimits::default(),
        )
        .unwrap();
    table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    assert_eq!(read_all(&table.root(), "file.txt"), b"from dir");
}

fn real_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("rd2d-mounts-{name}-{}", std::process::id()))
}

#[test]
fn host_dir_handle_works_without_a_mount() {
    let (host, table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_file(Path::new("root/file.txt"), b"data");
    let handle = table.host_dir("root", MountAccess::ReadWrite);
    assert_eq!(read_all(&handle, "file.txt"), b"data");
    let read_only = table.host_dir("root", MountAccess::ReadOnly);
    assert!(read_only.is_read_only());
    assert!(matches!(
        read_only.create_write("new.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
}

#[test]
fn handle_mounted_at_second_path_serves_and_stays_read_only() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_file(Path::new("root/file.txt"), b"data");
    table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let read_only = table.root().read_only();
    table
        .mount_handle("alias", &read_only, MountPlacement::Top)
        .unwrap();
    let handle = table.root();
    assert_eq!(read_all(&handle, "alias/file.txt"), b"data");
    assert!(matches!(
        handle.create_write("alias/new.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        handle.replace("alias/file.txt", b"changed"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        handle.remove("alias/file.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
}

#[test]
fn mount_zip_from_handle_finds_archive_through_mounts() {
    let bytes = build_zip(&[ZipSpec::stored("inner.txt", b"inner")]);
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_file(Path::new("root/archive.zip"), &bytes);
    table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let source = table.root();
    table
        .mount_zip(
            "",
            &source,
            "archive.zip",
            MountPlacement::Top,
            ZipLimits::default(),
        )
        .unwrap();
    assert_eq!(read_all(&table.root(), "inner.txt"), b"inner");
}

#[test]
fn overlay_zip_from_handle_name_overlays_relative_to_handle() {
    let bytes = build_zip(&[ZipSpec::stored("overlaid.txt", b"overlay")]);
    let (host, table) = fake_table();
    let mut table = table;
    host.add_dir(Path::new("root"));
    host.add_dir(Path::new("root/sub"));
    host.add_file(Path::new("root/sub/archive.zip"), &bytes);
    table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let sub = table.root().subdirectory("sub").unwrap();
    let overlaid = sub
        .overlay_zip("assets", "archive.zip", ZipLimits::default())
        .unwrap();
    assert_eq!(read_all(&overlaid, "assets/overlaid.txt"), b"overlay");
}

#[test]
fn permission_error_in_stat_stops_the_search() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("upper"));
    host.add_dir(Path::new("lower"));
    host.add_file(Path::new("upper/file.txt"), b"upper");
    host.add_file(Path::new("lower/file.txt"), b"lower");
    host.fail_metadata(
        Path::new("upper/file.txt"),
        std::io::ErrorKind::PermissionDenied,
    );
    table
        .mount_dir("", "upper", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
        .mount_dir("", "lower", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    assert!(matches!(
        table.root().stat("file.txt"),
        Err(SourceError::Lookup { .. })
    ));
    assert!(matches!(
        table.root().open_file("file.txt"),
        Err(SourceError::Lookup { .. })
    ));
}

#[test]
fn permission_error_in_read_dir_stops_the_search() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("upper"));
    host.add_dir(Path::new("lower"));
    host.add_file(Path::new("lower/file.txt"), b"lower");
    host.fail_read_dir(Path::new("upper"), std::io::ErrorKind::PermissionDenied);
    table
        .mount_dir("", "upper", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
        .mount_dir("", "lower", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    assert!(matches!(
        table.root().read_dir(),
        Err(SourceError::Lookup { .. })
    ));
}

#[test]
fn file_in_the_middle_of_a_path_falls_through() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("upper"));
    host.add_dir(Path::new("lower"));
    host.add_file(Path::new("upper/file.txt"), b"upper");
    host.add_file(Path::new("lower/file.txt/inner.txt"), b"lower");
    table
        .mount_dir("", "upper", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
        .mount_dir("", "lower", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    assert_eq!(read_all(&table.root(), "file.txt/inner.txt"), b"lower");
}

#[test]
fn directory_handle_and_mount_table_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<DirHandle>();
    assert_send_sync::<MountTable>();
}
