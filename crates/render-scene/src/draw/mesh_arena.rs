//! Pooled vertex and index storage for the scene's mesh levels.
//!
//! A pass that draws many levels would set two buffers per level, and wgpu validates and tracks
//! every one of them. The levels of one upload are packed back to back into chunks instead: one
//! pool of chunks for each vertex format and one for indices. A level is a [`Span`], the chunk
//! and the first vertex or index it holds there, and a draw reads it through `first_index` and
//! `base_vertex` over the chunk's whole buffer. Draws of levels in one chunk set the vertex and
//! index buffers once.
//!
//! * **Pools.** Vertices of different formats cannot share a buffer, because `base_vertex`
//!   counts whole vertices of one stride. A level's card complement repacks the level before it
//!   and is stored in the pool of that level's format. Every index is a `u32`, so one index
//!   pool serves every level and a chunk has one index format.
//! * **Chunks.** An upload packs each level's complement, then its vertices, then its indices,
//!   level by level, so a chunk holds consecutive levels, and splits to a new chunk when the next
//!   level would pass the arena's chunk size, which is [`MAX_CHUNK_BYTES`] or the device's buffer
//!   limit when that is smaller. The last chunk of a pool is exactly as large as what it holds,
//!   so a scene's chunks add up to the bytes its levels packed to, which the budget admission
//!   already counts. A level larger than a chunk gets a chunk of its own.
//! * **Lifetime and holes.** A chunk is reference counted by the spans that read it and is
//!   counted under [`ResourceClass::Mesh`] until the last of them drops. A replaced mesh uploads
//!   into new chunks, and its old spans are held until the work submitted before the replacement
//!   has completed and the scene collects them. The bytes it leaves in a chunk other meshes still
//!   share stay allocated and are never written again, so a recorded but unsubmitted pass cannot
//!   see them change. The chunk is released when the last level it holds is collected. The holes of a
//!   scene are bounded by the bytes of its first upload and appends, since a replacement chunk
//!   is released once the next replacement of its mesh is collected.
//! * **Appends.** Each append and replacement packs its own chunks, so a single mesh uploaded
//!   alone fills a chunk of its own, as it filled buffers of its own before.

use std::sync::Arc;

use wgpu::{Buffer, BufferDescriptor, BufferUsages, Device, IndexFormat};
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};
use worldrunner_render_gpu::configuration::AllocationScope;

use super::DrawError;
use super::prepared::{DeclaredLevel, PreparedMesh};
use crate::object::layout::GeometryLayout;
use crate::object::prepared::declared::DeclaredSelector;

/// The format of every index in every chunk.
pub(super) const INDEX_FORMAT: IndexFormat = IndexFormat::Uint32;

/// Bytes of one index.
const INDEX_BYTES: u64 = 4;

/// The most a chunk fills before the next level starts another.
pub(super) const MAX_CHUNK_BYTES: u64 = 64 << 20;

/// One buffer that a pool packed levels into, counted as mesh memory while any span reads it.
#[derive(Debug)]
pub(super) struct Chunk(Tracked<Buffer>);

/// Where a level's vertices or indices are: a chunk, and the first vertex or index it holds.
#[derive(Clone, Debug)]
pub(super) struct Span {
    chunk: Arc<Chunk>,
    first: u32,
}

impl Span {
    /// The buffer of the chunk, which a draw sets whole.
    pub(super) fn buffer(&self) -> &Buffer {
        &self.chunk.0
    }

    /// The vertex or index the level starts at in the chunk.
    pub(super) fn first(&self) -> u32 {
        self.first
    }

    /// The vertex offset a draw adds to the level's indices.
    pub(super) fn base_vertex(&self) -> i32 {
        i32::try_from(self.first).expect("a chunk holds fewer vertices than a draw can offset")
    }
}

/// One mesh level held as spans of the pooled buffers a draw needs.
#[derive(Clone, Debug)]
pub(super) struct MeshLod {
    /// The vertex format of `vertices`.
    pub layout: GeometryLayout,
    /// The scene's declared format of `vertices`, for a level the game packed; no engine
    /// program draws such a level.
    pub declared: Option<DeclaredDraw>,
    /// The level before this one repacked as the complement of an authored card mask, in the
    /// vertex format of that level.
    pub transition: Option<Span>,
    pub vertices: Span,
    pub indices: Span,
    pub index_count: u32,
    /// Whether the level's card, if it has one, keeps every fragment of the level.
    pub card_whole: bool,
}

/// One mesh chain, uploaded level by level. Its chunks are counted while it is resident.
#[derive(Debug)]
pub(super) struct GpuMesh {
    pub lods: Vec<MeshLod>,
}

/// A group of chunks whose contents `base_vertex` and `first_index` address alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pool {
    Vertices(GeometryLayout),
    /// Vertices a game packed in a declared format, one pool per format.
    Declared(DeclaredLevel),
    Indices,
}

impl Pool {
    const ALL: [Self; 3] = [
        Self::Vertices(GeometryLayout::Static),
        Self::Vertices(GeometryLayout::Skinned),
        Self::Indices,
    ];

    /// Bytes of the vertex or index a span counts in.
    fn unit(self) -> u64 {
        match self {
            Self::Vertices(layout) => layout.vertex_stride(),
            Self::Declared(format) => u64::from(format.stride),
            Self::Indices => INDEX_BYTES,
        }
    }

    fn usage(self) -> BufferUsages {
        match self {
            Self::Vertices(_) | Self::Declared(_) => BufferUsages::VERTEX,
            Self::Indices => BufferUsages::INDEX,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Vertices(GeometryLayout::Static) => "mesh arena vertices",
            Self::Vertices(GeometryLayout::Skinned) => "mesh arena skinned vertices",
            Self::Declared(_) => "mesh arena declared vertices",
            Self::Indices => "mesh arena indices",
        }
    }
}

/// Bytes a pool packs for one level, and the pool that holds them.
struct Request<'a> {
    pool: Pool,
    bytes: &'a [u8],
}

/// Where a pool puts each request, by chunk and byte offset, and how large each chunk is.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    places: Vec<(usize, u64)>,
    chunk_bytes: Vec<u64>,
}

/// Packs `sizes` back to back, starting a chunk when the next one would pass `limit`.
fn plan(sizes: &[u64], limit: u64) -> Plan {
    let mut places = Vec::with_capacity(sizes.len());
    let mut chunk_bytes: Vec<u64> = Vec::new();
    for &size in sizes {
        let chunk = chunk_bytes.len().saturating_sub(1);
        match chunk_bytes.last_mut() {
            Some(used) if size == 0 || *used == 0 || *used + size <= limit => {
                places.push((chunk, *used));
                *used += size;
            }
            _ => {
                places.push((chunk_bytes.len(), 0));
                chunk_bytes.push(size);
            }
        }
    }
    Plan {
        places,
        chunk_bytes,
    }
}

/// The packer of a scene's mesh levels into chunks.
#[derive(Clone, Copy, Debug)]
pub(super) struct MeshArena {
    /// The bytes a chunk may fill before the next level starts another.
    chunk_bytes: u64,
}

impl MeshArena {
    /// An arena whose chunks fill to `chunk_bytes`, which the largest buffer of the device it
    /// uploads to bounds.
    pub(super) fn new(chunk_bytes: u64) -> Self {
        Self { chunk_bytes }
    }

    /// Uploads already packed mesh levels without processing source geometry.
    pub(super) fn upload(
        self,
        device: &Device,
        census: &MemoryCensus,
        meshes: &[PreparedMesh],
        unpack: impl Fn(usize, usize) -> Option<u32>,
    ) -> Result<Vec<GpuMesh>, DrawError> {
        let requests = requests(meshes);
        let mut spans = self.pool_spans(device, census, &requests)?.into_iter();
        let mut next = || spans.next().expect("a span for every request");
        meshes
            .iter()
            .enumerate()
            .map(|(index, mesh)| {
                let lods = mesh
                    .lods
                    .iter()
                    .enumerate()
                    .map(|(level, lod)| {
                        let declared = lod
                            .declared
                            .map(|format| declared_draw(index, format.id, unpack(index, level)))
                            .transpose()?;
                        Ok(MeshLod {
                            layout: lod.layout,
                            declared,
                            transition: lod.transition.as_ref().map(|_| next()),
                            vertices: next(),
                            indices: next(),
                            index_count: lod.index_count,
                            card_whole: lod.card_whole,
                        })
                    })
                    .collect::<Result<_, DrawError>>()?;
                Ok(GpuMesh { lods })
            })
            .collect()
    }

    /// Packs each pool's requests into chunks and returns one span for each request, in order.
    fn pool_spans(
        self,
        device: &Device,
        census: &MemoryCensus,
        requests: &[Request<'_>],
    ) -> Result<Vec<Span>, DrawError> {
        let mut spans: Vec<Option<Span>> = vec![None; requests.len()];
        for pool in pools(requests) {
            let members: Vec<usize> = (0..requests.len())
                .filter(|&index| requests[index].pool == pool)
                .collect();
            let unit = pool.unit();
            for &member in &members {
                let bytes = requests[member].bytes.len() as u64;
                assert_eq!(bytes % unit, 0, "a level packs whole {pool:?} units");
            }
            let sizes: Vec<u64> = members
                .iter()
                .map(|&member| requests[member].bytes.len() as u64)
                .collect();
            let packed = plan(&sizes, self.chunk_bytes);
            let chunks: Vec<Arc<Chunk>> = packed
                .chunk_bytes
                .iter()
                .enumerate()
                .map(|(chunk, &bytes)| {
                    let items = members
                        .iter()
                        .zip(&packed.places)
                        .filter(|(_, place)| place.0 == chunk)
                        .map(|(&member, place)| (place.1, requests[member].bytes));
                    build_chunk(device, census, pool, bytes, items).map(Arc::new)
                })
                .collect::<Result<_, _>>()?;
            for (&member, &(chunk, offset)) in members.iter().zip(&packed.places) {
                let first =
                    u32::try_from(offset / unit).expect("a chunk holds fewer than 2^32 units");
                spans[member] = Some(Span {
                    chunk: chunks[chunk].clone(),
                    first,
                });
            }
        }
        Ok(spans
            .into_iter()
            .map(|span| span.expect("every request belongs to a pool"))
            .collect())
    }
}

/// How a level the game packed is drawn: its declared format, the program choice and faces it is
/// drawn with, and the offset of its unpack slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DeclaredDraw {
    pub format: u16,
    pub selector: DeclaredSelector,
    pub unpack_offset: u32,
}

fn declared_draw(
    mesh: usize,
    format: u16,
    unpack_offset: Option<u32>,
) -> Result<DeclaredDraw, DrawError> {
    let unpack_offset = unpack_offset.ok_or(DrawError::NeedsRebuild {
        item: "mesh",
        index: mesh,
        reason: "its declared levels need an unpack slot the upload did not make",
    })?;
    Ok(DeclaredDraw {
        format,
        selector: DeclaredSelector::default(),
        unpack_offset,
    })
}

/// The engine pools, then each declared format's pool in the order its first level arrives.
fn pools(requests: &[Request<'_>]) -> Vec<Pool> {
    let mut pools = Pool::ALL.to_vec();
    for request in requests {
        if matches!(request.pool, Pool::Declared(_)) && !pools.contains(&request.pool) {
            pools.push(request.pool);
        }
    }
    pools
}

/// The bytes of every level in the order the levels' buffers were made: for each level its
/// complement, then its vertices, then its indices.
fn requests(meshes: &[PreparedMesh]) -> Vec<Request<'_>> {
    let mut requests = Vec::new();
    for mesh in meshes {
        for (level, lod) in mesh.lods.iter().enumerate() {
            if let Some(bytes) = &lod.transition {
                // The complement draws the level before, in that level's vertex format.
                let preceding = mesh.lods[level - 1].layout;
                requests.push(Request {
                    pool: Pool::Vertices(preceding),
                    bytes,
                });
            }
            requests.push(Request {
                pool: lod
                    .declared
                    .map_or(Pool::Vertices(lod.layout), Pool::Declared),
                bytes: &lod.vertices,
            });
            requests.push(Request {
                pool: Pool::Indices,
                bytes: &lod.indices,
            });
        }
    }
    requests
}

/// Makes one chunk of `bytes` bytes and writes each item at its offset.
///
/// A device that cannot make the buffer, almost always for lack of memory, hands back an invalid
/// buffer with no mapped range. The error scope and the mapping failure are reported as
/// [`DrawError::DeviceAllocation`], which names the pool and the size.
fn build_chunk<'a>(
    device: &Device,
    census: &MemoryCensus,
    pool: Pool,
    bytes: u64,
    items: impl Iterator<Item = (u64, &'a [u8])>,
) -> Result<Chunk, DrawError> {
    let scope = AllocationScope::new(device);
    let filled = create_filled(device, census, pool, bytes, items);
    let scoped = scope.finish();
    let reason = match (scoped, filled) {
        (Err(error), _) => error.to_string(),
        (Ok(()), Err(reason)) => reason,
        (Ok(()), Ok(buffer)) => return Ok(Chunk(buffer)),
    };
    Err(DrawError::DeviceAllocation {
        label: pool.label(),
        bytes,
        reason,
    })
}

/// Creates a buffer mapped at creation and copies each item into it, counted under the pool's
/// label. The error is the mapping failure of a buffer the device did not create, or a refusal
/// of the census.
fn create_filled<'a>(
    device: &Device,
    census: &MemoryCensus,
    pool: Pool,
    bytes: u64,
    items: impl Iterator<Item = (u64, &'a [u8])>,
) -> Result<Tracked<Buffer>, String> {
    let buffer = census
        .create_buffer(
            device,
            pool.label(),
            ResourceClass::Mesh,
            &BufferDescriptor {
                label: Some(pool.label()),
                size: bytes,
                usage: pool.usage() | BufferUsages::COPY_DST,
                mapped_at_creation: bytes > 0,
            },
        )
        .map_err(|refusal| refusal.describe())?;
    if bytes > 0 {
        {
            let mut view = buffer
                .get_mapped_range_mut(..)
                .map_err(|error| error.to_string())?;
            for (offset, contents) in items {
                let start = usize::try_from(offset).expect("an offset in a mapped chunk");
                view.slice(start..start + contents.len())
                    .copy_from_slice(contents);
            }
        }
        buffer.unmap();
    }
    Ok(buffer)
}

#[cfg(test)]
mod tests;
