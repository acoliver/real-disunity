use std::collections::HashSet;
use std::fmt;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{LookupSource, SourceError};
use crate::host::{HostFile, HostFs, HostWriter};
use crate::mounts::{MountInstance, MountKind};
use crate::paths::VirtualPath;
use crate::zip::{ZipIndex, ZipLimits};

static NEXT_STAGING_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Identifies whether a directory entry is a file or directory.
pub enum EntryKind {
    File,
    Directory,
}

#[derive(Clone, Debug, Eq, PartialEq)]
/// One name and kind returned by a directory listing.
pub struct DirEntry {
    pub name: String,
    pub kind: EntryKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// File size and kind returned by `DirHandle::stat`.
pub struct Stat {
    pub size: u64,
    pub kind: EntryKind,
}

struct DirState {
    host: Arc<dyn HostFs>,
    base: VirtualPath,
    read_only: bool,
    mounts: Vec<Arc<MountInstance>>,
}

/// A directory handle fixed to the mounts that existed when it was made.
/// Mounts added or removed later do not change what this handle sees.
#[derive(Clone)]
pub struct DirHandle {
    state: Arc<DirState>,
}

impl fmt::Debug for DirHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DirHandle")
            .field("base", &self.state.base)
            .field("read_only", &self.state.read_only)
            .field("mounts", &self.state.mounts.len())
            .finish_non_exhaustive()
    }
}

impl DirHandle {
    pub(crate) fn from_mounts(
        host: Arc<dyn HostFs>,
        base: VirtualPath,
        mounts: Vec<Arc<MountInstance>>,
    ) -> Self {
        Self::from_mounts_with_flag(host, base, mounts, false)
    }

    pub(crate) fn from_mounts_with_flag(
        host: Arc<dyn HostFs>,
        base: VirtualPath,
        mounts: Vec<Arc<MountInstance>>,
        read_only: bool,
    ) -> Self {
        Self {
            state: Arc::new(DirState {
                host,
                base,
                read_only,
                mounts,
            }),
        }
    }

    /// Returns the virtual path this handle is narrowed to.
    pub fn base(&self) -> &VirtualPath {
        &self.state.base
    }

    /// Returns whether this handle rejects mutations.
    pub fn is_read_only(&self) -> bool {
        self.state.read_only
    }

    /// Returns a narrowed handle relative to this handle's base.
    pub fn subdirectory(&self, relative: &str) -> Result<Self, SourceError> {
        let target = self.state.base.join(relative)?;
        Ok(Self {
            state: Arc::new(DirState {
                host: self.state.host.clone(),
                base: target,
                read_only: self.state.read_only,
                mounts: self.state.mounts.clone(),
            }),
        })
    }

    #[must_use]
    /// Returns a handle that rejects all mutations.
    pub fn read_only(&self) -> Self {
        if self.state.read_only {
            return self.clone();
        }
        Self {
            state: Arc::new(DirState {
                host: self.state.host.clone(),
                base: self.state.base.clone(),
                read_only: true,
                mounts: self.state.mounts.clone(),
            }),
        }
    }

    /// Adds an archive overlay at `at`, relative to this handle.
    pub fn overlay_zip(
        &self,
        at: &str,
        name: &str,
        limits: ZipLimits,
    ) -> Result<Self, SourceError> {
        let mut stream = self.open_file(name)?;
        let index = ZipIndex::load_from_reader(&mut stream, &limits)?;
        let overlay = Arc::new(MountInstance {
            path: self.state.base.join(at)?,
            kind: MountKind::Zip {
                handle: self.clone(),
                name: name.to_owned(),
                index: Arc::new(index),
            },
        });
        let mut mounts = vec![overlay];
        mounts.extend(self.state.mounts.iter().cloned());
        Ok(Self {
            state: Arc::new(DirState {
                host: self.state.host.clone(),
                base: self.state.base.clone(),
                read_only: self.state.read_only,
                mounts,
            }),
        })
    }

    /// Opens a file by searching the mounts in priority order.
    pub fn open_file(&self, relative: &str) -> Result<ReadStream, SourceError> {
        let target = self.state.base.join(relative)?;
        for mount in &self.state.mounts {
            let Some(remainder) = target.relative_to(&mount.path) else {
                continue;
            };
            if let Some(stream) = self.open_in_mount(&target, mount, &remainder)? {
                return Ok(stream);
            }
        }
        Err(SourceError::NotFound(target))
    }

    /// Lists entries contained by the mounts; mount points themselves are not added.
    pub fn read_dir(&self) -> Result<Vec<DirEntry>, SourceError> {
        let mut result = Vec::new();
        let mut seen = HashSet::new();
        let mut found = false;
        for mount in &self.state.mounts {
            let Some(remainder) = self.state.base.relative_to(&mount.path) else {
                continue;
            };
            if let Some(entries) = self.list_in_mount(mount, &remainder)? {
                found = true;
                for entry in entries {
                    if seen.insert(entry.name.clone()) {
                        result.push(entry);
                    }
                }
            }
        }
        if !found {
            return Err(SourceError::NotFound(self.state.base.clone()));
        }
        Ok(result)
    }

    /// Returns the size and kind of the first matching path.
    pub fn stat(&self, relative: &str) -> Result<Stat, SourceError> {
        let target = self.state.base.join(relative)?;
        for mount in &self.state.mounts {
            let Some(remainder) = target.relative_to(&mount.path) else {
                continue;
            };
            if let Some(stat) = self.stat_in_mount(&target, mount, &remainder)? {
                return Ok(stat);
            }
        }
        Err(SourceError::NotFound(target))
    }

    fn open_in_mount(
        &self,
        target: &VirtualPath,
        mount: &MountInstance,
        remainder: &VirtualPath,
    ) -> Result<Option<ReadStream>, SourceError> {
        match &mount.kind {
            MountKind::Directory { root, .. } => {
                let host_path = join_segments(root, remainder.segments())?;
                let host = &self.state.host;
                let opened = host.metadata(&host_path).and_then(|metadata| {
                    if metadata.is_dir {
                        Ok(None)
                    } else {
                        host.open_read(&host_path).map(Some)
                    }
                });
                match opened {
                    Ok(Some(file)) => Ok(Some(ReadStream::Host(file))),
                    Ok(None) => Err(SourceError::IsDirectory(target.clone())),
                    Err(error) if is_missing(&error) => Ok(None),
                    Err(error) => Err(lookup_io(target, mount, remainder, error)),
                }
            }
            MountKind::Zip {
                handle,
                name,
                index,
            } => {
                let Some(entry) = index.lookup(remainder).filter(|entry| !entry.is_dir) else {
                    return if index.is_directory(remainder) {
                        Err(SourceError::IsDirectory(target.clone()))
                    } else {
                        Ok(None)
                    };
                };
                let bytes = handle
                    .open_file(name)
                    .and_then(|mut stream| index.extract_from_reader(&mut stream, entry))
                    .map_err(|error| lookup_zip(target, mount, remainder, error))?;
                Ok(Some(ReadStream::Memory(Cursor::new(bytes))))
            }
            MountKind::Handle { target: inner } => skip_missing(
                inner.open_file(&remainder.as_str()),
                target,
                mount,
                remainder,
            ),
        }
    }

    fn list_in_mount(
        &self,
        mount: &MountInstance,
        remainder: &VirtualPath,
    ) -> Result<Option<Vec<DirEntry>>, SourceError> {
        let target = &self.state.base;
        match &mount.kind {
            MountKind::Directory { root, .. } => {
                let host_path = join_segments(root, remainder.segments())?;
                match self.state.host.read_dir(&host_path) {
                    Ok(entries) => Ok(Some(
                        entries
                            .into_iter()
                            .map(|entry| DirEntry {
                                name: entry.name,
                                kind: entry_kind(entry.is_dir),
                            })
                            .collect(),
                    )),
                    Err(error) if is_missing(&error) => Ok(None),
                    Err(error) => Err(lookup_io(target, mount, remainder, error)),
                }
            }
            MountKind::Zip { index, .. } => Ok(index
                .is_directory(remainder)
                .then(|| index.children(remainder))),
            MountKind::Handle { target: inner } => skip_missing(
                inner
                    .subdirectory(&remainder.as_str())
                    .and_then(|handle| handle.read_dir()),
                target,
                mount,
                remainder,
            ),
        }
    }

    fn stat_in_mount(
        &self,
        target: &VirtualPath,
        mount: &MountInstance,
        remainder: &VirtualPath,
    ) -> Result<Option<Stat>, SourceError> {
        match &mount.kind {
            MountKind::Directory { root, .. } => {
                let host_path = join_segments(root, remainder.segments())?;
                match self.state.host.metadata(&host_path) {
                    Ok(metadata) => Ok(Some(Stat {
                        size: metadata.len,
                        kind: entry_kind(metadata.is_dir),
                    })),
                    Err(error) if is_missing(&error) => Ok(None),
                    Err(error) => Err(lookup_io(target, mount, remainder, error)),
                }
            }
            MountKind::Zip { index, .. } => {
                if index.is_directory(remainder) {
                    return Ok(Some(Stat {
                        size: 0,
                        kind: EntryKind::Directory,
                    }));
                }
                Ok(index.lookup(remainder).map(|entry| Stat {
                    size: u64::from(entry.uncompressed_size),
                    kind: EntryKind::File,
                }))
            }
            MountKind::Handle { target: inner } => {
                skip_missing(inner.stat(&remainder.as_str()), target, mount, remainder)
            }
        }
    }

    /// Opens a write stream on the first writable mount covering the path.
    pub fn create_write(&self, relative: &str) -> Result<WriteStream, SourceError> {
        let target = self.state.base.join(relative)?;
        let (host_path, host) = self.resolve_writable(&target)?;
        let inner = host.create_write(&host_path)?;
        Ok(WriteStream::new(host, host_path, inner))
    }

    /// Writes all bytes and removes a partial file when writing or flushing fails.
    pub fn write_atomic(&self, relative: &str, bytes: &[u8]) -> Result<(), SourceError> {
        let mut stream = self.create_write(relative)?;
        let host = stream.host.clone();
        let path = stream.path.clone();
        let result = match stream.write_all(bytes) {
            Ok(()) => stream.finish().map_err(SourceError::Io),
            Err(error) => {
                drop(stream);
                Err(SourceError::Io(error))
            }
        };
        if result.is_err() {
            let _ = host.remove_file(&path);
        }
        result
    }

    /// Stages a sibling file and renames it over the target.
    pub fn replace(&self, relative: &str, bytes: &[u8]) -> Result<(), SourceError> {
        let target = self.state.base.join(relative)?;
        let (host_path, host) = self.resolve_writable(&target)?;
        let staging = staging_path(&host_path);
        if let Err(error) = write_staging(host.as_ref(), &staging, bytes) {
            let _ = host.remove_file(&staging);
            return Err(error);
        }
        if let Err(error) = host.rename(&staging, &host_path) {
            let _ = host.remove_file(&staging);
            return Err(SourceError::Io(error));
        }
        Ok(())
    }

    /// Removes a file from the first mount covering its path.
    pub fn remove(&self, relative: &str) -> Result<(), SourceError> {
        let target = self.state.base.join(relative)?;
        let (host_path, host) = self.resolve_writable(&target)?;
        let metadata = host.metadata(&host_path).map_err(|error| {
            if is_missing(&error) {
                SourceError::NotFound(target.clone())
            } else {
                SourceError::Io(error)
            }
        })?;
        if metadata.is_dir {
            return Err(SourceError::IsDirectory(target));
        }
        host.remove_file(&host_path).map_err(SourceError::Io)
    }

    fn resolve_writable(
        &self,
        target: &VirtualPath,
    ) -> Result<(PathBuf, Arc<dyn HostFs>), SourceError> {
        if self.state.read_only {
            return Err(SourceError::PermissionDenied(format!(
                "{target} is read-only"
            )));
        }
        for mount in &self.state.mounts {
            let Some(remainder) = target.relative_to(&mount.path) else {
                continue;
            };
            match &mount.kind {
                MountKind::Directory { root, read_only } => {
                    if *read_only {
                        return Err(SourceError::PermissionDenied(format!(
                            "{target} is backed by a read-only mount"
                        )));
                    }
                    return Ok((
                        join_segments(root, remainder.segments())?,
                        self.state.host.clone(),
                    ));
                }
                MountKind::Zip { .. } => {
                    return Err(SourceError::PermissionDenied(format!(
                        "{target} is backed by a read-only archive"
                    )));
                }
                MountKind::Handle { target: inner } => {
                    return inner.resolve_writable(&inner.state.base.join(&remainder.as_str())?);
                }
            }
        }
        Err(SourceError::NotFound(target.clone()))
    }
}

/// Seekable stream over a host file or archive entry.
pub enum ReadStream {
    Host(Box<dyn HostFile>),
    Memory(Cursor<Vec<u8>>),
}

impl fmt::Debug for ReadStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(_) => formatter
                .debug_struct("ReadStream::Host")
                .finish_non_exhaustive(),
            Self::Memory(cursor) => formatter
                .debug_struct("ReadStream::Memory")
                .field("position", &cursor.position())
                .field("len", &cursor.get_ref().len())
                .finish(),
        }
    }
}

impl Read for ReadStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Host(file) => file.read(buffer),
            Self::Memory(cursor) => cursor.read(buffer),
        }
    }
}

impl Seek for ReadStream {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Host(file) => file.seek(position),
            Self::Memory(cursor) => cursor.seek(position),
        }
    }
}

/// Write stream bound to the host file selected when it was opened.
pub struct WriteStream {
    inner: Box<dyn HostWriter>,
    host: Arc<dyn HostFs>,
    path: PathBuf,
}

impl fmt::Debug for WriteStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WriteStream")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl WriteStream {
    fn new(host: Arc<dyn HostFs>, path: PathBuf, inner: Box<dyn HostWriter>) -> Self {
        Self { inner, host, path }
    }

    /// Flushes the stream and reports any final write error.
    pub fn finish(mut self) -> Result<(), io::Error> {
        self.inner.flush()?;
        Ok(())
    }
}

impl Write for WriteStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.inner.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

const fn entry_kind(is_dir: bool) -> EntryKind {
    if is_dir {
        EntryKind::Directory
    } else {
        EntryKind::File
    }
}

/// Turns "not found" in a mounted handle into "try the next mount".
fn skip_missing<T>(
    result: Result<T, SourceError>,
    path: &VirtualPath,
    mount: &MountInstance,
    member: &VirtualPath,
) -> Result<Option<T>, SourceError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(SourceError::NotFound(_)) => Ok(None),
        Err(error) => Err(context_handle(error, path, mount, member)),
    }
}

fn context_handle(
    error: SourceError,
    path: &VirtualPath,
    mount: &MountInstance,
    member: &VirtualPath,
) -> SourceError {
    match error {
        SourceError::IsDirectory(_) => SourceError::IsDirectory(path.clone()),
        SourceError::Lookup {
            mount,
            member,
            source,
            ..
        } => SourceError::Lookup {
            path: path.clone(),
            mount,
            member,
            source,
        },
        error => SourceError::Lookup {
            path: path.clone(),
            mount: mount.label(),
            member: member.as_str(),
            source: LookupSource::Zip(Box::new(error)),
        },
    }
}

fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn lookup_io(
    path: &VirtualPath,
    mount: &MountInstance,
    member: &VirtualPath,
    source: io::Error,
) -> SourceError {
    SourceError::Lookup {
        path: path.clone(),
        mount: mount.label(),
        member: member.as_str(),
        source: LookupSource::Io(source),
    }
}

fn lookup_zip(
    path: &VirtualPath,
    mount: &MountInstance,
    member: &VirtualPath,
    source: SourceError,
) -> SourceError {
    SourceError::Lookup {
        path: path.clone(),
        mount: mount.label(),
        member: member.as_str(),
        source: LookupSource::Zip(Box::new(source)),
    }
}

fn join_segments(root: &Path, segments: &[String]) -> Result<PathBuf, SourceError> {
    let mut path = root.to_path_buf();
    for segment in segments {
        let mut components = Path::new(segment).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => {
                return Err(SourceError::InvalidVirtualPath(
                    segment.clone(),
                    "segment is not a single normal path component".to_owned(),
                ));
            }
        }
        path.push(segment);
    }
    Ok(path)
}

fn staging_path(target: &Path) -> PathBuf {
    let id = NEXT_STAGING_ID.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = target.file_name().map_or_else(
        || "file".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    target.parent().map_or_else(
        || PathBuf::from(format!(".{name}.staging-{pid}-{id}")),
        |parent| parent.join(format!(".{name}.staging-{pid}-{id}")),
    )
}

fn write_staging(host: &dyn HostFs, staging: &Path, bytes: &[u8]) -> Result<(), SourceError> {
    let mut writer = host.create_write(staging)?;
    writer.write_all(bytes)?;
    writer.flush()?;
    Ok(())
}
