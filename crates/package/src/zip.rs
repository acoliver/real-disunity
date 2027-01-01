use miniz_oxide::inflate::{
    TINFLStatus,
    core::{
        DecompressorOxide, decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    },
};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Bound;

use crate::dir::{DirEntry, EntryKind};
use crate::error::SourceError;
use crate::paths::VirtualPath;

const CENTRAL_DIRECTORY_ENTRY: u32 = 0x0201_4b50;
const LOCAL_FILE_HEADER: u32 = 0x0403_4b50;
const EOCD_LENGTH: usize = 22;
const CENTRAL_HEADER_LENGTH: usize = 46;
const LOCAL_HEADER_LENGTH: usize = 30;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;
const MAX_DEFLATE_RATIO: u64 = 1_032;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Resource limits applied while reading a ZIP archive index and entries.
pub struct ZipLimits {
    pub max_archive_bytes: usize,
    pub max_index_bytes: usize,
    pub max_entries: usize,
    pub max_entry_bytes: usize,
}

impl Default for ZipLimits {
    fn default() -> Self {
        Self {
            max_archive_bytes: 8 * 1024 * 1024 * 1024,
            max_index_bytes: 64 * 1024 * 1024,
            max_entries: 1_000_000,
            max_entry_bytes: 2 * 1024 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ZipEntry {
    pub name: VirtualPath,
    pub is_dir: bool,
    pub method: u16,
    pub crc32: u32,
    pub compressed_size: u32,
    pub uncompressed_size: u32,
    pub local_offset: u32,
}

#[derive(Debug)]
pub(crate) struct ZipIndex {
    entries: BTreeMap<VirtualPath, ZipEntry>,
    archive_length: u64,
}

impl ZipIndex {
    pub fn load_from_reader<R: Read + Seek>(
        reader: &mut R,
        limits: &ZipLimits,
    ) -> Result<Self, SourceError> {
        let archive_length = reader.seek(SeekFrom::End(0))?;
        let archive_cap = u64::try_from(limits.max_archive_bytes)
            .map_err(|_| SourceError::LimitExceeded("archive bytes"))?;
        if archive_length > archive_cap {
            return Err(SourceError::LimitExceeded("archive bytes"));
        }
        let record = read_end_record(reader, archive_length)?;
        let entries = read_central_directory(reader, archive_length, &record, limits)?;
        Ok(Self {
            entries,
            archive_length,
        })
    }

    pub fn lookup(&self, path: &VirtualPath) -> Option<&ZipEntry> {
        self.entries.get(path)
    }

    pub fn is_directory(&self, path: &VirtualPath) -> bool {
        if let Some(entry) = self.entries.get(path) {
            return entry.is_dir;
        }
        path.is_root()
            || self
                .entries
                .range((Bound::Excluded(path.clone()), Bound::Unbounded))
                .next()
                .is_some_and(|(candidate, _)| path.is_prefix_of(candidate))
    }

    /// Lists the direct children of a directory, each once.
    pub fn children(&self, dir: &VirtualPath) -> Vec<DirEntry> {
        let depth = dir.segments().len();
        let mut result: Vec<DirEntry> = Vec::new();
        for (path, entry) in self
            .entries
            .range((Bound::Excluded(dir.clone()), Bound::Unbounded))
            .take_while(|(path, _)| dir.is_prefix_of(path))
        {
            let Some(name) = path.segments().get(depth) else {
                continue;
            };
            // Paths are sorted, so everything under one child is adjacent.
            if result.last().is_some_and(|last| last.name == *name) {
                continue;
            }
            let is_dir = entry.is_dir || path.segments().len() > depth + 1;
            result.push(DirEntry {
                name: name.clone(),
                kind: if is_dir {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                },
            });
        }
        result
    }

    pub fn extract_from_reader<R: Read + Seek>(
        &self,
        reader: &mut R,
        entry: &ZipEntry,
    ) -> Result<Vec<u8>, SourceError> {
        let uncompressed_size = usize::try_from(entry.uncompressed_size)
            .map_err(|_| SourceError::InvalidData("entry size is too large".to_owned()))?;
        if entry.method == DEFLATED {
            let max_uncompressed =
                u64::from(entry.compressed_size).saturating_mul(MAX_DEFLATE_RATIO);
            if u64::from(entry.uncompressed_size) > max_uncompressed {
                return Err(SourceError::InvalidData(
                    "deflated entry expands beyond the deflate ratio limit".to_owned(),
                ));
            }
        }
        let data = self.read_entry_data(reader, entry)?;
        let output = match entry.method {
            STORED => {
                if data.len() != uncompressed_size {
                    return Err(SourceError::InvalidData(
                        "stored entry length mismatch".to_owned(),
                    ));
                }
                data
            }
            DEFLATED => inflate_raw(&data, uncompressed_size)?,
            _ => return Err(SourceError::Unsupported("compression method")),
        };
        if output.len() != uncompressed_size {
            return Err(SourceError::InvalidData("entry length mismatch".to_owned()));
        }
        if crc32fast::hash(&output) != entry.crc32 {
            return Err(SourceError::InvalidData(
                "entry checksum mismatch".to_owned(),
            ));
        }
        Ok(output)
    }

    fn read_entry_data<R: Read + Seek>(
        &self,
        reader: &mut R,
        entry: &ZipEntry,
    ) -> Result<Vec<u8>, SourceError> {
        let local_offset = u64::from(entry.local_offset);
        let header_end = local_offset
            .checked_add(u64::try_from(LOCAL_HEADER_LENGTH).unwrap_or(u64::MAX))
            .ok_or_else(|| {
                SourceError::InvalidData("local file header extent overflows".to_owned())
            })?;
        if header_end > self.archive_length {
            return Err(SourceError::InvalidData(
                "local file header is truncated".to_owned(),
            ));
        }
        if reader.seek(SeekFrom::End(0))? != self.archive_length {
            return Err(SourceError::InvalidData(
                "archive changed after it was mounted".to_owned(),
            ));
        }
        reader.seek(SeekFrom::Start(local_offset))?;
        let mut header = vec![0_u8; LOCAL_HEADER_LENGTH];
        reader.read_exact(&mut header)?;
        if read_u32(&header, 0) != Some(LOCAL_FILE_HEADER) {
            return Err(SourceError::InvalidData(
                "bad local file header signature".to_owned(),
            ));
        }
        let name_length = usize::from(read_u16(&header, 26).ok_or_else(truncated)?);
        let extra_length = usize::from(read_u16(&header, 28).ok_or_else(truncated)?);
        let data_start = local_offset
            .checked_add(u64::try_from(LOCAL_HEADER_LENGTH).unwrap_or(u64::MAX))
            .and_then(|start| start.checked_add(u64::try_from(name_length).unwrap_or(u64::MAX)))
            .and_then(|start| start.checked_add(u64::try_from(extra_length).unwrap_or(u64::MAX)))
            .ok_or_else(|| SourceError::InvalidData("entry data offset overflows".to_owned()))?;
        let compressed_size = usize::try_from(entry.compressed_size)
            .map_err(|_| SourceError::InvalidData("entry size is too large".to_owned()))?;
        let data_end = data_start
            .checked_add(u64::try_from(compressed_size).unwrap_or(u64::MAX))
            .ok_or_else(|| SourceError::InvalidData("entry data extent overflows".to_owned()))?;
        if data_end > self.archive_length {
            return Err(SourceError::InvalidData(
                "entry data is truncated".to_owned(),
            ));
        }
        let mut data = vec![0_u8; compressed_size];
        reader.seek(SeekFrom::Start(data_start))?;
        reader.read_exact(&mut data)?;
        Ok(data)
    }
}

fn parse_entry(
    bytes: &[u8],
    position: usize,
    cd_end: usize,
    limits: &ZipLimits,
) -> Result<(Option<ZipEntry>, usize), SourceError> {
    let fields = read_entry_fields(bytes, position)?;
    validate_entry_fields(&fields)?;
    parse_entry_name(bytes, position, cd_end, limits, &fields)
}

struct EntryFields {
    flags: u16,
    method: u16,
    crc32: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    name_length: usize,
    extra_length: usize,
    comment_length: usize,
    disk_start: u16,
    local_offset: u32,
}

fn read_entry_fields(bytes: &[u8], position: usize) -> Result<EntryFields, SourceError> {
    let header = bytes
        .get(position..position + CENTRAL_HEADER_LENGTH)
        .ok_or_else(|| SourceError::InvalidData("truncated central directory entry".to_owned()))?;
    if read_u32(header, 0) != Some(CENTRAL_DIRECTORY_ENTRY) {
        return Err(SourceError::InvalidData(
            "bad central directory signature".to_owned(),
        ));
    }
    Ok(EntryFields {
        flags: read_u16(header, 8).ok_or_else(truncated)?,
        method: read_u16(header, 10).ok_or_else(truncated)?,
        crc32: read_u32(header, 16).ok_or_else(truncated)?,
        compressed_size: read_u32(header, 20).ok_or_else(truncated)?,
        uncompressed_size: read_u32(header, 24).ok_or_else(truncated)?,
        name_length: usize::from(read_u16(header, 28).ok_or_else(truncated)?),
        extra_length: usize::from(read_u16(header, 30).ok_or_else(truncated)?),
        comment_length: usize::from(read_u16(header, 32).ok_or_else(truncated)?),
        disk_start: read_u16(header, 34).ok_or_else(truncated)?,
        local_offset: read_u32(header, 42).ok_or_else(truncated)?,
    })
}

fn validate_entry_fields(fields: &EntryFields) -> Result<(), SourceError> {
    if fields.disk_start != 0 {
        return Err(SourceError::Unsupported("multi-disk archive"));
    }
    if fields.flags & 0x1 != 0 {
        return Err(SourceError::Unsupported("encrypted entry"));
    }
    if fields.method != STORED && fields.method != DEFLATED {
        return Err(SourceError::Unsupported("compression method"));
    }
    if fields.compressed_size == u32::MAX
        || fields.uncompressed_size == u32::MAX
        || fields.local_offset == u32::MAX
    {
        return Err(SourceError::Unsupported("ZIP64 entry"));
    }
    Ok(())
}

fn parse_entry_name(
    bytes: &[u8],
    position: usize,
    cd_end: usize,
    limits: &ZipLimits,
    fields: &EntryFields,
) -> Result<(Option<ZipEntry>, usize), SourceError> {
    let name_start = position
        .checked_add(CENTRAL_HEADER_LENGTH)
        .ok_or_else(|| SourceError::InvalidData("central directory entry overflows".to_owned()))?;
    let name_end = name_start
        .checked_add(fields.name_length)
        .ok_or_else(|| SourceError::InvalidData("central directory entry overflows".to_owned()))?;
    let record_end = name_end
        .checked_add(fields.extra_length)
        .and_then(|end| end.checked_add(fields.comment_length))
        .ok_or_else(|| SourceError::InvalidData("central directory entry overflows".to_owned()))?;
    if record_end > cd_end {
        return Err(SourceError::InvalidData(
            "central directory entry extends past the central directory".to_owned(),
        ));
    }
    let name_bytes = bytes.get(name_start..name_end).ok_or_else(|| {
        SourceError::InvalidData("truncated central directory entry name".to_owned())
    })?;
    let name = std::str::from_utf8(name_bytes)
        .map_err(|_| SourceError::InvalidData("entry name is not UTF-8".to_owned()))?;
    let is_dir = name.ends_with('/') || name.ends_with('\\');
    let path = VirtualPath::parse(&name.replace('\\', "/"))
        .map_err(|_| SourceError::InvalidData(format!("entry name {name:?} escapes the root")))?;
    if path.is_root() {
        return Ok((None, record_end));
    }
    match usize::try_from(fields.uncompressed_size) {
        Ok(size) if size <= limits.max_entry_bytes => {}
        _ => return Err(SourceError::LimitExceeded("entry bytes")),
    }
    Ok((
        Some(ZipEntry {
            name: path,
            is_dir,
            method: fields.method,
            crc32: fields.crc32,
            compressed_size: fields.compressed_size,
            uncompressed_size: fields.uncompressed_size,
            local_offset: fields.local_offset,
        }),
        record_end,
    ))
}

struct EndRecord {
    total_entries: u16,
    central_size: usize,
    central_offset: usize,
    absolute_offset: u64,
}

fn read_end_record<R: Read + Seek>(
    reader: &mut R,
    archive_length: u64,
) -> Result<EndRecord, SourceError> {
    let tail_length = usize::try_from(archive_length.min(65_557))
        .map_err(|_| SourceError::InvalidData("archive length is too large".to_owned()))?;
    let tail_start = archive_length
        .checked_sub(
            u64::try_from(tail_length)
                .map_err(|_| SourceError::InvalidData("archive length is too large".to_owned()))?,
        )
        .ok_or_else(|| SourceError::InvalidData("archive length is too large".to_owned()))?;
    let mut tail = vec![0_u8; tail_length];
    reader.seek(SeekFrom::Start(tail_start))?;
    reader.read_exact(&mut tail)?;
    let offset = find_eocd(&tail)
        .ok_or_else(|| SourceError::InvalidData("end of central directory not found".to_owned()))?;
    let fields = read_end_fields(&tail, offset, tail_start)?;
    validate_end_fields(&fields, archive_length)
}

struct EndFields {
    disk_number: u16,
    central_disk: u16,
    entries_on_disk: u16,
    total_entries: u16,
    central_size: u32,
    central_offset: u32,
    comment_length: usize,
    absolute_offset: u64,
}

fn read_end_fields(tail: &[u8], offset: usize, tail_start: u64) -> Result<EndFields, SourceError> {
    let header = tail
        .get(offset..offset + EOCD_LENGTH)
        .ok_or_else(truncated)?;
    Ok(EndFields {
        disk_number: read_u16(header, 4).ok_or_else(truncated)?,
        central_disk: read_u16(header, 6).ok_or_else(truncated)?,
        entries_on_disk: read_u16(header, 8).ok_or_else(truncated)?,
        total_entries: read_u16(header, 10).ok_or_else(truncated)?,
        central_size: read_u32(header, 12).ok_or_else(truncated)?,
        central_offset: read_u32(header, 16).ok_or_else(truncated)?,
        comment_length: usize::from(read_u16(header, 20).ok_or_else(truncated)?),
        absolute_offset: tail_start
            .checked_add(
                u64::try_from(offset).map_err(|_| {
                    SourceError::InvalidData("archive length is too large".to_owned())
                })?,
            )
            .ok_or_else(|| SourceError::InvalidData("archive length is too large".to_owned()))?,
    })
}

fn validate_end_fields(fields: &EndFields, archive_length: u64) -> Result<EndRecord, SourceError> {
    let comment_end = fields
        .absolute_offset
        .checked_add(
            u64::try_from(EOCD_LENGTH)
                .map_err(|_| SourceError::InvalidData("archive length is too large".to_owned()))?,
        )
        .and_then(|end| end.checked_add(u64::try_from(fields.comment_length).ok()?));
    if comment_end != Some(archive_length) {
        return Err(SourceError::InvalidData(
            "end record comment does not end at the file end".to_owned(),
        ));
    }
    if fields.disk_number != 0
        || fields.central_disk != 0
        || fields.entries_on_disk != fields.total_entries
    {
        return Err(SourceError::Unsupported("multi-disk archive"));
    }
    if fields.total_entries == u16::MAX
        || fields.central_size == u32::MAX
        || fields.central_offset == u32::MAX
    {
        return Err(SourceError::Unsupported("ZIP64 archive"));
    }
    Ok(EndRecord {
        total_entries: fields.total_entries,
        central_size: usize::try_from(fields.central_size).map_err(|_| {
            SourceError::InvalidData("central directory size is too large".to_owned())
        })?,
        central_offset: usize::try_from(fields.central_offset).map_err(|_| {
            SourceError::InvalidData("central directory offset is too large".to_owned())
        })?,
        absolute_offset: fields.absolute_offset,
    })
}

fn read_central_directory<R: Read + Seek>(
    reader: &mut R,
    archive_length: u64,
    record: &EndRecord,
    limits: &ZipLimits,
) -> Result<BTreeMap<VirtualPath, ZipEntry>, SourceError> {
    if record.central_size > limits.max_index_bytes {
        return Err(SourceError::LimitExceeded("index bytes"));
    }
    if usize::from(record.total_entries) > limits.max_entries {
        return Err(SourceError::LimitExceeded("entry count"));
    }
    let end = record
        .central_offset
        .checked_add(record.central_size)
        .ok_or_else(|| SourceError::InvalidData("central directory extent overflows".to_owned()))?;
    let end = u64::try_from(end)
        .map_err(|_| SourceError::InvalidData("central directory extent overflows".to_owned()))?;
    if end > record.absolute_offset || end > archive_length {
        return Err(SourceError::InvalidData(
            "central directory extends past its end record".to_owned(),
        ));
    }
    let mut central = vec![0_u8; record.central_size];
    reader.seek(SeekFrom::Start(
        u64::try_from(record.central_offset).map_err(|_| {
            SourceError::InvalidData("central directory offset is too large".to_owned())
        })?,
    ))?;
    reader.read_exact(&mut central)?;
    let mut entries = BTreeMap::new();
    let mut position = 0;
    let mut count = 0;
    while position < record.central_size {
        let (entry, record_end) = parse_entry(&central, position, record.central_size, limits)?;
        if let Some(entry) = entry {
            entries.insert(entry.name.clone(), entry);
        }
        position = record_end;
        count += 1;
    }
    if position != record.central_size || count != usize::from(record.total_entries) {
        return Err(SourceError::InvalidData(
            "central directory entry count mismatch".to_owned(),
        ));
    }
    Ok(entries)
}

fn inflate_raw(data: &[u8], expected_len: usize) -> Result<Vec<u8>, SourceError> {
    let mut output = vec![0_u8; expected_len];
    let mut inflater = DecompressorOxide::new();
    let (status, read, written) = decompress(
        &mut inflater,
        data,
        &mut output,
        0,
        TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    );
    if status != TINFLStatus::Done || read != data.len() || written != expected_len {
        return Err(SourceError::InvalidData(
            "invalid deflate stream".to_owned(),
        ));
    }
    Ok(output)
}

fn find_eocd(tail: &[u8]) -> Option<usize> {
    if tail.len() < EOCD_LENGTH {
        return None;
    }
    let signature: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    let last = tail.len() - EOCD_LENGTH;
    (0..=last).rev().find(|&position| {
        if tail[position..position + 4] != signature {
            return false;
        }
        let Some(comment_length) = read_u16(&tail[position..position + EOCD_LENGTH], 20) else {
            return false;
        };
        position
            .checked_add(EOCD_LENGTH)
            .and_then(|end| end.checked_add(usize::from(comment_length)))
            .is_some_and(|end| end == tail.len())
    })
}

fn truncated() -> SourceError {
    SourceError::InvalidData("truncated archive header".to_owned())
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes
        .get(offset..offset + 2)?
        .try_into()
        .ok()
        .map(u16::from_le_bytes)
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)?
        .try_into()
        .ok()
        .map(u32::from_le_bytes)
}

#[cfg(test)]
#[path = "zip_parser_tests.rs"]
mod parser_tests;
