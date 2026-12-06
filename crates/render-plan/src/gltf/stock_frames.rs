use glam::{DVec2, DVec3, Vec3};
use num_traits::ToPrimitive;

use crate::{SceneMesh, SceneMeshLod, SceneVertex};

use super::{
    GltfError, GltfPrimitive, GltfTextureTransform,
    geometry::{extend_stream, quantize},
    limits::Budget,
    stock::Mapping,
    tangents,
};

#[derive(Clone, Copy)]
pub(super) enum FramePlan {
    Preserve,
    Transform(TangentTransform),
    Regenerate,
}

impl FramePlan {
    pub(super) fn new(
        primitive: &GltfPrimitive,
        has_normal: bool,
        mapping: Mapping,
    ) -> Result<Self, GltfError> {
        if !primitive.authored_tangents {
            return Ok(
                if has_normal && primitive.generated_mapping != Some(mapping) {
                    Self::Regenerate
                } else {
                    Self::Preserve
                },
            );
        }
        let t = mapping.transform;
        let turns = t.rotation / std::f32::consts::FRAC_PI_2;
        let quarter_turn =
            turns.abs() < 16_777_216.0 && (turns - turns.round()).abs() <= f32::EPSILON;
        let [u, v] = t.scale;
        if mapping.set != primitive.tangent_uv
            || !quarter_turn
            || u.abs().to_bits() != v.abs().to_bits()
        {
            return Ok(Self::Regenerate);
        }
        if t.rotation != 0.0 || u <= 0.0 || v <= 0.0 {
            let transform = TangentTransform::from_uv(t).ok_or_else(|| {
                GltfError::invalid("UV mapping has no inverse for authored tangents")
            })?;
            return Ok(Self::Transform(transform));
        }
        Ok(Self::Preserve)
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
        let normals = vertices.collect(
            lod.vertices().len(),
            lod.vertices().iter().map(|v| {
                Vec3::from_array(
                    v.normal_micro
                        .map(|n| n.to_f32().expect("normal lane fits f32")),
                )
            }),
        )?;
        let positions = vertices.collect(
            primitive.positions.len(),
            primitive.positions.iter().copied().map(Vec3::from_array),
        )?;
        let mut index_budget = Budget::new("indices", primitive.index_limit);
        index_budget.charge(lod.indices().len())?;
        let mut indices =
            index_budget.collect(lod.indices().len(), lod.indices().iter().copied())?;
        let frames = tangents::generate(
            &positions,
            &normals,
            uv,
            &mut indices,
            mapping.transform.linear().as_dmat2(),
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
            vertex.tangent_micro = Some(quantize(frame, 1_000_000.0)?);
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
    u: DVec2,
    sign: f64,
}

impl TangentTransform {
    fn from_uv(transform: GltfTextureTransform) -> Option<Self> {
        let linear = transform.linear().as_dmat2();
        let det = linear.determinant();
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        // The first column of the inverse UV transform gives the new +U
        // derivative in the original basis. Its length disappears on normalization.
        Some(Self {
            u: DVec2::new(linear.y_axis.y, -linear.x_axis.y) * det.signum(),
            sign: det.signum(),
        })
    }

    pub(super) fn apply(self, vertex: &SceneVertex) -> Option<[i64; 4]> {
        let [x, y, z, handedness] = vertex
            .tangent_micro?
            .map(|n| n.to_f64().expect("scene lanes fit f64"));
        let normal = DVec3::from_array(
            vertex
                .normal_micro
                .map(|n| n.to_f64().expect("scene lanes fit f64")),
        )
        .try_normalize()?;
        let tangent = DVec3::new(x, y, z);
        let tangent = (tangent - normal * normal.dot(tangent)).try_normalize()?;
        let bitangent = normal.cross(tangent) * handedness.signum();
        let transformed = (self.u.x * tangent + self.u.y * bitangent).try_normalize()?;
        Some(
            transformed
                .extend(self.sign * handedness.signum())
                .to_array()
                .map(|v| {
                    (v * 1_000_000.0)
                        .round()
                        .to_i64()
                        .expect("unit vector fits scene precision")
                }),
        )
    }
}
