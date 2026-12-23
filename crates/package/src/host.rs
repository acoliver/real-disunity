use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::Path;

/// A host file that supports reading and seeking across threads.
pub trait HostFile: Read + Seek + Send {}

impl<T> HostFile for T where T: Read + Seek + Send {}

/// A host file writer that can be owned by a write stream.
pub trait HostWriter: Write + Send {}

impl<T> HostWriter for T where T: Write + Send {}

#[derive(Clone, Debug, Eq, PartialEq)]
/// Host file metadata used by virtual file-source lookups.
pub struct HostMetadata {
    pub len: u64,
    pub is_dir: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
/// One entry returned by a host directory listing.
pub struct HostDirEntry {
    pub name: String,
    pub is_dir: bool,
    pub len: u64,
}

/// Host operations required by mount and stream implementations.
pub trait HostFs: Send + Sync {
    /// Opens a file for reading.
    fn open_read(&self, path: &Path) -> Result<Box<dyn HostFile>, io::Error>;
    /// Lists a directory, sorted by name.
    fn read_dir(&self, path: &Path) -> Result<Vec<HostDirEntry>, io::Error>;
    /// Returns a path's size and kind, following links.
    fn metadata(&self, path: &Path) -> Result<HostMetadata, io::Error>;
    /// Creates or truncates a file for writing.
    fn create_write(&self, path: &Path) -> Result<Box<dyn HostWriter>, io::Error>;
    /// Removes a file.
    fn remove_file(&self, path: &Path) -> Result<(), io::Error>;
    /// Renames a file, replacing the target.
    fn rename(&self, from: &Path, to: &Path) -> Result<(), io::Error>;
}

/// Host implementation backed by the operating system file system.
pub struct RealHostFs;

impl HostFs for RealHostFs {
    fn open_read(&self, path: &Path) -> Result<Box<dyn HostFile>, io::Error> {
        Ok(Box::new(File::open(path)?))
    }

    fn read_dir(&self, path: &Path) -> Result<Vec<HostDirEntry>, io::Error> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            // Follow links so a linked directory is listed as a directory,
            // matching `stat`. A broken link has no metadata to follow and
            // is listed as a file of length 0.
            let (is_dir, len) = match std::fs::metadata(entry.path()) {
                Ok(metadata) => (metadata.is_dir(), metadata.len()),
                Err(_) => (false, 0),
            };
            entries.push(HostDirEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir,
                len,
            });
        }
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(entries)
    }

    fn metadata(&self, path: &Path) -> Result<HostMetadata, io::Error> {
        let metadata = std::fs::metadata(path)?;
        Ok(HostMetadata {
            len: metadata.len(),
            is_dir: metadata.is_dir(),
        })
    }

    fn create_write(&self, path: &Path) -> Result<Box<dyn HostWriter>, io::Error> {
        Ok(Box::new(File::create(path)?))
    }

    fn remove_file(&self, path: &Path) -> Result<(), io::Error> {
        std::fs::remove_file(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), io::Error> {
        std::fs::rename(from, to)
    }
}
