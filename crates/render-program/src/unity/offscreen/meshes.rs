//! Meshes: every vertex channel and the indices of a mesh live in one buffer of the runtime, and a
//! draw binds a byte range of it for each channel.

use rustc_hash::FxHashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::error::ProgramError;
use crate::ids::MeshId;
use crate::offscreen::mesh_hold::Record;
use crate::resources::BufferHandle;
use crate::runtime::ProgramRuntime;

use super::error::OffscreenError;
use super::frame::{ChannelFormat, Mesh, MeshIndices, SubMesh};
use super::mesh_upload::PendingWrite;

/// Where one channel's bytes are in the mesh's buffer.
pub(super) struct ChannelInfo {
    pub(super) source: i8,
    pub(super) format: ChannelFormat,
    pub(super) range: Range<u64>,
}

#[derive(Clone)]
pub(super) struct IndexInfo {
    pub(super) range: Range<u64>,
    pub(super) format: wgpu::IndexFormat,
}

/// The channel a player's vertex tables number 0, which holds the positions.
const POSITION_CHANNEL: i8 = 0;

pub(super) struct MeshInfo {
    pub(super) buffer: BufferHandle,
    pub(super) vertex_count: u32,
    /// The positions as x, y, z triples, kept on the CPU for the probe of a camera render.
    pub(super) positions: Option<Vec<f32>>,
    /// The indices on the CPU, for the same probe; `None` for a mesh read in vertex order.
    pub(super) cpu_indices: Option<Vec<u32>>,
    /// The bytes of the mesh's buffer, which it holds in the budget.
    pub(super) bytes: u64,
    pub(super) channels: Vec<ChannelInfo>,
    pub(super) index: Option<IndexInfo>,
    pub(super) sub_meshes: Vec<SubMesh>,
    pub(super) record: Record,
    pub(super) newest: u64,
    pub(super) pending: Option<Arc<[u8]>>,
}

impl MeshInfo {
    pub(super) fn channel(&self, source: i8) -> Option<&ChannelInfo> {
        self.channels
            .iter()
            .find(|channel| channel.source == source)
    }
}

struct MeshContent {
    bytes: Vec<u8>,
    channels: Vec<ChannelInfo>,
    positions: Option<Vec<f32>>,
    cpu_indices: Option<Vec<u32>>,
    index: Option<IndexInfo>,
}

#[derive(Default)]
pub(super) struct MeshTable {
    meshes: FxHashMap<MeshId, MeshInfo>,
    retired: Vec<BufferHandle>,
}

impl MeshTable {
    pub(super) fn get(&self, id: MeshId) -> Result<&MeshInfo, OffscreenError> {
        self.meshes.get(&id).ok_or(OffscreenError::UnknownMesh(id))
    }

    /// Gives back the storage of mesh `id` and returns its bytes.
    pub(super) fn release(&mut self, runtime: &mut ProgramRuntime, id: MeshId) -> Option<u64> {
        let old = self.meshes.remove(&id)?;
        self.retired.push(old.buffer);
        self.retired
            .retain(|buffer| matches!(runtime.release_buffer(*buffer), Err(ProgramError::Busy(_))));
        Some(old.bytes)
    }

    /// Uploads a mesh, replacing the one of that id.
    pub(super) fn set(
        &mut self,
        runtime: &mut ProgramRuntime,
        id: MeshId,
        mesh: &Mesh,
    ) -> Result<(), OffscreenError> {
        let bad = |reason: String| OffscreenError::BadMesh { mesh: id, reason };
        check(mesh).map_err(bad)?;
        let content = mesh_content(mesh);
        let byte_len = content.bytes.len();
        let retained = self.meshes.get(&id).filter(|old| {
            same_layout(
                old,
                mesh,
                &content.channels,
                content.index.as_ref(),
                content.bytes.len(),
            )
        });
        let (buffer, record, newest, pending) = if let Some(old) = retained {
            (
                old.buffer,
                old.record.clone(),
                old.newest + 1,
                Some(padded(content.bytes)),
            )
        } else {
            (
                runtime.create_buffer("offscreen mesh", &content.bytes)?,
                Record::default(),
                0,
                None,
            )
        };
        let info = MeshInfo {
            buffer,
            vertex_count: mesh.vertex_count,
            positions: content.positions,
            cpu_indices: content.cpu_indices,
            bytes: (byte_len as u64).next_multiple_of(4),
            channels: content.channels,
            index: content.index,
            sub_meshes: mesh.sub_meshes.clone(),
            record,
            newest,
            pending,
        };
        if let Some(old) = self.meshes.insert(id, info)
            && old.buffer != buffer
        {
            self.retired.push(old.buffer);
        }
        self.retired
            .retain(|buffer| matches!(runtime.release_buffer(*buffer), Err(ProgramError::Busy(_))));
        Ok(())
    }
    pub(super) fn pending_writes(&mut self) -> Vec<(BufferHandle, PendingWrite)> {
        let mut pending = Vec::new();
        for info in self.meshes.values_mut() {
            if info.record.needs_write(info.newest) {
                if let Some(bytes) = &info.pending {
                    pending.push((
                        info.buffer,
                        PendingWrite {
                            bytes: Arc::clone(bytes),
                            hold: info.record.hold(info.newest),
                        },
                    ));
                }
            } else {
                info.pending = None;
            }
        }
        pending
    }
}

fn mesh_content(mesh: &Mesh) -> MeshContent {
    let mut bytes = Vec::new();
    let channels: Vec<_> = mesh
        .channels
        .iter()
        .map(|channel| {
            let start = place(&mut bytes);
            bytes.extend(&channel.bytes);
            ChannelInfo {
                source: channel.source,
                format: channel.format,
                range: start..bytes.len() as u64,
            }
        })
        .collect();
    let positions = mesh
        .channels
        .iter()
        .find(|channel| channel.source == POSITION_CHANNEL)
        .filter(|channel| channel.format == ChannelFormat::Float32x3)
        .map(|channel| {
            channel
                .bytes
                .chunks_exact(4)
                .map(|float| f32::from_le_bytes([float[0], float[1], float[2], float[3]]))
                .collect()
        });
    let cpu_indices = match &mesh.indices {
        MeshIndices::None => None,
        MeshIndices::U16(values) => Some(values.iter().map(|index| u32::from(*index)).collect()),
        MeshIndices::U32(values) => Some(values.clone()),
    };
    let index = write_indices(&mut bytes, &mesh.indices);
    MeshContent {
        bytes,
        channels,
        positions,
        cpu_indices,
        index,
    }
}

fn same_layout(
    old: &MeshInfo,
    mesh: &Mesh,
    channels: &[ChannelInfo],
    index: Option<&IndexInfo>,
    size: usize,
) -> bool {
    let same_index = match (old.index.as_ref(), index) {
        (None, None) => true,
        (Some(a), Some(b)) => a.format == b.format && a.range == b.range,
        _ => false,
    };
    old.vertex_count == mesh.vertex_count
        && old.bytes == size.next_multiple_of(4) as u64
        && old.channels.len() == channels.len()
        && old
            .channels
            .iter()
            .zip(channels)
            .all(|(a, b)| a.source == b.source && a.format == b.format && a.range == b.range)
        && same_index
        && old.sub_meshes.len() == mesh.sub_meshes.len()
        && old.sub_meshes.iter().zip(&mesh.sub_meshes).all(|(a, b)| {
            a.first == b.first && a.count == b.count && a.base_vertex == b.base_vertex
        })
}

fn padded(mut bytes: Vec<u8>) -> Arc<[u8]> {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes.into()
}

/// Pads `bytes` to a multiple of four and returns the length, where the next piece starts.
fn place(bytes: &mut Vec<u8>) -> u64 {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes.len() as u64
}

fn write_indices(bytes: &mut Vec<u8>, indices: &MeshIndices) -> Option<IndexInfo> {
    let start = place(bytes);
    let format = match indices {
        MeshIndices::None => return None,
        MeshIndices::U16(values) => {
            bytes.extend(values.iter().flat_map(|index| index.to_le_bytes()));
            wgpu::IndexFormat::Uint16
        }
        MeshIndices::U32(values) => {
            bytes.extend(values.iter().flat_map(|index| index.to_le_bytes()));
            wgpu::IndexFormat::Uint32
        }
    };
    Some(IndexInfo {
        range: start..bytes.len() as u64,
        format,
    })
}

/// Checks the sizes the mesh states against its data.
fn check(mesh: &Mesh) -> Result<(), String> {
    if mesh.vertex_count == 0 {
        return Err("it has no vertices".to_owned());
    }
    for channel in &mesh.channels {
        let needed = u64::from(mesh.vertex_count) * channel.format.stride();
        if channel.bytes.len() as u64 != needed {
            return Err(format!(
                "channel {} has {} bytes, {} vertices of {:?} need {needed}",
                channel.source,
                channel.bytes.len(),
                mesh.vertex_count,
                channel.format
            ));
        }
    }
    let limit = match &mesh.indices {
        MeshIndices::None => mesh.vertex_count as usize,
        MeshIndices::U16(values) => values.len(),
        MeshIndices::U32(values) => values.len(),
    };
    for (index, sub) in mesh.sub_meshes.iter().enumerate() {
        let end = u64::from(sub.first) + u64::from(sub.count);
        if end > limit as u64 {
            return Err(format!(
                "sub-mesh {index} reaches {end}, past the {limit} indices or vertices it reads"
            ));
        }
    }
    Ok(())
}
