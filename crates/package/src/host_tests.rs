use std::path::PathBuf;

use super::*;

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rd2d-host-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn real_directory_listing_is_sorted_by_name() {
    let dir = test_dir("order");
    for name in ["c.txt", "a.txt", "b.txt"] {
        std::fs::write(dir.join(name), name).unwrap();
    }
    let names: Vec<String> = RealHostFs
        .read_dir(&dir)
        .unwrap()
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert_eq!(names, ["a.txt", "b.txt", "c.txt"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn real_directory_listing_follows_links_and_keeps_broken_ones() {
    use std::os::unix::fs::symlink;

    let dir = test_dir("links");
    std::fs::create_dir_all(dir.join("target")).unwrap();
    symlink(dir.join("absent"), dir.join("broken")).unwrap();
    symlink(dir.join("target"), dir.join("linked")).unwrap();
    let entries = RealHostFs.read_dir(&dir).unwrap();
    let expected = [("broken", false), ("linked", true), ("target", true)];
    assert_eq!(entries.len(), expected.len());
    for (entry, (name, is_dir)) in entries.iter().zip(expected) {
        assert_eq!((entry.name.as_str(), entry.is_dir), (name, is_dir));
    }
    assert_eq!(entries[0].len, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(windows)]
#[test]
fn drive_letters_and_backslashes_are_not_path_segments() {
    let table = MountTable::new(std::sync::Arc::new(RealHostFs));
    let handle = table.host_dir(std::env::temp_dir(), MountAccess::ReadOnly);
    for name in ["C:", "C:file.txt", "a\\b", "\\file.txt"] {
        assert!(matches!(
            handle.open_file(name),
            Err(SourceError::InvalidVirtualPath(..))
        ));
    }
}
