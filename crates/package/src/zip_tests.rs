use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use super::test_support::{
    FakeHost, FakeMountExt, ZipSpec, build_zip, fake_table, mount_archive, read_all,
};
use super::*;
use crate::mounts::{MountAccess, MountPlacement};

fn zip_host(bytes: &[u8]) -> (Arc<FakeHost>, std::path::PathBuf) {
    let host = Arc::new(FakeHost::new());
    let path = Path::new("archive.zip").to_path_buf();
    host.add_file(&path, bytes);
    (host, path)
}

#[test]
fn stored_and_deflated_entries_read_back() {
    let bytes = build_zip(&[
        ZipSpec::stored("plain.txt", b"stored data"),
        ZipSpec::deflated("packed.txt", b"deflated data, deflated data, deflated data"),
    ]);
    let (host, path) = zip_host(&bytes);
    let table = mount_archive(&host, &path);
    let handle = table.root();
    assert_eq!(read_all(&handle, "plain.txt"), b"stored data");
    assert_eq!(
        read_all(&handle, "packed.txt"),
        b"deflated data, deflated data, deflated data"
    );
}

#[test]
fn duplicate_names_last_entry_wins() {
    let bytes = build_zip(&[
        ZipSpec::stored("dup.txt", b"first"),
        ZipSpec::stored("dup.txt", b"second"),
    ]);
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    assert_eq!(read_all(&handle, "dup.txt"), b"second");
}

#[test]
fn implied_directories_exist_without_entries() {
    let bytes = build_zip(&[ZipSpec::stored("deep/nested/file.txt", b"nested")]);
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    assert_eq!(
        handle.stat("deep/nested").unwrap(),
        Stat {
            size: 0,
            kind: EntryKind::Directory
        }
    );
    assert!(matches!(
        handle.open_file("deep/nested"),
        Err(SourceError::IsDirectory(_))
    ));
    let listing = handle.read_dir().unwrap();
    assert_eq!(
        listing,
        vec![DirEntry {
            name: "deep".to_owned(),
            kind: EntryKind::Directory
        }]
    );
    let sub = handle.subdirectory("deep").unwrap();
    assert_eq!(
        sub.read_dir().unwrap(),
        vec![DirEntry {
            name: "nested".to_owned(),
            kind: EntryKind::Directory
        }]
    );
}

#[test]
fn explicit_directory_entry_opened_as_file_is_invalid_input() {
    let bytes = build_zip(&[
        ZipSpec::stored("folder/", b""),
        ZipSpec::stored("folder/file.txt", b"inside"),
    ]);
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    assert!(matches!(
        handle.open_file("folder"),
        Err(SourceError::IsDirectory(_))
    ));
    assert_eq!(read_all(&handle, "folder/file.txt"), b"inside");
    assert_eq!(
        handle.stat("folder").unwrap(),
        Stat {
            size: 0,
            kind: EntryKind::Directory
        }
    );
}

#[test]
fn unsupported_method_is_rejected_at_mount() {
    let bytes = build_zip(&[ZipSpec {
        name: "weird.bin",
        method: 99,
        data: b"data",
        flags: 0,
    }]);
    let (host, path) = zip_host(&bytes);
    let mut table = MountTable::new(host as Arc<dyn HostFs>);
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, ZipLimits::default()),
        Err(SourceError::Unsupported("compression method"))
    ));
}

#[test]
fn encrypted_entry_is_rejected_at_mount() {
    let bytes = build_zip(&[ZipSpec {
        name: "secret.txt",
        method: 0,
        data: b"data",
        flags: 1,
    }]);
    let (host, path) = zip_host(&bytes);
    let mut table = MountTable::new(host as Arc<dyn HostFs>);
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, ZipLimits::default()),
        Err(SourceError::Unsupported("encrypted entry"))
    ));
}

#[test]
fn zip64_and_multi_disk_markers_are_rejected() {
    let mut bytes = build_zip(&[ZipSpec::stored("file.txt", b"data")]);
    let cd = bytes
        .windows(4)
        .position(|window| window == 0x0201_4b50_u32.to_le_bytes())
        .unwrap();
    bytes[cd + 20..cd + 24].copy_from_slice(&u32::MAX.to_le_bytes());
    let (host, path) = zip_host(&bytes);
    let mut table = MountTable::new(host.clone() as Arc<dyn HostFs>);
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, ZipLimits::default()),
        Err(SourceError::Unsupported("ZIP64 entry"))
    ));

    let mut bytes = build_zip(&[ZipSpec::stored("file.txt", b"data")]);
    let eocd = bytes.len() - 22;
    bytes[eocd + 4..eocd + 6].copy_from_slice(&1_u16.to_le_bytes());
    let (host, path) = zip_host(&bytes);
    let mut table = MountTable::new(host as Arc<dyn HostFs>);
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, ZipLimits::default()),
        Err(SourceError::Unsupported("multi-disk archive"))
    ));
}

#[test]
fn truncated_archive_is_damaged() {
    let bytes = build_zip(&[ZipSpec::stored("file.txt", b"data")]);
    let (host, path) = zip_host(&bytes[..bytes.len() - 10]);
    let mut table = MountTable::new(host as Arc<dyn HostFs>);
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, ZipLimits::default()),
        Err(SourceError::InvalidData(_))
    ));
}

#[test]
fn truncated_entry_data_fails_extraction() {
    let mut bytes = build_zip(&[ZipSpec::stored("file.txt", b"data")]);
    let central = bytes
        .windows(4)
        .position(|window| window == 0x0201_4b50_u32.to_le_bytes())
        .unwrap();
    bytes[central + 20..central + 24].copy_from_slice(&4_096_u32.to_le_bytes());
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    let error = handle.open_file("file.txt").unwrap_err();
    assert!(matches!(&error, SourceError::Lookup { .. }));
    assert_eq!(
        std::io::Error::from(error).kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
fn oversized_archive_limits_are_enforced() {
    let bytes = build_zip(&[ZipSpec::stored("file.txt", b"data")]);
    let (host, path) = zip_host(&bytes);
    let mut table = MountTable::new(host as Arc<dyn HostFs>);
    let limits = ZipLimits {
        max_archive_bytes: bytes.len() - 1,
        ..ZipLimits::default()
    };
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, limits),
        Err(SourceError::LimitExceeded("archive bytes"))
    ));
}

#[test]
fn oversized_index_entry_count_and_entry_limits_are_enforced() {
    let bytes = build_zip(&[
        ZipSpec::stored("a.txt", b"a"),
        ZipSpec::stored("b.txt", b"b"),
    ]);
    let (host, path) = zip_host(&bytes);
    let mut table = MountTable::new(host.clone() as Arc<dyn HostFs>);
    let limits = ZipLimits {
        max_index_bytes: 1,
        ..ZipLimits::default()
    };
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, limits),
        Err(SourceError::LimitExceeded("index bytes"))
    ));
    let limits = ZipLimits {
        max_entries: 1,
        ..ZipLimits::default()
    };
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, limits),
        Err(SourceError::LimitExceeded("entry count"))
    ));
    let limits = ZipLimits {
        max_entry_bytes: 0,
        ..ZipLimits::default()
    };
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, limits),
        Err(SourceError::LimitExceeded("entry bytes"))
    ));
}

#[test]
fn flipped_byte_in_stored_data_fails_checksum() {
    let mut bytes = build_zip(&[ZipSpec::stored("file.txt", b"stored payload")]);
    let data_at = bytes
        .windows(b"stored payload".len())
        .position(|window| window == b"stored payload")
        .unwrap();
    bytes[data_at] ^= 0xff;
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    let error = handle.open_file("file.txt").unwrap_err();
    assert!(matches!(&error, SourceError::Lookup { .. }));
    assert_eq!(
        std::io::Error::from(error).kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
fn flipped_byte_in_deflated_data_fails_extraction() {
    let mut bytes = build_zip(&[ZipSpec::deflated(
        "file.txt",
        b"deflated payload, deflated payload, deflated payload",
    )]);
    let cd = bytes
        .windows(4)
        .position(|window| window == 0x0201_4b50_u32.to_le_bytes())
        .unwrap();
    let local_offset = usize::try_from(u32::from_le_bytes(
        bytes[cd + 42..cd + 46].try_into().unwrap(),
    ))
    .unwrap();
    let name_length = usize::from(u16::from_le_bytes(
        bytes[local_offset + 26..local_offset + 28]
            .try_into()
            .unwrap(),
    ));
    let data_at = local_offset + 30 + name_length;
    bytes[data_at + 2] ^= 0xff;
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    let error = handle.open_file("file.txt").unwrap_err();
    assert!(matches!(&error, SourceError::Lookup { .. }));
    assert_eq!(
        std::io::Error::from(error).kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
fn archive_names_are_normalised() {
    let bytes = build_zip(&[
        ZipSpec::stored("dir\\file.txt", b"backslash"),
        ZipSpec::stored("/leading.txt", b"leading"),
        ZipSpec::stored("trailing/", b""),
    ]);
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    assert_eq!(read_all(&handle, "dir/file.txt"), b"backslash");
    assert_eq!(read_all(&handle, "leading.txt"), b"leading");
    assert_eq!(
        handle.stat("trailing").unwrap(),
        Stat {
            size: 0,
            kind: EntryKind::Directory
        }
    );
    assert!(matches!(
        handle.open_file("dir"),
        Err(SourceError::IsDirectory(_))
    ));
}

#[test]
fn archive_name_escaping_root_is_rejected() {
    let bytes = build_zip(&[ZipSpec::stored("../evil.txt", b"evil")]);
    let (host, path) = zip_host(&bytes);
    let mut table = MountTable::new(host as Arc<dyn HostFs>);
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, ZipLimits::default()),
        Err(SourceError::InvalidData(_))
    ));
}

#[test]
fn central_directory_is_read_once_at_mount() {
    let mut bytes = build_zip(&[ZipSpec::stored("file.txt", b"kept")]);
    let (host, path) = zip_host(&bytes.clone());
    let handle = mount_archive(&host, &path).root();
    // Damage the central directory in the host after mounting; the index
    // already read at mount time must still serve the entry.
    let cd = bytes
        .windows(4)
        .position(|window| window == 0x0201_4b50_u32.to_le_bytes())
        .unwrap();
    bytes[cd] ^= 0xff;
    host.add_file(&path, &bytes);
    assert_eq!(read_all(&handle, "file.txt"), b"kept");
}

#[test]
fn replacing_entry_data_after_mount_gives_invalid_data() {
    let mut bytes = build_zip(&[ZipSpec::stored("file.txt", b"kept")]);
    let (host, path) = zip_host(&bytes.clone());
    let handle = mount_archive(&host, &path).root();
    let data_at = bytes
        .windows(b"kept".len())
        .position(|window| window == b"kept")
        .unwrap();
    bytes[data_at] ^= 0xff;
    host.add_file(&path, &bytes);
    let error = handle.open_file("file.txt").unwrap_err();
    assert!(matches!(&error, SourceError::Lookup { .. }));
    assert_eq!(
        std::io::Error::from(error).kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
fn missing_entry_is_not_found() {
    let bytes = build_zip(&[ZipSpec::stored("file.txt", b"data")]);
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    assert!(matches!(
        handle.open_file("absent.txt"),
        Err(SourceError::NotFound(_))
    ));
    assert!(matches!(
        handle.stat("absent.txt"),
        Err(SourceError::NotFound(_))
    ));
}

#[test]
fn deflated_entries_of_window_multiple_sizes_read_back() {
    for size in [0_usize, 32_768, 65_536, 100_000] {
        let data: Vec<u8> = (0..size)
            .map(|index| u8::try_from(index % 251).unwrap())
            .collect();
        let bytes = build_zip(&[ZipSpec::deflated("file.bin", &data)]);
        let (host, path) = zip_host(&bytes);
        let handle = mount_archive(&host, &path).root();
        assert_eq!(read_all(&handle, "file.bin"), data, "size {size}");
    }
}

#[test]
fn eocd_comment_containing_signature_bytes_is_skipped() {
    let mut bytes = build_zip(&[ZipSpec::stored("file.txt", b"data")]);
    // Append a comment containing the EOCD signature to the EOCD record.
    let comment: &[u8] = &[0x50, 0x4b, 0x05, 0x06, b'f', b'a', b'k', b'e'];
    let eocd = bytes.len() - 22;
    bytes[eocd + 20..eocd + 22]
        .copy_from_slice(&u16::try_from(comment.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(comment);
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    assert_eq!(read_all(&handle, "file.txt"), b"data");
}

#[test]
fn multi_disk_by_entry_counts_only_is_rejected() {
    let mut bytes = build_zip(&[
        ZipSpec::stored("a.txt", b"a"),
        ZipSpec::stored("b.txt", b"b"),
    ]);
    let eocd = bytes.len() - 22;
    bytes[eocd + 8..eocd + 10].copy_from_slice(&1_u16.to_le_bytes());
    let (host, path) = zip_host(&bytes);
    let mut table = MountTable::new(host as Arc<dyn HostFs>);
    assert!(matches!(
        table.mount_zip_path("", &path, MountPlacement::Top, ZipLimits::default()),
        Err(SourceError::Unsupported("multi-disk archive"))
    ));
}

#[test]
fn damaged_zip_entry_in_upper_mount_does_not_fall_through() {
    let mut bytes = build_zip(&[ZipSpec::stored("file.txt", b"corrupt")]);
    let data_at = bytes
        .windows(b"corrupt".len())
        .position(|window| window == b"corrupt")
        .unwrap();
    bytes[data_at] ^= 0xff;
    let (host, mut table) = fake_table();
    host.add_dir(Path::new("lower"));
    host.add_file(Path::new("lower/file.txt"), b"good");
    host.add_file(Path::new("archive.zip"), &bytes);
    table
        .mount_dir("", "lower", MountAccess::ReadWrite, MountPlacement::Bottom)
        .unwrap();
    table
        .mount_zip_path("", "archive.zip", MountPlacement::Top, ZipLimits::default())
        .unwrap();
    assert!(matches!(
        table.root().open_file("file.txt"),
        Err(SourceError::Lookup { .. })
    ));
}

#[test]
fn unsupported_archive_error_converts_to_unsupported_io_kind() {
    let error = SourceError::Unsupported("compression method");
    let io_error = std::io::Error::from(error);
    assert_eq!(io_error.kind(), std::io::ErrorKind::Unsupported);
}

#[test]
fn deflated_entry_over_expansion_limit_is_rejected_before_reading() {
    let mut bytes = build_zip(&[ZipSpec::deflated("file.txt", b"short")]);
    let central = bytes
        .windows(4)
        .position(|window| window == 0x0201_4b50_u32.to_le_bytes())
        .unwrap();
    let compressed = u32::from_le_bytes(bytes[central + 20..central + 24].try_into().unwrap());
    let claimed = compressed
        .checked_mul(1_032)
        .unwrap()
        .checked_add(1)
        .unwrap();
    bytes[central + 24..central + 28].copy_from_slice(&claimed.to_le_bytes());
    let (host, path) = zip_host(&bytes);
    let handle = mount_archive(&host, &path).root();
    let error = handle.open_file("file.txt").unwrap_err();
    assert!(matches!(&error, SourceError::Lookup { .. }));
    assert_eq!(
        std::io::Error::from(error).kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
fn archive_reads_through_short_reads_and_seeks_inside_an_entry() {
    let bytes = build_zip(&[
        ZipSpec::stored("plain.txt", b"0123456789"),
        ZipSpec::deflated("packed.txt", b"0123456789"),
    ]);
    let (host, path) = zip_host(&bytes);
    host.set_short_read(3);
    let handle = mount_archive(&host, &path).root();
    for name in ["plain.txt", "packed.txt"] {
        assert_eq!(read_all(&handle, name), b"0123456789");
        let mut stream = handle.open_file(name).unwrap();
        assert_eq!(stream.seek(SeekFrom::End(-4)).unwrap(), 6);
        let mut buffer = [0_u8; 2];
        stream.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"67");
        assert_eq!(stream.seek(SeekFrom::Current(-3)).unwrap(), 5);
        stream.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"56");
    }
}
