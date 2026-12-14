//! The public full and delta encodings of a [`GraphicsSnapshot`].
//!
//! The engine image takes the snapshot from its world and [`encode`]s it; the host [`decode`]s it
//! and has the same values, floats included bit for bit. The bytes start with a four byte marker,
//! the framing version and the length of the body. A tagged, length-delimited section owns each
//! payload and its version. The reader indexes bounded payload slices before decoding them.
mod array_parts;
mod cache;
mod codec;
mod command_parts;
mod context_parts;
mod delta;
mod environment_parts;
mod generated_parts;
mod graphics_parts;
mod light_parts;
#[cfg(test)]
pub(crate) mod payload_counts;
mod raster_parts;
mod readback_parts;
mod renderer_list_parts;
mod scene_parts;
mod sections;

use super::{GraphicsSnapshot, OffscreenWork};
pub use cache::SnapshotCache;
use codec::{Reader, Wire, Writer};
pub use delta::{CachedSection, DeltaEntry, DeltaFrame, DeltaKind, apply_delta, encode_delta};
pub use sections::encode_take;

/// Version of the packed frame envelope. Payload versions belong to each section.
pub const WIRE_VERSION: u32 = 31;
/// Most bytes the body of a snapshot holds.
pub const MAX_SNAPSHOT_BYTES: u32 = 1 << 31;

/// Nonzero ABI request for a complete revisioned take, replaying a rejected delivery.
pub const COMPLETE_TAKE: u64 = u64::MAX;

const MARKER: [u8; 4] = *b"DGSN";

/// Why a snapshot could not be encoded or decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    #[error("the snapshot ends before its data does")]
    Truncated,
    #[error("the bytes do not start with the graphics snapshot marker")]
    BadMarker,
    #[error("the snapshot has version {0}, which this reader does not know")]
    UnknownVersion(u32),
    #[error("missing snapshot section {tag:?}")]
    MissingSection { tag: [u8; 4] },
    #[error("unsupported snapshot section {tag:?} version {found}; expected {supported}")]
    UnsupportedSectionVersion {
        tag: [u8; 4],
        found: u16,
        supported: u16,
    },
    #[error("duplicate snapshot section {tag:?}")]
    DuplicateSection { tag: [u8; 4] },
    #[error("unsupported required snapshot section {tag:?}")]
    UnsupportedRequiredSection { tag: [u8; 4] },
    #[error("invalid row {row} in snapshot section {tag:?}")]
    InvalidSectionRow { tag: [u8; 4], row: u32 },
    #[error("column {tag:?} does not match its table row count")]
    ColumnCountMismatch { tag: [u8; 4] },
    #[error("work record {work} cannot refer to renderer set {set}")]
    InvalidRecordSet { work: u32, set: u32 },
    #[error("a length or count is over its limit")]
    TooLong,
    #[error("the value {0} names no variant")]
    UnknownTag(u32),
    #[error("a string is not UTF-8")]
    BadText,
    #[error("a map holds a key twice")]
    DuplicateKey,
    #[error("bytes follow the end of the snapshot")]
    TrailingBytes,
    #[error(
        "a vector or matrix array has no elements, a non-finite component, an empty name or names out of order"
    )]
    InvalidPropertyArray,
    #[error("memory for a vector or matrix array could not be reserved")]
    AllocationFailed,
    #[error("a renderer set names the renderer {0}, which the snapshot does not list")]
    RendererOutOfRange(u32),
    #[error("updated table {tag:?} requires an updated owner {owner:?}")]
    InconsistentSection { tag: [u8; 4], owner: [u8; 4] },
    #[error("invalid indexed generated geometry")]
    InvalidGeneratedGeometry,
}

/// Encodes a snapshot.
///
/// # Errors
/// Fails when the snapshot holds a list or string over its limit, or its body is over
/// [`MAX_SNAPSHOT_BYTES`].
pub fn encode(snapshot: &GraphicsSnapshot) -> Result<Vec<u8>, WireError> {
    let mut out = Writer::new();
    out.raw(&MARKER);
    WIRE_VERSION.write(&mut out)?;
    out.length_prefixed(MAX_SNAPSHOT_BYTES, |out| sections::write(snapshot, out))?;
    Ok(out.into_bytes())
}

/// Decodes a snapshot that [`encode`] wrote.
///
/// # Errors
/// Fails on input that is truncated, has another marker or version, holds a value no encoder
/// writes, has a renderer set that names a renderer the snapshot does not list, or has bytes after
/// the snapshot.
pub fn decode(bytes: &[u8]) -> Result<GraphicsSnapshot, WireError> {
    let frame = frame::Frame::parse(bytes, WIRE_VERSION)?;
    let snapshot = sections::read(frame)?;
    check_renderer_sets(&snapshot)?;
    Ok(snapshot)
}

/// Checks renderer indices and record-set mappings in a decoded or typed snapshot.
///
/// # Errors
/// [`WireError::RendererOutOfRange`] or [`WireError::InvalidRecordSet`].
pub fn check_renderer_sets(snapshot: &GraphicsSnapshot) -> Result<(), WireError> {
    let listed = snapshot.renderers.len();
    let outside = snapshot
        .renderer_sets
        .iter()
        .flatten()
        .find(|&&index| !usize::try_from(index).is_ok_and(|at| at < listed));
    if let Some(&index) = outside {
        return Err(WireError::RendererOutOfRange(index));
    }
    for (&work, &set) in &snapshot.record_sets {
        let record = usize::try_from(work)
            .ok()
            .and_then(|at| snapshot.work.get(at));
        if !matches!(
            record,
            Some(OffscreenWork::CameraRender { .. } | OffscreenWork::Cull { .. })
        ) || !usize::try_from(set).is_ok_and(|at| at < snapshot.renderer_sets.len())
        {
            return Err(WireError::InvalidRecordSet { work, set });
        }
    }
    Ok(())
}

/// Encodes one standalone offscreen-work record, without a snapshot header or sections. A host that takes records one by one reads the variants with variable-length parts
/// from these bytes.
///
/// # Errors
/// Fails when the record holds a list or string over its limit.
pub fn encode_work(work: &OffscreenWork) -> Result<Vec<u8>, WireError> {
    let mut out = Writer::new();
    work.write(&mut out)?;
    Ok(out.into_bytes())
}

/// Decodes a record that [`encode_work`] wrote.
///
/// # Errors
/// Fails on input that is truncated, holds a value no encoder writes, or has bytes after the
/// record.
pub fn decode_work(bytes: &[u8]) -> Result<OffscreenWork, WireError> {
    let mut input = Reader::new(bytes);
    let work = OffscreenWork::read(&mut input)?;
    if input.remaining() != 0 {
        return Err(WireError::TrailingBytes);
    }
    Ok(work)
}

#[cfg(test)]
mod delta_tests;
mod frame;
#[cfg(test)]
mod frame_tests;
