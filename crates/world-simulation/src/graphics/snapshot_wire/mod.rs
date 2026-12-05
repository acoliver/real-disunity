//! A byte encoding of a [`GraphicsSnapshot`], for a host whose world lives in another image.
//!
//! The engine image takes the snapshot from its world and [`encode`]s it; the host [`decode`]s it
//! and has the same values, floats included bit for bit. The bytes start with a four byte marker,
//! the version of the encoding and the length of the body, so a reader can refuse input of a
//! version it does not know before it reads anything else. The body holds the snapshot's fields
//! in the order the encoding lists them: the frame's work first, so a reader that only needs the
//! work list stops after it.
//!
//! A decoder refuses truncated or corrupt input with a named [`WireError`]; it never panics and
//! never allocates more than the input it was given can fill.
mod array_parts;
mod codec;
mod command_parts;
mod context_parts;
mod environment_parts;
mod generated_parts;
mod graphics_parts;
mod light_parts;
mod raster_parts;
mod readback_parts;
mod renderer_list_parts;
mod scene_parts;

use super::{GraphicsSnapshot, OffscreenWork};
use codec::{Reader, Wire, Writer};

/// The version of the encoding this module reads and writes.
///
/// Version 16 added the property block of each material slot to a renderer
/// (`RendererView::slot_blocks`). Version 17 added texture slot kind 5, a texture the world
/// holds as null (main's null-slots census). Version 18 added the renderers of each camera render
/// and culling record: `renderer_sets` and `record_sets` of the snapshot. Version 19 added
/// `skinned_not_drawn`, the count of skinned renderers the sets leave out. Version 20 added work kind 23,
/// a mesh draw of a batch of instances. Version 21 moved `work` to the front of the body.
/// Version 23 added each renderer's rendering-layer mask.
/// Version 24 tagged renderer geometry and added the unsupported canvas clip count.
/// Version 25 added the batch renderer layer and renderer-list handles.
/// Version 26 carries the world origin of the sorting canvas with each leaf.
/// Version 27 includes per-vertex normals in canvas geometry.
/// Version 28 adds batch split masks and flags.
/// Version 29 also carries indexed meshes for canvas and sprite renderers, using geometry tag 1
/// for gamma-encoded colours and tag 2 for linear colours. Both carry component, sort origin,
/// tint and indexed geometry.
pub const WIRE_VERSION: u32 = 29;
/// Most bytes the body of a snapshot holds.
pub const MAX_SNAPSHOT_BYTES: u32 = 1 << 31;

const MARKER: [u8; 4] = *b"DGSN";
const LENGTH_AT: usize = 8;
const HEADER_BYTES: usize = 12;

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
    out.raw(&WIRE_VERSION.to_le_bytes());
    out.raw(&[0; 4]);
    snapshot.write(&mut out)?;
    let mut bytes = out.into_bytes();
    let length = bytes
        .len()
        .checked_sub(HEADER_BYTES)
        .and_then(|length| u32::try_from(length).ok())
        .filter(|length| *length <= MAX_SNAPSHOT_BYTES)
        .ok_or(WireError::TooLong)?;
    bytes
        .get_mut(LENGTH_AT..HEADER_BYTES)
        .ok_or(WireError::Truncated)?
        .copy_from_slice(&length.to_le_bytes());
    Ok(bytes)
}

/// Decodes a snapshot that [`encode`] wrote.
///
/// # Errors
/// Fails on input that is truncated, has another marker or version, holds a value no encoder
/// writes, has a renderer set that names a renderer the snapshot does not list, or has bytes after
/// the snapshot.
pub fn decode(bytes: &[u8]) -> Result<GraphicsSnapshot, WireError> {
    let mut input = Reader::new(bytes);
    if input.take(MARKER.len())? != MARKER {
        return Err(WireError::BadMarker);
    }
    let version = u32::read(&mut input)?;
    if version != WIRE_VERSION {
        return Err(WireError::UnknownVersion(version));
    }
    let length = u32::read(&mut input)?;
    if length > MAX_SNAPSHOT_BYTES {
        return Err(WireError::TooLong);
    }
    let length = usize::try_from(length).map_err(|_| WireError::TooLong)?;
    match input.remaining().cmp(&length) {
        std::cmp::Ordering::Less => return Err(WireError::Truncated),
        std::cmp::Ordering::Greater => return Err(WireError::TrailingBytes),
        std::cmp::Ordering::Equal => {}
    }
    let snapshot = GraphicsSnapshot::read(&mut input)?;
    if input.remaining() != 0 {
        return Err(WireError::TrailingBytes);
    }
    check_renderer_sets(&snapshot)?;
    Ok(snapshot)
}

/// Refuses a set that names a renderer past the end of the snapshot's list, which a reader would
/// index.
fn check_renderer_sets(snapshot: &GraphicsSnapshot) -> Result<(), WireError> {
    let listed = snapshot.renderers.len();
    let outside = snapshot
        .renderer_sets
        .iter()
        .flatten()
        .find(|&&index| !usize::try_from(index).is_ok_and(|at| at < listed));
    match outside {
        Some(&index) => Err(WireError::RendererOutOfRange(index)),
        None => Ok(()),
    }
}

/// Encodes one record of offscreen work in the encoding the snapshot holds it in, without the
/// header. A host that takes records one by one reads the variants with variable-length parts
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
mod frame;
#[cfg(test)]
mod frame_tests;
