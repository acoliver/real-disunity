//! The resident scene meshes a game's passes draw: the vertex and index buffers the stock
//! renderer uploaded for the scene, lent by scene mesh handle.
use super::lent::{FrameInputError, Lent};
use crate::draw::{LentLevel, LentMesh};
use std::ops::Range;
use std::sync::Arc;
use worldrunner_render_plan::{MaterialHandle, MeshHandle, SkinPoseHandle};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{Import, ImportedIndices, ImportedVertexInput};

/// Why a lent scene mesh cannot be bound.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameSceneMeshError {
    #[error("scene mesh {handle} is not in the resident table of {resident}")]
    Unknown { handle: u32, resident: usize },
    #[error("scene mesh {mesh} has {levels} levels, not {level}")]
    UnknownLevel {
        mesh: u32,
        level: usize,
        levels: usize,
    },
    #[error("indices {range:?} are outside the {count} of level {level} of scene mesh {mesh}")]
    IndexRange {
        mesh: u32,
        level: usize,
        range: Range<u32>,
        count: u32,
    },
}

/// The part of a level's indices that one material draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneMeshSlot {
    pub material: MaterialHandle,
    pub indices: Range<u32>,
}

/// The resident scene meshes of the frame in flight, indexed by scene mesh handle. One snapshot
/// is shared until the table changes. Levels may use stock static, stock skinned, or packed
/// declared vertex layouts. Each has resident vertex and index buffers and no placement; a game
/// supplies its own transforms.
#[derive(Clone, Debug)]
pub struct FrameSceneMeshes(
    Arc<[LentMesh]>,
    Option<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
    Arc<[crate::skinning::PoseRange]>,
);

impl FrameSceneMeshes {
    pub(crate) fn new(
        meshes: Arc<[LentMesh]>,
        palette: Option<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
        ranges: Arc<[crate::skinning::PoseRange]>,
    ) -> Self {
        Self(meshes, palette, ranges)
    }

    /// Imports the resident scene's read-only skin storage buffer. Each entry is three
    /// consecutive `vec4<f32>` rows of a mesh-local affine transform (pose times inverse
    /// bind, in metres). Returns `None` for a scene without poses.
    pub fn import_skin_palette(&self, semantic: EngineSemantic) -> Option<Import> {
        Some(Import::buffer(semantic, self.1.as_ref()?.resource()))
    }

    /// First joint entry of the pose's current palette. Multiply by three to index the
    /// buffer as `vec4<f32>` rows rather than joints. Returns `None` for an unknown pose.
    pub fn skin_pose_start(&self, pose: SkinPoseHandle) -> Option<u32> {
        Some(self.2.get(pose.raw() as usize)?.current)
    }

    /// Meshes in the resident table.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn mesh(&self, mesh: MeshHandle) -> Result<&LentMesh, FrameSceneMeshError> {
        usize::try_from(mesh.raw())
            .ok()
            .and_then(|index| self.0.get(index))
            .ok_or(FrameSceneMeshError::Unknown {
                handle: mesh.raw(),
                resident: self.0.len(),
            })
    }

    fn level(&self, mesh: MeshHandle, level: usize) -> Result<&LentLevel, FrameSceneMeshError> {
        let lent = self.mesh(mesh)?;
        lent.levels
            .get(level)
            .ok_or(FrameSceneMeshError::UnknownLevel {
                mesh: mesh.raw(),
                level,
                levels: lent.levels.len(),
            })
    }

    /// Levels of detail of `mesh`.
    ///
    /// # Errors
    /// [`FrameSceneMeshError::Unknown`] for a handle beyond the resident table.
    pub fn levels(&self, mesh: MeshHandle) -> Result<usize, FrameSceneMeshError> {
        Ok(self.mesh(mesh)?.levels.len())
    }

    /// Indices of level `level` of `mesh`.
    ///
    /// # Errors
    /// [`FrameSceneMeshError::Unknown`] and [`FrameSceneMeshError::UnknownLevel`].
    pub fn index_count(&self, mesh: MeshHandle, level: usize) -> Result<u32, FrameSceneMeshError> {
        Ok(self.level(mesh, level)?.index_count)
    }

    /// The materials the scene authored for the indices of a level, as a partition of them in
    /// order. Empty when the level draws with the material of its placement.
    ///
    /// # Errors
    /// [`FrameSceneMeshError::Unknown`] and [`FrameSceneMeshError::UnknownLevel`].
    pub fn material_slots(
        &self,
        mesh: MeshHandle,
        level: usize,
    ) -> Result<Vec<SceneMeshSlot>, FrameSceneMeshError> {
        Ok(self
            .level(mesh, level)?
            .slots
            .iter()
            .map(|(material, indices)| SceneMeshSlot {
                material: *material,
                indices: indices.clone(),
            })
            .collect())
    }

    /// Vertex input for the level's stock static, stock skinned, or packed declared layout.
    /// Other levels share the backing buffer; [`Self::indices`] gives the base vertex.
    ///
    /// # Errors
    /// [`FrameSceneMeshError::Unknown`] and [`FrameSceneMeshError::UnknownLevel`].
    pub fn vertex_input(
        &self,
        mesh: MeshHandle,
        level: usize,
    ) -> Result<ImportedVertexInput, FrameSceneMeshError> {
        let lent = self.level(mesh, level)?;
        if let Some(declared) = &lent.declared {
            return Ok(ImportedVertexInput {
                buffer: lent.vertices.clone(),
                stride: u64::from(declared.format.stride),
                step: wgpu::VertexStepMode::Vertex,
                attributes: declared_vertex_attributes(&declared.format),
            });
        }
        if lent.skinned {
            return Ok(ImportedVertexInput {
                buffer: lent.vertices.clone(),
                stride: crate::skinning::SKINNED_VERTEX_BYTES as u64,
                step: wgpu::VertexStepMode::Vertex,
                attributes: crate::skinning::skinned_vertex_attributes().to_vec(),
            });
        }
        Ok(ImportedVertexInput {
            buffer: lent.vertices.clone(),
            stride: crate::geometry::VERTEX_STRIDE,
            step: wgpu::VertexStepMode::Vertex,
            attributes: crate::geometry::vertex_attributes().to_vec(),
        })
    }

    /// The level's declared unpack parameters, when it uses a packed format.
    ///
    /// # Errors
    /// [`FrameSceneMeshError::Unknown`] and [`FrameSceneMeshError::UnknownLevel`].
    pub fn declared_unpack(
        &self,
        mesh: MeshHandle,
        level: usize,
    ) -> Result<Option<[f32; 4]>, FrameSceneMeshError> {
        Ok(self.level(mesh, level)?.declared.as_ref().map(|d| d.unpack))
    }

    /// The indices `range` of a level, as `u32`, offset into the shared index buffer the level is
    /// in and with the base vertex of its vertices. The whole level is `0..index_count`.
    ///
    /// # Errors
    /// [`FrameSceneMeshError::Unknown`], [`FrameSceneMeshError::UnknownLevel`] and
    /// [`FrameSceneMeshError::IndexRange`] for a range that is not within the level.
    pub fn indices(
        &self,
        mesh: MeshHandle,
        level: usize,
        range: Range<u32>,
    ) -> Result<ImportedIndices, FrameSceneMeshError> {
        let lent = self.level(mesh, level)?;
        if range.start > range.end || range.end > lent.index_count {
            return Err(FrameSceneMeshError::IndexRange {
                mesh: mesh.raw(),
                level,
                range,
                count: lent.index_count,
            });
        }
        Ok(ImportedIndices {
            buffer: lent.indices.clone(),
            format: wgpu::IndexFormat::Uint32,
            first: lent.first_index + range.start,
            count: range.end - range.start,
            base_vertex: lent.base_vertex,
        })
    }

    /// Whether `other` lends the same meshes, palette buffer and pose offsets.
    /// A palette content update in the same buffer does not invalidate bindings.
    pub fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            && self.1.as_deref() == other.1.as_deref()
            && Arc::ptr_eq(&self.2, &other.2)
    }
}

fn declared_vertex_attributes(
    format: &worldrunner_render_plan::DeclaredVertexFormat,
) -> Vec<wgpu::VertexAttribute> {
    format
        .attributes
        .iter()
        .map(|attribute| wgpu::VertexAttribute {
            format: crate::object::declared_layout::vertex_format(attribute.format),
            offset: u64::from(attribute.offset),
            shader_location: attribute.location,
        })
        .collect()
}

/// Where a game reads the resident scene meshes of the frame in flight.
#[derive(Clone, Debug, Default)]
pub struct FrameSceneMeshesHandle(Lent<FrameSceneMeshes>);

impl FrameSceneMeshesHandle {
    /// # Errors
    /// [`FrameInputError::OutsideFrame`] outside a frame and [`FrameInputError::NotPrepared`]
    /// before the route has published them.
    pub fn current(&self) -> Result<FrameSceneMeshes, FrameInputError> {
        self.0.current()
    }

    pub(crate) fn publish(&self, meshes: impl FnOnce() -> FrameSceneMeshes) {
        self.0.publish_with(meshes);
    }

    pub(crate) fn empty(&self) {
        self.0.empty();
    }
}

impl From<FrameSceneMeshError> for worldrunner_render_post::FrameError {
    fn from(error: FrameSceneMeshError) -> Self {
        Self::FeaturePreparation {
            feature: "frame scene meshes",
            reason: error.to_string(),
        }
    }
}
