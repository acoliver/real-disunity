//! Submitted pass draws, terrain page readiness and authored resource payload sizes.
use super::SceneGpu;
use super::mesh_arena::{MeshStreams, mesh_streams};
use std::sync::Arc;

/// Instances count each indexed draw, including material slots and LOD complements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawCount {
    pub calls: u64,
    pub instances: u64,
}

/// Exact selected material pages used to prepare this frame's draw table.
/// Pending includes selected pages not resident for that draw, even if uploaded in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerrainPageStatistics {
    pub requested: usize,
    pub resident: usize,
    pub pending: usize,
}
impl TerrainPageStatistics {
    pub(crate) fn from_residency(pages: impl IntoIterator<Item = bool>) -> Self {
        let mut counts = Self::default();
        for resident in pages {
            counts.requested += 1;
            counts.resident += usize::from(resident);
            counts.pending += usize::from(!resident);
        }
        counts
    }
}

/// Logical payload bytes, excluding driver allocation overhead and staging alignment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResourceStatistics {
    pub resident_bytes: u64,
    /// Uploads since the previous `take_statistics`, including initial residency.
    pub uploaded_bytes: u64,
}

/// `passes` holds the draws each owning pass recorded, including the main camera's
/// object passes. Decals shade receivers inline and issue no draws.
/// Texture bytes cover the authored texture table; mesh bytes cover vertex,
/// index and transition buffers, excluding instances and internal resources. Declared streams
/// that meshes of one upload share count once, and stay resident until the last mesh that reads
/// them is replaced. The memory census can be higher, because a replaced mesh leaves a hole in a
/// chunk other meshes still read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneStatistics {
    pub passes: super::PassDrawStatistics,
    pub effects: super::EffectStatistics,
    pub terrain_pages: TerrainPageStatistics,
    /// None before an owning composition, or without streaming terrain or a static terrain draw.
    pub terrain_geometry: Option<super::TerrainGeometryStatistics>,
    pub textures: ResourceStatistics,
    pub mesh_buffers: ResourceStatistics,
    /// Selected visible volumes after priority selection and the shader's 32-volume cap.
    pub decals_visible: usize,
    pub decals_total: usize,
}

#[derive(Debug)]
pub(super) struct ResourceCounters {
    pub reservations: super::resource_storage::ResidentReservations,
    pub textures: u64,
    pub meshes: u64,
    /// Payload bytes of each texture, so a replacement adjusts the total.
    pub texture_sizes: Vec<u64>,
    /// The streams each mesh reads. Only these lists hold the `Arc`s, so the last one dropped
    /// marks a stream no resident mesh reads.
    pub mesh_streams: Vec<Vec<Arc<u64>>>,
    /// Bytes uploaded by appends and replacements since the previous `take_statistics`.
    pub fresh_textures: u64,
    pub fresh_meshes: u64,
    pub uploaded: bool,
    pub impostors: Vec<bool>,
}
impl ResourceCounters {
    pub fn new(prepared: &super::PreparedScene) -> Self {
        let texture_sizes: Vec<u64> = prepared
            .textures
            .iter()
            .map(|texture| texture.as_prepared().payload_bytes())
            .collect();
        let streams = mesh_streams(&prepared.meshes);
        Self {
            reservations: super::resource_storage::ResidentReservations::new(
                texture_sizes.len(),
                streams.meshes.len(),
            ),
            textures: texture_sizes.iter().sum(),
            meshes: streams.stored,
            texture_sizes,
            mesh_streams: streams.meshes,
            fresh_textures: 0,
            fresh_meshes: 0,
            uploaded: true,
            impostors: prepared
                .scene
                .resources()
                .materials()
                .iter()
                .map(|material| material.impostor().is_some())
                .collect(),
        }
    }
}
impl SceneGpu {
    /// Reads submitted pass draws and prepared decal counts without polling or allocation.
    pub fn statistics(&self) -> SceneStatistics {
        SceneStatistics {
            passes: self.pass_counters.snapshot(),
            effects: self.effect_statistics.load(),
            terrain_geometry: self.pass_counters.geometry.load(),
            textures: resource(
                self.resource_counters.textures,
                self.resource_counters.uploaded,
                self.resource_counters.fresh_textures,
            ),
            mesh_buffers: resource(
                self.resource_counters.meshes,
                self.resource_counters.uploaded,
                self.resource_counters.fresh_meshes,
            ),
            terrain_pages: self
                .terrain
                .as_ref()
                .and_then(super::GpuTerrain::pages)
                .map_or_else(TerrainPageStatistics::default, |pages| {
                    pages.read().statistics.load()
                }),
            decals_visible: self.decal_counts.load()[0],
            decals_total: self.decal_counts.load()[1],
        }
    }

    /// Acknowledges authored resource uploads. Repeated reads never consume draw counts.
    pub fn take_statistics(&mut self) -> SceneStatistics {
        let stats = self.statistics();
        self.resource_counters.uploaded = false;
        self.resource_counters.fresh_textures = 0;
        self.resource_counters.fresh_meshes = 0;
        stats
    }
}
fn resource(bytes: u64, uploaded: bool, fresh: u64) -> ResourceStatistics {
    ResourceStatistics {
        resident_bytes: bytes,
        uploaded_bytes: if uploaded { bytes } else { fresh },
    }
}

impl ResourceCounters {
    pub fn append(&mut self, textures: &[u64], meshes: MeshStreams) {
        self.texture_sizes.extend_from_slice(textures);
        self.mesh_streams.extend(meshes.meshes);
        self.textures += textures.iter().sum::<u64>();
        self.meshes += meshes.stored;
        self.fresh_textures += textures.iter().sum::<u64>();
        self.fresh_meshes += meshes.stored;
    }

    pub fn replace_texture(&mut self, index: usize, bytes: u64) {
        let old = std::mem::replace(&mut self.texture_sizes[index], bytes);
        self.textures = self.textures - old + bytes;
        self.fresh_textures += bytes;
    }

    /// Counts the streams of one batch of replacements, and takes away each old stream that no
    /// mesh reads any more.
    pub fn replace_meshes(&mut self, indices: impl Iterator<Item = usize>, streams: MeshStreams) {
        self.meshes += streams.stored;
        self.fresh_meshes += streams.stored;
        for (index, next) in indices.zip(streams.meshes) {
            let old = std::mem::replace(&mut self.mesh_streams[index], next);
            self.meshes -= old.into_iter().filter_map(Arc::into_inner).sum::<u64>();
        }
    }
}
