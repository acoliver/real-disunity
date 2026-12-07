use std::borrow::Cow;

use glam::Vec3;

use crate::{SceneMesh, SceneMeshLod, SceneVertex};

use super::{
    GltfError, GltfPrimitive, GltfSpace, Mapping, geometry::extend_stream, limits::Budget, tangents,
};

#[derive(Clone, Copy)]
pub(super) enum FramePlan {
    Preserve,
    Transform(TangentTransform),
    Regenerate,
}

impl FramePlan {
    pub(super) fn new(primitive: &GltfPrimitive, has_normal: bool, mapping: Mapping) -> Self {
        if !has_normal {
            return Self::Preserve;
        }
        if !primitive.authored_tangents {
            return if primitive.generated_mapping == Some(mapping) {
                Self::Preserve
            } else {
                Self::Regenerate
            };
        }
        let [u, v] = mapping.transform.scale;
        if mapping.set != primitive.tangent_uv
            || mapping.transform.rotation != 0.0
            || u == 0.0
            || v == 0.0
        {
            return Self::Regenerate;
        }
        if u < 0.0 || v < 0.0 {
            return Self::Transform(TangentTransform {
                flip_u: u < 0.0,
                flip_w: (u < 0.0) != (v < 0.0),
            });
        }
        Self::Preserve
    }
}

pub(super) struct Regenerated {
    frames: tangents::Tangents,
    indices: Vec<u32>,
    vertices: Budget,
}

impl Regenerated {
    pub(super) fn new(
        primitive: &GltfPrimitive,
        uv: &[[f32; 2]],
        mapping: Mapping,
    ) -> Result<Self, GltfError> {
        let [lod] = primitive.mesh.lods() else {
            return Err(GltfError::invalid(
                "glTF tangent regeneration requires a single LOD",
            ));
        };
        let mut vertices = Budget::new("vertices", primitive.vertex_limit);
        vertices.charge(lod.vertices().len())?;
        let (space, positions) = match &primitive.authored_positions {
            Some(positions) => (GltfSpace::EngineScene, Cow::Borrowed(positions.as_ref())),
            None => (
                GltfSpace::Authored,
                Cow::Owned(vertices.collect(
                    primitive.positions.len(),
                    primitive.positions.iter().copied().map(Vec3::from_array),
                )?),
            ),
        };
        let mut index_budget = Budget::new("indices", primitive.index_limit);
        index_budget.charge(lod.indices().len())?;
        let mut indices =
            index_budget.collect(lod.indices().len(), lod.indices().iter().copied())?;
        let frames = tangents::generate(
            tangents::Inputs {
                positions: &positions,
                normals: tangents::Normals::Packed(lod.vertices(), space),
                uv,
                linear: mapping.transform.linear().as_dmat2(),
                scope: primitive.frame_scope(),
                space,
            },
            &mut indices,
            &mut vertices,
            &index_budget,
        )?;
        Ok(Self {
            frames,
            indices,
            vertices,
        })
    }

    pub(super) fn apply(self, mesh: &SceneMesh) -> Result<SceneMesh, GltfError> {
        let [lod] = mesh.lods() else {
            return Err(GltfError::invalid(
                "glTF tangent regeneration requires a single LOD",
            ));
        };
        let mut vertices = self
            .vertices
            .collect(lod.vertices().len(), lod.vertices().iter().copied())?;
        extend_stream(&mut vertices, &self.frames.splits, &self.vertices)?;
        for (vertex, frame) in vertices.iter_mut().zip(self.frames.frames) {
            vertex.tangent_micro = Some(frame);
        }
        Ok(SceneMesh::new(vec![SceneMeshLod::new(
            0,
            vertices,
            self.indices,
            None,
        )?])?)
    }
}

#[derive(Clone, Copy)]
pub(super) struct TangentTransform {
    flip_u: bool,
    flip_w: bool,
}

impl TangentTransform {
    pub(super) fn apply(self, vertex: &SceneVertex) -> Option<[i64; 4]> {
        let [x, y, z, w] = vertex.tangent_micro?;
        let [x, y, z] = if self.flip_u {
            [x.checked_neg()?, y.checked_neg()?, z.checked_neg()?]
        } else {
            [x, y, z]
        };
        Some([x, y, z, if self.flip_w { w.checked_neg()? } else { w }])
    }
}
