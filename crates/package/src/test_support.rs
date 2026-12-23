use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::error::SourceError;
use crate::host::{HostDirEntry, HostFs, HostMetadata};
use crate::mounts::{MountId, MountPlacement, MountTable};
use crate::zip::ZipLimits;

pub fn fake_table() -> (Arc<FakeHost>, MountTable) {
    let host = Arc::new(FakeHost::new());
    (host.clone(), MountTable::new(host as Arc<dyn HostFs>))
}

pub fn read_all(handle: &crate::dir::DirHandle, relative: &str) -> Vec<u8> {
    let mut stream = handle.open_file(relative).unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    bytes
}

pub fn mount_archive(host: &Arc<FakeHost>, path: &Path) -> MountTable {
    let mut table = MountTable::new(host.clone() as Arc<dyn HostFs>);
    table
        .mount_zip_path("", path, MountPlacement::Top, ZipLimits::default())
        .unwrap();
    table
}

fn file_ancestor_exists(state: &FakeState, path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .any(|ancestor| state.files.contains_key(ancestor))
}

pub trait FakeMountExt {
    fn mount_zip_path(
        &mut self,
        path: &str,
        archive: impl AsRef<Path>,
        placement: MountPlacement,
        limits: ZipLimits,
    ) -> Result<MountId, SourceError>;
}

impl FakeMountExt for MountTable {
    fn mount_zip_path(
        &mut self,
        path: &str,
        archive: impl AsRef<Path>,
        placement: MountPlacement,
        limits: ZipLimits,
    ) -> Result<MountId, SourceError> {
        let archive = archive.as_ref();
        let parent = archive.parent().unwrap_or_else(|| Path::new("."));
        let name = archive
            .file_name()
            .ok_or_else(|| SourceError::InvalidData("archive path has no file name".to_owned()))?
            .to_string_lossy();
        let source = self.host_dir(parent, crate::mounts::MountAccess::ReadWrite);
        self.mount_zip(path, &source, &name, placement, limits)
    }
}

pub struct FakeHost {
    state: Arc<Mutex<FakeState>>,
}

struct FakeState {
    files: BTreeMap<PathBuf, Vec<u8>>,
    dirs: BTreeSet<PathBuf>,
    open_errors: BTreeMap<PathBuf, io::ErrorKind>,
    fail_create_contains: Vec<String>,
    write_fail_after: Option<usize>,
    flush_fails: bool,
    short_read: usize,
    read_dir_errors: BTreeMap<PathBuf, io::ErrorKind>,
    metadata_errors: BTreeMap<PathBuf, io::ErrorKind>,
    rename_fails: bool,
    open_writers: BTreeSet<PathBuf>,
    remove_open_writer_fails: bool,
}

impl FakeHost {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeState {
                files: BTreeMap::new(),
                dirs: BTreeSet::new(),
                open_errors: BTreeMap::new(),
                fail_create_contains: Vec::new(),
                write_fail_after: None,
                flush_fails: false,
                short_read: 0,
                read_dir_errors: BTreeMap::new(),
                metadata_errors: BTreeMap::new(),
                rename_fails: false,
                open_writers: BTreeSet::new(),
                remove_open_writer_fails: false,
            })),
        }
    }

    pub fn add_dir(&self, path: &Path) {
        self.state.lock().unwrap().dirs.insert(path.to_path_buf());
    }

    pub fn add_file(&self, path: &Path, bytes: &[u8]) {
        self.state
            .lock()
            .unwrap()
            .files
            .insert(path.to_path_buf(), bytes.to_vec());
    }

    pub fn file_bytes(&self, path: &Path) -> Option<Vec<u8>> {
        self.state.lock().unwrap().files.get(path).cloned()
    }

    pub fn has_file(&self, path: &Path) -> bool {
        self.state.lock().unwrap().files.contains_key(path)
    }

    pub fn fail_open(&self, path: &Path, kind: io::ErrorKind) {
        self.state
            .lock()
            .unwrap()
            .open_errors
            .insert(path.to_path_buf(), kind);
    }

    pub fn fail_read_dir(&self, path: &Path, kind: io::ErrorKind) {
        self.state
            .lock()
            .unwrap()
            .read_dir_errors
            .insert(path.to_path_buf(), kind);
    }

    pub fn fail_create_containing(&self, needle: &str) {
        self.state
            .lock()
            .unwrap()
            .fail_create_contains
            .push(needle.to_owned());
    }

    pub fn set_write_fail_after(&self, bytes: usize) {
        self.state.lock().unwrap().write_fail_after = Some(bytes);
    }

    pub fn set_flush_fails(&self, fails: bool) {
        self.state.lock().unwrap().flush_fails = fails;
    }

    pub fn set_short_read(&self, bytes: usize) {
        self.state.lock().unwrap().short_read = bytes;
    }

    pub fn fail_metadata(&self, path: &Path, kind: io::ErrorKind) {
        self.state
            .lock()
            .unwrap()
            .metadata_errors
            .insert(path.to_path_buf(), kind);
    }

    pub fn fail_rename(&self) {
        self.state.lock().unwrap().rename_fails = true;
    }

    pub fn refuse_remove_open_writer(&self) {
        self.state.lock().unwrap().remove_open_writer_fails = true;
    }
}

impl HostFs for FakeHost {
    fn open_read(&self, path: &Path) -> Result<Box<dyn crate::host::HostFile>, io::Error> {
        let state = self.state.lock().unwrap();
        if let Some(kind) = state.open_errors.get(path) {
            return Err(io::Error::new(*kind, "injected open failure"));
        }
        if file_ancestor_exists(&state, path) {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "file in path"));
        }
        let data = state
            .files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))?;
        let short_read = state.short_read;
        Ok(Box::new(FakeFile {
            data,
            position: 0,
            short_read,
        }))
    }

    fn read_dir(&self, path: &Path) -> Result<Vec<HostDirEntry>, io::Error> {
        let state = self.state.lock().unwrap();
        if let Some(kind) = state.read_dir_errors.get(path) {
            return Err(io::Error::new(*kind, "injected read_dir failure"));
        }
        if file_ancestor_exists(&state, path) || state.files.contains_key(path) {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "file in path"));
        }
        let mut entries = Vec::new();
        for (candidate, bytes) in &state.files {
            if candidate.parent() == Some(path) {
                entries.push(HostDirEntry {
                    name: candidate
                        .file_name()
                        .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
                    is_dir: false,
                    len: u64::try_from(bytes.len()).unwrap(),
                });
            }
        }
        for candidate in &state.dirs {
            if candidate.parent() == Some(path) {
                entries.push(HostDirEntry {
                    name: candidate
                        .file_name()
                        .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
                    is_dir: true,
                    len: 0,
                });
            }
        }
        if entries.is_empty() && !state.dirs.contains(path) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such directory"));
        }
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(entries)
    }

    fn metadata(&self, path: &Path) -> Result<HostMetadata, io::Error> {
        let state = self.state.lock().unwrap();
        if let Some(kind) = state.metadata_errors.get(path) {
            return Err(io::Error::new(*kind, "injected metadata failure"));
        }
        if file_ancestor_exists(&state, path) {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "file in path"));
        }
        if let Some(bytes) = state.files.get(path) {
            return Ok(HostMetadata {
                len: u64::try_from(bytes.len()).unwrap(),
                is_dir: false,
            });
        }
        if state.dirs.contains(path) {
            return Ok(HostMetadata {
                len: 0,
                is_dir: true,
            });
        }
        Err(io::Error::new(io::ErrorKind::NotFound, "no such path"))
    }

    fn create_write(&self, path: &Path) -> Result<Box<dyn crate::host::HostWriter>, io::Error> {
        let mut state = self.state.lock().unwrap();
        let rendered = path.to_string_lossy().into_owned();
        if state
            .fail_create_contains
            .iter()
            .any(|needle| rendered.contains(needle.as_str()))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "injected create failure",
            ));
        }
        let fail_after = state.write_fail_after;
        let flush_fails = state.flush_fails;
        state.files.insert(path.to_path_buf(), Vec::new());
        state.open_writers.insert(path.to_path_buf());
        drop(state);
        Ok(Box::new(FakeWriter {
            state: Arc::clone(&self.state),
            path: path.to_path_buf(),
            written: 0,
            fail_after,
            flush_fails,
        }))
    }

    fn remove_file(&self, path: &Path) -> Result<(), io::Error> {
        let mut state = self.state.lock().unwrap();
        if state.remove_open_writer_fails && state.open_writers.contains(path) {
            return Err(io::Error::other("writer is still open"));
        }
        if state.files.remove(path).is_some() {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::NotFound, "no such file"))
        }
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), io::Error> {
        let mut state = self.state.lock().unwrap();
        if state.rename_fails {
            return Err(io::Error::other("injected rename failure"));
        }
        match state.files.remove(from) {
            Some(bytes) => {
                state.files.insert(to.to_path_buf(), bytes);
                Ok(())
            }
            None => Err(io::Error::new(io::ErrorKind::NotFound, "no such file")),
        }
    }
}

struct FakeFile {
    data: Vec<u8>,
    position: usize,
    short_read: usize,
}

impl Read for FakeFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let remaining = self.data.len().saturating_sub(self.position);
        if remaining == 0 {
            return Ok(0);
        }
        let mut count = remaining.min(buffer.len());
        if self.short_read > 0 {
            count = count.min(self.short_read);
        }
        buffer[..count].copy_from_slice(&self.data[self.position..self.position + count]);
        self.position += count;
        Ok(count)
    }
}

impl Drop for FakeWriter {
    fn drop(&mut self) {
        self.state.lock().unwrap().open_writers.remove(&self.path);
    }
}

impl Seek for FakeFile {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::Current(offset) => {
                i128::from(u64::try_from(self.position).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "position is too large")
                })?) + i128::from(offset)
            }
            SeekFrom::End(offset) => {
                i128::from(u64::try_from(self.data.len()).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "file is too large")
                })?) + i128::from(offset)
            }
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to a negative position",
            ));
        }
        self.position = usize::try_from(target).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "seek position is too large")
        })?;
        u64::try_from(self.position)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek position is too large"))
    }
}

struct FakeWriter {
    state: Arc<Mutex<FakeState>>,
    path: PathBuf,
    written: usize,
    fail_after: Option<usize>,
    flush_fails: bool,
}

impl Write for FakeWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if let Some(limit) = self.fail_after
            && self.written >= limit
        {
            return Err(io::Error::other("injected write failure"));
        }
        let allowed = self.fail_after.map_or(buffer.len(), |limit| {
            limit.saturating_sub(self.written).min(buffer.len())
        });
        if allowed == 0 {
            return Err(io::Error::other("injected write failure"));
        }
        let mut state = self.state.lock().unwrap();
        let entry = state.files.entry(self.path.clone()).or_default();
        entry.extend_from_slice(&buffer[..allowed]);
        self.written += allowed;
        Ok(allowed)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.flush_fails {
            return Err(io::Error::other("injected flush failure"));
        }
        Ok(())
    }
}

pub struct ZipSpec<'a> {
    pub name: &'a str,
    pub method: u16,
    pub data: &'a [u8],
    pub flags: u16,
}

impl<'a> ZipSpec<'a> {
    pub fn stored(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            name,
            method: 0,
            data,
            flags: 0,
        }
    }

    pub fn deflated(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            name,
            method: 8,
            data,
            flags: 0,
        }
    }
}

pub fn build_zip(entries: &[ZipSpec<'_>]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut central = Vec::new();
    for entry in entries {
        let compressed = if entry.method == 8 {
            deflate_fixed(entry.data)
        } else {
            entry.data.to_vec()
        };
        let offset = u32::try_from(output.len()).unwrap();
        let crc = crc32fast::hash(entry.data);
        let name = entry.name.as_bytes();
        output.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        output.extend_from_slice(&20_u16.to_le_bytes());
        output.extend_from_slice(&entry.flags.to_le_bytes());
        output.extend_from_slice(&entry.method.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(&crc.to_le_bytes());
        output.extend_from_slice(&(u32::try_from(compressed.len()).unwrap()).to_le_bytes());
        output.extend_from_slice(&(u32::try_from(entry.data.len()).unwrap()).to_le_bytes());
        output.extend_from_slice(&(u16::try_from(name.len()).unwrap()).to_le_bytes());
        output.extend_from_slice(&0_u16.to_le_bytes());
        output.extend_from_slice(name);
        output.extend_from_slice(&compressed);

        central.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        central.extend_from_slice(&20_u16.to_le_bytes());
        central.extend_from_slice(&20_u16.to_le_bytes());
        central.extend_from_slice(&entry.flags.to_le_bytes());
        central.extend_from_slice(&entry.method.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(u32::try_from(compressed.len()).unwrap()).to_le_bytes());
        central.extend_from_slice(&(u32::try_from(entry.data.len()).unwrap()).to_le_bytes());
        central.extend_from_slice(&(u16::try_from(name.len()).unwrap()).to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let cd_offset = u32::try_from(output.len()).unwrap();
    output.extend_from_slice(&central);
    let count = u16::try_from(entries.len()).unwrap();
    output.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&count.to_le_bytes());
    output.extend_from_slice(&(u32::try_from(central.len()).unwrap()).to_le_bytes());
    output.extend_from_slice(&cd_offset.to_le_bytes());
    output.extend_from_slice(&0_u16.to_le_bytes());
    output
}

fn deflate_fixed(data: &[u8]) -> Vec<u8> {
    let mut writer = BitWriter::default();
    writer.write_bits(1, 1);
    writer.write_bits(1, 2);
    for &byte in data {
        let (code, length) = fixed_literal(byte);
        writer.write_code(code, length);
    }
    writer.write_code(256, 7);
    writer.finish()
}

fn fixed_literal(symbol: u8) -> (u32, u32) {
    let symbol = u32::from(symbol);
    if symbol < 144 {
        (0x30 + symbol, 8)
    } else {
        (0x190 + symbol - 144, 9)
    }
}

#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    bit: u32,
    count: u32,
}

impl BitWriter {
    fn push(&mut self, bit: u32) {
        self.bit |= bit << self.count;
        self.count += 1;
        if self.count == 8 {
            self.bytes.push(self.bit.to_le_bytes()[0]);
            self.bit = 0;
            self.count = 0;
        }
    }

    fn write_bits(&mut self, value: u32, count: u32) {
        for index in 0..count {
            self.push((value >> index) & 1);
        }
    }

    fn write_code(&mut self, code: u32, count: u32) {
        for index in (0..count).rev() {
            self.push((code >> index) & 1);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            self.bytes.push(self.bit.to_le_bytes()[0]);
        }
        self.bytes
    }
}
