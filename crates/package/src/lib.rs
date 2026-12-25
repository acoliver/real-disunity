use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use thiserror::Error;
use worldrunner_asset_id::{
    ArtifactKind, AssetVariant, ContentHash, LogicalAssetId, SourceProvenance,
};

const MAGIC: [u8; 8] = *b"RDPACK01";
const FORMAT_VERSION: u32 = 2;
const HEADER_LENGTH: usize = 64;
const BUILD_CHUNK_BYTES: usize = 256 * 1024;
const BUILD_ZSTD_LEVEL: i32 = 9;
const BUILD_MINIMUM_COMPRESSION_SAVINGS: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PackageKind {
    Base,
    Patch,
    Dlc,
    Mod,
    Development,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PackageManifest {
    pub package_id: String,
    pub semantic_version: String,
    pub package_kind: PackageKind,
    pub content_schema: u32,
}

#[derive(Clone, Debug)]
pub struct AssetInput {
    pub logical_id: LogicalAssetId,
    pub variant: AssetVariant,
    pub kind: ArtifactKind,
    pub dependencies: Vec<LogicalAssetId>,
    pub provenance: SourceProvenance,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct AssetKey {
    pub logical_id: LogicalAssetId,
    pub variant: AssetVariant,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ChunkCodec {
    Raw,
    Zstd,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PackageChunk {
    pub offset: u64,
    pub stored_length: u64,
    pub uncompressed_length: u64,
    pub codec: ChunkCodec,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PackageEntry {
    pub key: AssetKey,
    pub kind: ArtifactKind,
    pub content_hash: ContentHash,
    pub uncompressed_length: u64,
    pub chunks: Vec<PackageChunk>,
    pub dependencies: Vec<LogicalAssetId>,
    pub provenance: SourceProvenance,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct PackageIndex {
    manifest: PackageManifest,
    entries: Vec<PackageEntry>,
}

#[derive(Clone, Copy, Debug)]
pub struct PackageLimits {
    pub max_package_bytes: usize,
    pub max_index_bytes: usize,
    pub max_asset_bytes: usize,
    pub max_entries: usize,
    pub max_chunks_per_asset: usize,
    pub max_total_chunks: usize,
}

impl Default for PackageLimits {
    fn default() -> Self {
        Self {
            max_package_bytes: 8 * 1024 * 1024 * 1024,
            max_index_bytes: 64 * 1024 * 1024,
            max_asset_bytes: 2 * 1024 * 1024 * 1024,
            max_entries: 1_000_000,
            max_chunks_per_asset: 65_536,
            max_total_chunks: 4_000_000,
        }
    }
}

pub struct PackageBuilder {
    manifest: PackageManifest,
    assets: Vec<AssetInput>,
}

impl PackageBuilder {
    pub fn new(manifest: PackageManifest) -> Self {
        Self {
            manifest,
            assets: Vec::new(),
        }
    }

    pub fn add(&mut self, asset: AssetInput) {
        self.assets.push(asset);
    }

    pub fn build(mut self) -> Result<BuiltPackage, PackageError> {
        order_and_validate(&mut self.assets)?;
        let encoded_assets = encode_unique_payloads(&self.assets)?;

        let mut output = vec![0_u8; HEADER_LENGTH];
        let stored_chunks = append_chunk_payloads(&mut output, encoded_assets)?;
        let entries = describe_entries(self.assets, &stored_chunks)?;

        let index = postcard::to_allocvec(&PackageIndex {
            manifest: self.manifest,
            entries,
        })?;
        let index_offset = u64::try_from(output.len()).map_err(|_| PackageError::SizeOverflow)?;
        let index_length = u64::try_from(index.len()).map_err(|_| PackageError::SizeOverflow)?;
        let index_hash = ContentHash::of(&index);
        output.extend_from_slice(&index);
        write_header(
            &mut output[..HEADER_LENGTH],
            index_offset,
            index_length,
            index_hash,
        );
        let package_hash = ContentHash::of(&output);
        Ok(BuiltPackage {
            bytes: output,
            package_hash,
        })
    }
}

/// Sorts assets into their canonical order and rejects the two shapes a package
/// cannot represent: a repeated key, and an asset depending on itself.
fn order_and_validate(assets: &mut [AssetInput]) -> Result<(), PackageError> {
    assets.sort_by(|left, right| {
        (&left.logical_id, &left.variant).cmp(&(&right.logical_id, &right.variant))
    });
    let mut seen_keys = BTreeSet::new();
    for asset in assets.iter_mut() {
        let key = AssetKey {
            logical_id: asset.logical_id.clone(),
            variant: asset.variant.clone(),
        };
        if !seen_keys.insert(key.clone()) {
            return Err(PackageError::DuplicateAsset(key));
        }
        asset.dependencies.sort();
        asset.dependencies.dedup();
        if asset.dependencies.contains(&asset.logical_id) {
            return Err(PackageError::SelfDependency(asset.logical_id.clone()));
        }
    }
    Ok(())
}

/// Encodes each distinct payload once, so assets sharing bytes share chunks.
fn encode_unique_payloads(
    assets: &[AssetInput],
) -> Result<BTreeMap<ContentHash, EncodedAsset>, PackageError> {
    let mut encoded_assets = BTreeMap::<ContentHash, EncodedAsset>::new();
    for asset in assets {
        let hash = ContentHash::of(&asset.bytes);
        if let std::collections::btree_map::Entry::Vacant(entry) = encoded_assets.entry(hash) {
            entry.insert(encode_asset(&asset.bytes)?);
        }
    }
    Ok(encoded_assets)
}

/// Writes every encoded chunk into the output buffer, returning the descriptors
/// that record where each one landed.
fn append_chunk_payloads(
    output: &mut Vec<u8>,
    encoded_assets: BTreeMap<ContentHash, EncodedAsset>,
) -> Result<BTreeMap<ContentHash, Vec<PackageChunk>>, PackageError> {
    let mut stored_chunks = BTreeMap::<ContentHash, Vec<PackageChunk>>::new();
    for (hash, encoded) in encoded_assets {
        let mut descriptors = Vec::with_capacity(encoded.chunks.len());
        for chunk in encoded.chunks {
            let offset = u64::try_from(output.len()).map_err(|_| PackageError::SizeOverflow)?;
            let stored_length =
                u64::try_from(chunk.bytes.len()).map_err(|_| PackageError::SizeOverflow)?;
            output.extend_from_slice(&chunk.bytes);
            descriptors.push(PackageChunk {
                offset,
                stored_length,
                uncompressed_length: chunk.uncompressed_length,
                codec: chunk.codec,
            });
        }
        stored_chunks.insert(hash, descriptors);
    }
    Ok(stored_chunks)
}

fn describe_entries(
    assets: Vec<AssetInput>,
    stored_chunks: &BTreeMap<ContentHash, Vec<PackageChunk>>,
) -> Result<Vec<PackageEntry>, PackageError> {
    assets
        .into_iter()
        .map(|asset| {
            let content_hash = ContentHash::of(&asset.bytes);
            let length =
                u64::try_from(asset.bytes.len()).map_err(|_| PackageError::SizeOverflow)?;
            Ok(PackageEntry {
                key: AssetKey {
                    logical_id: asset.logical_id,
                    variant: asset.variant,
                },
                kind: asset.kind,
                content_hash,
                uncompressed_length: length,
                chunks: stored_chunks[&content_hash].clone(),
                dependencies: asset.dependencies,
                provenance: asset.provenance,
            })
        })
        .collect()
}

struct EncodedAsset {
    chunks: Vec<EncodedChunk>,
}

struct EncodedChunk {
    bytes: Vec<u8>,
    uncompressed_length: u64,
    codec: ChunkCodec,
}

fn encode_asset(bytes: &[u8]) -> Result<EncodedAsset, PackageError> {
    let mut chunks = Vec::new();
    for source in bytes.chunks(BUILD_CHUNK_BYTES) {
        let compressed = zstd::bulk::compress(source, BUILD_ZSTD_LEVEL)?;
        let use_compressed = compressed
            .len()
            .checked_add(BUILD_MINIMUM_COMPRESSION_SAVINGS)
            .is_some_and(|threshold| threshold < source.len());
        chunks.push(EncodedChunk {
            bytes: if use_compressed {
                compressed
            } else {
                source.to_vec()
            },
            uncompressed_length: u64::try_from(source.len())
                .map_err(|_| PackageError::SizeOverflow)?,
            codec: if use_compressed {
                ChunkCodec::Zstd
            } else {
                ChunkCodec::Raw
            },
        });
    }
    Ok(EncodedAsset { chunks })
}

pub struct BuiltPackage {
    pub bytes: Vec<u8>,
    pub package_hash: ContentHash,
}

pub struct Package {
    bytes: Vec<u8>,
    manifest: PackageManifest,
    entries: Vec<PackageEntry>,
}

impl Package {
    pub fn parse(bytes: Vec<u8>, limits: PackageLimits) -> Result<Self, PackageError> {
        if bytes.len() > limits.max_package_bytes {
            return Err(PackageError::LimitExceeded("package bytes"));
        }
        if bytes.len() < HEADER_LENGTH {
            return Err(PackageError::TruncatedHeader);
        }
        let header = decode_header(&bytes[..HEADER_LENGTH], bytes.len(), limits)?;
        let index_bytes = &bytes[header.index_offset..header.index_end];
        let index = decode_index(
            index_bytes,
            header.expected_index_hash,
            header.index_offset,
            bytes.len(),
            limits,
        )?;
        Ok(Self {
            bytes,
            manifest: index.manifest,
            entries: index.entries,
        })
    }

    pub const fn manifest(&self) -> &PackageManifest {
        &self.manifest
    }

    pub fn entries(&self) -> &[PackageEntry] {
        &self.entries
    }

    pub fn read(&self, key: &AssetKey) -> Result<Vec<u8>, PackageError> {
        let index = self
            .entries
            .binary_search_by(|entry| entry.key.cmp(key))
            .map_err(|_| PackageError::AssetNotFound)?;
        let entry = &self.entries[index];
        let capacity =
            usize::try_from(entry.uncompressed_length).map_err(|_| PackageError::SizeOverflow)?;
        let mut output = Vec::with_capacity(capacity);
        for chunk in &entry.chunks {
            let start = usize::try_from(chunk.offset).map_err(|_| PackageError::SizeOverflow)?;
            let stored_length =
                usize::try_from(chunk.stored_length).map_err(|_| PackageError::SizeOverflow)?;
            let end = start
                .checked_add(stored_length)
                .ok_or(PackageError::SizeOverflow)?;
            let stored = self
                .bytes
                .get(start..end)
                .ok_or(PackageError::InvalidBlobExtent)?;
            let uncompressed_length = usize::try_from(chunk.uncompressed_length)
                .map_err(|_| PackageError::SizeOverflow)?;
            match chunk.codec {
                ChunkCodec::Raw => output.extend_from_slice(stored),
                ChunkCodec::Zstd => {
                    let decoded = zstd::bulk::decompress(stored, uncompressed_length)?;
                    if decoded.len() != uncompressed_length {
                        return Err(PackageError::ChunkLengthMismatch);
                    }
                    output.extend_from_slice(&decoded);
                }
            }
        }
        if output.len() != capacity {
            return Err(PackageError::AssetLengthMismatch(entry.key.clone()));
        }
        if ContentHash::of(&output) != entry.content_hash {
            return Err(PackageError::BlobHashMismatch(entry.key.clone()));
        }
        Ok(output)
    }
}

pub struct FilePackage {
    file: File,
    file_length: u64,
    manifest: PackageManifest,
    entries: Vec<PackageEntry>,
}

impl FilePackage {
    pub fn open(path: impl AsRef<Path>, limits: PackageLimits) -> Result<Self, PackageError> {
        let mut file = File::open(path)?;
        let file_length = file.metadata()?.len();
        let package_length =
            usize::try_from(file_length).map_err(|_| PackageError::SizeOverflow)?;
        if package_length > limits.max_package_bytes {
            return Err(PackageError::LimitExceeded("package bytes"));
        }
        if package_length < HEADER_LENGTH {
            return Err(PackageError::TruncatedHeader);
        }

        let mut header_bytes = [0_u8; HEADER_LENGTH];
        file.read_exact(&mut header_bytes)?;
        let header = decode_header(&header_bytes, package_length, limits)?;
        file.seek(SeekFrom::Start(
            u64::try_from(header.index_offset).map_err(|_| PackageError::SizeOverflow)?,
        ))?;
        let mut index_bytes = vec![0_u8; header.index_length];
        file.read_exact(&mut index_bytes)?;
        let index = decode_index(
            &index_bytes,
            header.expected_index_hash,
            header.index_offset,
            package_length,
            limits,
        )?;
        Ok(Self {
            file,
            file_length,
            manifest: index.manifest,
            entries: index.entries,
        })
    }

    pub const fn manifest(&self) -> &PackageManifest {
        &self.manifest
    }

    pub fn entries(&self) -> &[PackageEntry] {
        &self.entries
    }

    pub fn read(&mut self, key: &AssetKey) -> Result<Vec<u8>, PackageError> {
        if self.file.metadata()?.len() != self.file_length {
            return Err(PackageError::PackageChanged);
        }
        let index = self
            .entries
            .binary_search_by(|entry| entry.key.cmp(key))
            .map_err(|_| PackageError::AssetNotFound)?;
        let entry = &self.entries[index];
        let capacity =
            usize::try_from(entry.uncompressed_length).map_err(|_| PackageError::SizeOverflow)?;
        let mut output = Vec::with_capacity(capacity);
        for chunk in &entry.chunks {
            let stored_length =
                usize::try_from(chunk.stored_length).map_err(|_| PackageError::SizeOverflow)?;
            let mut stored = vec![0_u8; stored_length];
            self.file.seek(SeekFrom::Start(chunk.offset))?;
            self.file.read_exact(&mut stored)?;
            let uncompressed_length = usize::try_from(chunk.uncompressed_length)
                .map_err(|_| PackageError::SizeOverflow)?;
            match chunk.codec {
                ChunkCodec::Raw => output.extend_from_slice(&stored),
                ChunkCodec::Zstd => {
                    let decoded = zstd::bulk::decompress(&stored, uncompressed_length)?;
                    if decoded.len() != uncompressed_length {
                        return Err(PackageError::ChunkLengthMismatch);
                    }
                    output.extend_from_slice(&decoded);
                }
            }
        }
        if output.len() != capacity {
            return Err(PackageError::AssetLengthMismatch(entry.key.clone()));
        }
        if ContentHash::of(&output) != entry.content_hash {
            return Err(PackageError::BlobHashMismatch(entry.key.clone()));
        }
        Ok(output)
    }
}

struct PackageHeader {
    index_offset: usize,
    index_length: usize,
    index_end: usize,
    expected_index_hash: ContentHash,
}

fn decode_header(
    bytes: &[u8],
    package_length: usize,
    limits: PackageLimits,
) -> Result<PackageHeader, PackageError> {
    if bytes[..8] != MAGIC {
        return Err(PackageError::InvalidMagic);
    }
    let version = read_u32(bytes, 8)?;
    if version != FORMAT_VERSION {
        return Err(PackageError::UnsupportedVersion(version));
    }
    if read_u32(bytes, 12)? != 0 {
        return Err(PackageError::NonzeroReservedHeaderField);
    }
    let index_offset =
        usize::try_from(read_u64(bytes, 16)?).map_err(|_| PackageError::SizeOverflow)?;
    let index_length =
        usize::try_from(read_u64(bytes, 24)?).map_err(|_| PackageError::SizeOverflow)?;
    if index_length > limits.max_index_bytes {
        return Err(PackageError::LimitExceeded("index bytes"));
    }
    let index_end = index_offset
        .checked_add(index_length)
        .ok_or(PackageError::SizeOverflow)?;
    if index_offset < HEADER_LENGTH || index_end != package_length {
        return Err(PackageError::InvalidIndexExtent);
    }
    let expected_index_hash = ContentHash(
        bytes[32..64]
            .try_into()
            .map_err(|_| PackageError::TruncatedHeader)?,
    );
    Ok(PackageHeader {
        index_offset,
        index_length,
        index_end,
        expected_index_hash,
    })
}

fn decode_index(
    index_bytes: &[u8],
    expected_hash: ContentHash,
    index_offset: usize,
    package_length: usize,
    limits: PackageLimits,
) -> Result<PackageIndex, PackageError> {
    if ContentHash::of(index_bytes) != expected_hash {
        return Err(PackageError::IndexHashMismatch);
    }
    let (index, remaining): (PackageIndex, &[u8]) = postcard::take_from_bytes(index_bytes)?;
    if !remaining.is_empty() {
        return Err(PackageError::InvalidIndexExtent);
    }
    if index.entries.len() > limits.max_entries {
        return Err(PackageError::LimitExceeded("entry count"));
    }
    validate_entries(&index.entries, index_offset, package_length, limits)?;
    Ok(index)
}

fn validate_entries(
    entries: &[PackageEntry],
    index_offset: usize,
    package_length: usize,
    limits: PackageLimits,
) -> Result<(), PackageError> {
    let mut previous = None;
    let mut total_chunks = 0_usize;
    for entry in entries {
        validate_entry_order_and_dependencies(entry, &mut previous)?;
        validate_entry_limits(entry, &mut total_chunks, limits)?;
        validate_entry_chunks(entry, index_offset, package_length)?;
    }
    Ok(())
}

fn validate_entry_order_and_dependencies<'a>(
    entry: &'a PackageEntry,
    previous: &mut Option<&'a AssetKey>,
) -> Result<(), PackageError> {
    if let Some(previous) = previous
        && *previous >= &entry.key
    {
        return Err(PackageError::UnsortedOrDuplicateEntries);
    }
    *previous = Some(&entry.key);
    if entry.dependencies.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(PackageError::UnsortedOrDuplicateDependencies);
    }
    if entry.dependencies.contains(&entry.key.logical_id) {
        return Err(PackageError::SelfDependency(entry.key.logical_id.clone()));
    }
    Ok(())
}

fn validate_entry_limits(
    entry: &PackageEntry,
    total_chunks: &mut usize,
    limits: PackageLimits,
) -> Result<(), PackageError> {
    if entry.chunks.len() > limits.max_chunks_per_asset {
        return Err(PackageError::LimitExceeded("chunks per asset"));
    }
    *total_chunks = total_chunks
        .checked_add(entry.chunks.len())
        .ok_or(PackageError::SizeOverflow)?;
    if *total_chunks > limits.max_total_chunks {
        return Err(PackageError::LimitExceeded("total chunks"));
    }
    let uncompressed_length =
        usize::try_from(entry.uncompressed_length).map_err(|_| PackageError::SizeOverflow)?;
    if uncompressed_length > limits.max_asset_bytes {
        return Err(PackageError::LimitExceeded("asset bytes"));
    }
    Ok(())
}

fn validate_entry_chunks(
    entry: &PackageEntry,
    index_offset: usize,
    package_length: usize,
) -> Result<(), PackageError> {
    let mut decoded_total = 0_u64;
    for chunk in &entry.chunks {
        if chunk.codec == ChunkCodec::Raw && chunk.stored_length != chunk.uncompressed_length {
            return Err(PackageError::ChunkLengthMismatch);
        }
        decoded_total = decoded_total
            .checked_add(chunk.uncompressed_length)
            .ok_or(PackageError::SizeOverflow)?;
        let start = usize::try_from(chunk.offset).map_err(|_| PackageError::SizeOverflow)?;
        let length =
            usize::try_from(chunk.stored_length).map_err(|_| PackageError::SizeOverflow)?;
        let end = start
            .checked_add(length)
            .ok_or(PackageError::SizeOverflow)?;
        if start < HEADER_LENGTH || end > index_offset || end > package_length {
            return Err(PackageError::InvalidBlobExtent);
        }
    }
    if decoded_total != entry.uncompressed_length {
        return Err(PackageError::AssetLengthMismatch(entry.key.clone()));
    }
    Ok(())
}

fn write_header(output: &mut [u8], index_offset: u64, index_length: u64, hash: ContentHash) {
    output[..8].copy_from_slice(&MAGIC);
    output[8..12].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    output[12..16].copy_from_slice(&0_u32.to_le_bytes());
    output[16..24].copy_from_slice(&index_offset.to_le_bytes());
    output[24..32].copy_from_slice(&index_length.to_le_bytes());
    output[32..64].copy_from_slice(&hash.0);
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, PackageError> {
    bytes
        .get(offset..offset + 4)
        .ok_or(PackageError::TruncatedHeader)?
        .try_into()
        .map(u32::from_le_bytes)
        .map_err(|_| PackageError::TruncatedHeader)
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, PackageError> {
    bytes
        .get(offset..offset + 8)
        .ok_or(PackageError::TruncatedHeader)?
        .try_into()
        .map(u64::from_le_bytes)
        .map_err(|_| PackageError::TruncatedHeader)
}

#[derive(Debug, Error)]
pub enum PackageError {
    #[error("package serialization failed: {0}")]
    Serialization(#[from] postcard::Error),
    #[error("package I/O or compression failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("package header is truncated")]
    TruncatedHeader,
    #[error("package magic is invalid")]
    InvalidMagic,
    #[error("package format version {0} is unsupported")]
    UnsupportedVersion(u32),
    #[error("package header reserved field is nonzero")]
    NonzeroReservedHeaderField,
    #[error("package size arithmetic overflowed")]
    SizeOverflow,
    #[error("package limit exceeded: {0}")]
    LimitExceeded(&'static str),
    #[error("package index extent is invalid or contains trailing bytes")]
    InvalidIndexExtent,
    #[error("package index hash does not match")]
    IndexHashMismatch,
    #[error("package changed after it was opened")]
    PackageChanged,
    #[error("package entries are unsorted or duplicated")]
    UnsortedOrDuplicateEntries,
    #[error("asset dependencies are unsorted or duplicated")]
    UnsortedOrDuplicateDependencies,
    #[error("package contains duplicate asset {0:?}")]
    DuplicateAsset(AssetKey),
    #[error("asset {0} depends on itself")]
    SelfDependency(LogicalAssetId),
    #[error("package blob extent is invalid")]
    InvalidBlobExtent,
    #[error("asset does not exist in package")]
    AssetNotFound,
    #[error("chunk length is inconsistent")]
    ChunkLengthMismatch,
    #[error("asset length does not match for {0:?}")]
    AssetLengthMismatch(AssetKey),
    #[error("asset blob hash does not match for {0:?}")]
    BlobHashMismatch(AssetKey),
}

mod dir;
mod error;
mod host;
mod mounts;
mod paths;
mod zip;

pub use dir::{DirEntry, DirHandle, EntryKind, ReadStream, Stat, WriteStream};
pub use error::{LookupSource, SourceError};
pub use host::{HostDirEntry, HostFile, HostFs, HostMetadata, HostWriter, RealHostFs};
pub use mounts::{MountAccess, MountId, MountPlacement, MountTable};
pub use paths::VirtualPath;
pub use zip::ZipLimits;

#[cfg(test)]
mod dir_tests;
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod mounts_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod zip_tests;
