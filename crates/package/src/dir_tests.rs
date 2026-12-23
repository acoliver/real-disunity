use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

use super::test_support::{FakeHost, FakeMountExt, ZipSpec, build_zip, fake_table, read_all};
use super::*;
use crate::mounts::{MountAccess, MountPlacement};

fn mounted(host: &Arc<FakeHost>, root: &str) -> MountTable {
    host.add_dir(Path::new(root));
    let mut table = MountTable::new(host.clone() as Arc<dyn HostFs>);
    table
        .mount_dir("", root, MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    table
}

#[test]
fn seeks_from_start_current_and_end() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/file.txt"), b"0123456789");
    let mut stream = table.root().open_file("file.txt").unwrap();
    assert_eq!(stream.seek(SeekFrom::Start(4)).unwrap(), 4);
    let mut buffer = [0_u8; 3];
    stream.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"456");
    assert_eq!(stream.seek(SeekFrom::Current(2)).unwrap(), 9);
    assert_eq!(stream.seek(SeekFrom::End(-2)).unwrap(), 8);
    stream.read_exact(&mut buffer[..2]).unwrap();
    assert_eq!(&buffer[..2], b"89");
}

#[test]
fn failed_seek_leaves_position_unchanged() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/file.txt"), b"0123456789");
    let mut stream = table.root().open_file("file.txt").unwrap();
    assert_eq!(stream.seek(SeekFrom::Start(3)).unwrap(), 3);
    assert!(stream.seek(SeekFrom::End(-100)).is_err());
    let mut buffer = [0_u8; 1];
    stream.read_exact(&mut buffer).unwrap();
    assert_eq!(buffer, [b'3']);
}

#[test]
fn seeking_past_the_end_reads_zero_bytes() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/file.txt"), b"data");
    let mut stream = table.root().open_file("file.txt").unwrap();
    stream.seek(SeekFrom::Start(100)).unwrap();
    let mut buffer = [0_u8; 4];
    assert_eq!(stream.read(&mut buffer).unwrap(), 0);
}

#[test]
fn short_reads_still_deliver_the_full_content() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/file.txt"), b"0123456789");
    host.set_short_read(2);
    let mut stream = table.root().open_file("file.txt").unwrap();
    let mut collected = Vec::new();
    let mut buffer = [0_u8; 4];
    loop {
        let read = stream.read(&mut buffer).unwrap();
        if read == 0 {
            break;
        }
        collected.extend_from_slice(&buffer[..read]);
    }
    assert_eq!(collected, b"0123456789");
}

#[test]
fn write_stream_writes_any_length() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    let mut stream = table.root().create_write("file.txt").unwrap();
    let payload: Vec<u8> = (0..1000)
        .map(|index| u8::try_from(index % 256).unwrap())
        .collect();
    for chunk in payload.chunks(37) {
        stream.write_all(chunk).unwrap();
    }
    stream.finish().unwrap();
    assert_eq!(host.file_bytes(Path::new("root/file.txt")), Some(payload));
}

#[test]
fn write_target_is_fixed_when_the_stream_opens() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    let id = table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let mut stream = table.root().create_write("file.txt").unwrap();
    table.unmount(id).unwrap();
    stream.write_all(b"fixed").unwrap();
    stream.finish().unwrap();
    assert_eq!(
        host.file_bytes(Path::new("root/file.txt")),
        Some(b"fixed".to_vec())
    );
}

#[test]
fn write_atomic_removes_partial_file_when_write_fails_partway() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.set_write_fail_after(3);
    host.refuse_remove_open_writer();
    let result = table.root().write_atomic("file.txt", b"0123456789");
    assert!(
        matches!(result, Err(SourceError::Io(error)) if error.to_string() == "injected write failure")
    );
    assert!(!host.has_file(Path::new("root/file.txt")));
}

#[test]
fn write_atomic_removes_partial_file_when_finish_fails() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.set_flush_fails(true);
    let result = table.root().write_atomic("file.txt", b"data");
    assert!(
        matches!(result, Err(SourceError::Io(error)) if error.to_string() == "injected flush failure")
    );
    assert!(!host.has_file(Path::new("root/file.txt")));
}

#[test]
fn write_stream_finish_reports_flush_errors() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.set_flush_fails(true);
    let mut stream = table.root().create_write("file.txt").unwrap();
    stream.write_all(b"data").unwrap();
    let error = stream.finish().unwrap_err();
    assert_eq!(error.to_string(), "injected flush failure");
}

#[test]
fn write_atomic_writes_complete_content() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    table.root().write_atomic("file.txt", b"complete").unwrap();
    assert_eq!(read_all(&table.root(), "file.txt"), b"complete");
}

#[test]
fn replace_stages_and_renames_over_the_target() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/file.txt"), b"old");
    table.root().replace("file.txt", b"new").unwrap();
    assert_eq!(
        host.file_bytes(Path::new("root/file.txt")),
        Some(b"new".to_vec())
    );
}

#[test]
fn replace_leaves_target_unchanged_when_staging_fails() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/file.txt"), b"old");
    host.fail_create_containing(".staging-");
    let result = table.root().replace("file.txt", b"new");
    assert!(
        matches!(result, Err(SourceError::Io(error)) if error.to_string() == "injected create failure")
    );
    assert_eq!(
        host.file_bytes(Path::new("root/file.txt")),
        Some(b"old".to_vec())
    );
}

#[test]
fn remove_deletes_and_reports_missing() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/file.txt"), b"data");
    table.root().remove("file.txt").unwrap();
    assert!(!host.has_file(Path::new("root/file.txt")));
    assert!(matches!(
        table.root().remove("file.txt"),
        Err(SourceError::NotFound(_))
    ));
}

#[test]
fn writes_to_a_zip_only_target_are_denied() {
    let bytes = build_zip(&[ZipSpec::stored("file.txt", b"data")]);
    let (host, mut table) = fake_table();
    host.add_file(Path::new("archive.zip"), &bytes);
    table
        .mount_zip_path("", "archive.zip", MountPlacement::Top, ZipLimits::default())
        .unwrap();
    let handle = table.root();
    assert!(matches!(
        handle.create_write("file.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        handle.remove("file.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
}

#[test]
fn overlay_affects_only_the_handle_it_is_added_to() {
    let bytes = build_zip(&[ZipSpec::stored("overlaid.txt", b"overlay")]);
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/archive.zip"), &bytes);
    let base = table.root();
    let overlaid = base
        .overlay_zip("", "archive.zip", ZipLimits::default())
        .unwrap();
    let mut stream = overlaid.open_file("overlaid.txt").unwrap();
    let mut collected = Vec::new();
    stream.read_to_end(&mut collected).unwrap();
    assert_eq!(collected, b"overlay");
    assert!(matches!(
        base.open_file("overlaid.txt"),
        Err(SourceError::NotFound(_))
    ));
    assert!(matches!(
        table.root().open_file("overlaid.txt"),
        Err(SourceError::NotFound(_))
    ));
}

#[test]
fn overlay_survives_unmount_of_the_underlying_mount() {
    let bytes = build_zip(&[ZipSpec::stored("overlaid.txt", b"overlay")]);
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_file(Path::new("root/archive.zip"), &bytes);
    let id = table
        .mount_dir("", "root", MountAccess::ReadWrite, MountPlacement::Top)
        .unwrap();
    let overlaid = table
        .root()
        .overlay_zip("", "archive.zip", ZipLimits::default())
        .unwrap();
    table.unmount(id).unwrap();
    let mut stream = overlaid.open_file("overlaid.txt").unwrap();
    let mut collected = Vec::new();
    stream.read_to_end(&mut collected).unwrap();
    assert_eq!(collected, b"overlay");
}

#[test]
fn subdirectory_narrows_the_handle() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_dir(Path::new("root/sub"));
    host.add_file(Path::new("root/sub/file.txt"), b"nested");
    let sub = table.root().subdirectory("sub").unwrap();
    let mut stream = sub.open_file("file.txt").unwrap();
    let mut collected = Vec::new();
    stream.read_to_end(&mut collected).unwrap();
    assert_eq!(collected, b"nested");
    assert!(table.root().subdirectory("../outside").is_err());
    assert!(sub.subdirectory("..").is_err());
    assert!(sub.subdirectory("../sub").is_err());
    assert!(table.root().subdirectory("sub/../../outside").is_err());
}

#[test]
fn join_cannot_climb_above_a_narrowed_handle() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_dir(Path::new("root/sub"));
    host.add_file(Path::new("root/sub/file.txt"), b"nested");
    host.add_file(Path::new("root/other.txt"), b"other");
    let sub = table.root().subdirectory("sub").unwrap();
    assert!(matches!(
        sub.open_file("../other.txt"),
        Err(SourceError::PathEscapesRoot(_))
    ));
    assert!(matches!(
        sub.stat("../other.txt"),
        Err(SourceError::PathEscapesRoot(_))
    ));
    assert!(matches!(
        sub.create_write("../new.txt"),
        Err(SourceError::PathEscapesRoot(_))
    ));
    assert!(matches!(
        sub.write_atomic("../new.txt", b"x"),
        Err(SourceError::PathEscapesRoot(_))
    ));
    assert!(matches!(
        sub.replace("../other.txt", b"x"),
        Err(SourceError::PathEscapesRoot(_))
    ));
    assert!(matches!(
        sub.remove("../other.txt"),
        Err(SourceError::PathEscapesRoot(_))
    ));
}

#[test]
fn read_dir_of_missing_directory_is_not_found() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_dir(Path::new("root"));
    assert!(matches!(
        table.root().subdirectory("absent").unwrap().read_dir(),
        Err(SourceError::NotFound(_))
    ));
}

#[test]
fn write_to_topmost_read_only_mount_does_not_skip_to_lower() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("upper"));
    host.add_dir(Path::new("lower"));
    host.add_file(Path::new("lower/file.txt"), b"lower");
    table
        .mount_dir("", "lower", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    table
        .mount_dir("", "upper", MountAccess::ReadOnly, MountPlacement::Top)
        .unwrap();
    let handle = table.root();
    assert!(matches!(
        handle.create_write("file.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        handle.replace("file.txt", b"x"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        handle.remove("file.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert_eq!(
        host.file_bytes(Path::new("lower/file.txt")),
        Some(b"lower".to_vec())
    );
}

#[test]
fn replace_leaves_target_and_no_staging_file_when_rename_fails() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/file.txt"), b"original");
    host.fail_rename();
    assert!(
        matches!(table.root().replace("file.txt", b"replacement"), Err(SourceError::Io(error)) if error.to_string() == "injected rename failure")
    );
    assert_eq!(
        host.file_bytes(Path::new("root/file.txt")),
        Some(b"original".to_vec())
    );
    assert_eq!(
        table
            .root()
            .read_dir()
            .unwrap()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["file.txt"]
    );
}

#[test]
fn failed_atomic_write_returns_the_injected_write_error() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.set_write_fail_after(2);
    assert!(
        matches!(table.root().write_atomic("file.txt", b"payload"), Err(SourceError::Io(error)) if error.to_string() == "injected write failure")
    );
}

#[test]
fn mounted_read_only_handle_denies_all_mutations() {
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("root"));
    host.add_file(Path::new("root/file.txt"), b"original");
    let handle = table.host_dir("root", MountAccess::ReadOnly);
    table
        .mount_handle("readonly", &handle, MountPlacement::Top)
        .unwrap();
    let mounted = table.root();
    assert!(matches!(
        mounted.replace("readonly/file.txt", b"new"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        mounted.write_atomic("readonly/file.txt", b"new"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert!(matches!(
        mounted.remove("readonly/file.txt"),
        Err(SourceError::PermissionDenied(_))
    ));
    assert_eq!(
        host.file_bytes(Path::new("root/file.txt")),
        Some(b"original".to_vec())
    );
}

#[test]
fn zip_directory_listing_distinguishes_missing_and_empty_root() {
    let bytes = build_zip(&[]);
    let (host, mut table) = fake_table();
    host.add_file(Path::new("archive.zip"), &bytes);
    let source = table.host_dir("", MountAccess::ReadWrite);
    table
        .mount_zip(
            "",
            &source,
            "archive.zip",
            MountPlacement::Top,
            ZipLimits::default(),
        )
        .unwrap();
    let archive = table.root();
    assert!(archive.read_dir().unwrap().is_empty());
    assert!(matches!(
        archive.subdirectory("absent").unwrap().read_dir(),
        Err(SourceError::NotFound(_))
    ));
}

#[test]
fn replace_leaves_target_and_no_staging_file_when_a_write_fails_partway() {
    let (host, _table) = fake_table();
    let table = mounted(&host, "root");
    host.add_file(Path::new("root/file.txt"), b"original");
    host.set_write_fail_after(3);
    host.refuse_remove_open_writer();
    let result = table.root().replace("file.txt", b"replacement");
    assert!(
        matches!(result, Err(SourceError::Io(error)) if error.to_string() == "injected write failure")
    );
    assert_eq!(read_all(&table.root(), "file.txt"), b"original");
    assert_eq!(
        table.root().read_dir().unwrap(),
        [DirEntry {
            name: "file.txt".to_owned(),
            kind: EntryKind::File
        }]
    );
}
