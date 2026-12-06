use glam::{Vec2, Vec3};
use gltf::mesh::{Mode, Primitive, Semantic};
use num_traits::ToPrimitive;

use crate::{SceneMesh, SceneMeshLod, SceneVertex};

use super::{GltfError, GltfMesh, GltfPrimitive, GltfSpace, limits::GeometryBudget};

pub(super) fn load(
    mesh: &gltf::Mesh<'_>,
    blob: &[u8],
    space: GltfSpace,
    budget: &mut GeometryBudget,
) -> Result<GltfMesh, GltfError> {
    let primitives = mesh
        .primitives()
        .map(|primitive| load_primitive(&primitive, blob, space, budget))
        .collect::<Result<_, _>>()?;
    Ok(GltfMesh {
        name: mesh.name().map(str::to_owned),
        primitives,
    })
}

struct Streams {
    positions: Vec<Vec3>,
    normals: Option<Vec<Vec3>>,
    uv0: Option<Vec<[f32; 2]>>,
    uv1: Option<Vec<[f32; 2]>>,
    colors: Option<Vec<[f32; 4]>>,
    tangents: Option<Vec<[f32; 4]>>,
    indices: Vec<u32>,
}

fn load_primitive(
    primitive: &Primitive<'_>,
    blob: &[u8],
    space: GltfSpace,
    budget: &mut GeometryBudget,
) -> Result<GltfPrimitive, GltfError> {
    if primitive.mode() != Mode::Triangles {
        return Err(GltfError::unsupported("non-triangle primitive mode"));
    }
    if primitive.morph_targets().len() != 0 {
        return Err(GltfError::unsupported("morph targets"));
    }
    let mut data = read_streams(primitive, blob, budget)?;
    data.generate_flat_normals(budget)?;
    if data.tangents.is_none()
        && let Some(normal) = primitive.material().normal_texture()
    {
        let transform =
            super::materials::raw_transform(normal.extension_value("KHR_texture_transform"))?;
        let uv_set = transform
            .and_then(|t| t.tex_coord)
            .unwrap_or(normal.tex_coord());
        data.generate_tangents(uv_set, |uv| transform.map_or(uv, |t| t.transform_uv(uv)))?;
    }
    data.into_primitive(primitive.material().index(), space)
}

fn read_streams(
    primitive: &Primitive<'_>,
    blob: &[u8],
    budget: &mut GeometryBudget,
) -> Result<Streams, GltfError> {
    let count = validate_streams(primitive)?;
    budget.vertices.charge(count)?;
    budget
        .indices
        .charge(primitive.indices().map_or(count, |a| a.count()))?;
    let reader = primitive.reader(|_| Some(blob));
    let positions = reader
        .read_positions()
        .ok_or(GltfError::Missing("POSITION"))?
        .map(Vec3::from_array)
        .collect::<Vec<_>>();
    let indices = read_indices(primitive, blob, positions.len())?;
    let data = Streams {
        positions,
        indices,
        normals: reader
            .read_normals()
            .map(|n| n.map(Vec3::from_array).collect()),
        uv0: reader.read_tex_coords(0).map(|uv| uv.into_f32().collect()),
        uv1: reader.read_tex_coords(1).map(|uv| uv.into_f32().collect()),
        colors: reader
            .read_colors(0)
            .map(|color| color.into_rgba_f32().collect()),
        tangents: reader.read_tangents().map(Iterator::collect),
    };
    data.validate_floats()?;
    Ok(data)
}

fn validate_streams(primitive: &Primitive<'_>) -> Result<usize, GltfError> {
    use gltf::accessor::{DataType, Dimensions};
    let position = primitive
        .get(&Semantic::Positions)
        .ok_or(GltfError::Missing("POSITION"))?;
    for (semantic, accessor) in primitive.attributes() {
        let stride = accessor
            .view()
            .and_then(|v| v.stride())
            .unwrap_or(accessor.size());
        if accessor.offset() % 4 != 0 || stride % 4 != 0 {
            return Err(GltfError::invalid("invalid vertex alignment or stride"));
        }
        let ty = accessor.data_type();
        let dims = accessor.dimensions();
        let float = ty == DataType::F32 && !accessor.normalized();
        let normalized = matches!(ty, DataType::U8 | DataType::U16) && accessor.normalized();
        let valid = match semantic {
            Semantic::Positions | Semantic::Normals => dims == Dimensions::Vec3 && float,
            Semantic::Tangents => dims == Dimensions::Vec4 && float,
            Semantic::TexCoords(_) => dims == Dimensions::Vec2 && (float || normalized),
            Semantic::Colors(_) => {
                matches!(dims, Dimensions::Vec3 | Dimensions::Vec4) && (float || normalized)
            }
            _ => return Err(GltfError::unsupported("skin vertex attributes")),
        };
        if !valid || accessor.count() != position.count() {
            return Err(GltfError::Invalid(format!("invalid {semantic:?} accessor")));
        }
    }
    Ok(position.count())
}

fn read_indices(
    primitive: &Primitive<'_>,
    blob: &[u8],
    vertex_count: usize,
) -> Result<Vec<u32>, GltfError> {
    use gltf::accessor::{DataType, Dimensions};
    let reader = primitive.reader(|_| Some(blob));
    let indices = match primitive.indices() {
        Some(accessor) => {
            if accessor.dimensions() != Dimensions::Scalar
                || accessor.normalized()
                || !matches!(
                    accessor.data_type(),
                    DataType::U8 | DataType::U16 | DataType::U32
                )
            {
                return Err(GltfError::invalid("invalid index accessor"));
            }
            if accessor.view().and_then(|v| v.stride()).is_some() {
                return Err(GltfError::invalid("index view must be tightly packed"));
            }
            let reserved = match accessor.data_type() {
                DataType::U8 => u32::from(u8::MAX),
                DataType::U16 => u32::from(u16::MAX),
                _ => u32::MAX,
            };
            let indices = reader
                .read_indices()
                .ok_or(GltfError::Missing("indices"))?
                .into_u32();
            let mut result = Vec::with_capacity(accessor.count());
            for index in indices {
                if index == reserved {
                    return Err(GltfError::invalid("reserved index value"));
                }
                result.push(index);
            }
            result
        }
        None => (0..u32::try_from(vertex_count)
            .map_err(|_| GltfError::invalid("too many vertices"))?)
            .collect(),
    };
    if indices.is_empty()
        || indices.len() % 3 != 0
        || indices.iter().any(|&index| index as usize >= vertex_count)
    {
        return Err(GltfError::invalid(
            "indices do not describe a valid triangle list",
        ));
    }
    Ok(indices)
}

impl Streams {
    fn validate_floats(&self) -> Result<(), GltfError> {
        if self
            .positions
            .iter()
            .chain(self.normals.iter().flatten())
            .any(|v| !v.is_finite())
            || self
                .uv0
                .iter()
                .chain(&self.uv1)
                .flatten()
                .flatten()
                .any(|v| !v.is_finite())
            || self
                .colors
                .iter()
                .flatten()
                .flatten()
                .any(|v| !v.is_finite())
            || self.tangents.iter().flatten().any(|[x, y, z, w]| {
                !x.is_finite()
                    || !y.is_finite()
                    || !z.is_finite()
                    || w.abs().to_bits() != 1.0_f32.to_bits()
            })
        {
            return Err(GltfError::invalid(
                "nonfinite vertex data or invalid tangent sign",
            ));
        }
        Ok(())
    }

    fn generate_flat_normals(&mut self, budget: &mut GeometryBudget) -> Result<(), GltfError> {
        if self.normals.is_some() {
            return Ok(());
        }
        let original = self.positions.len();
        let corners = self.indices.len();
        budget.vertices.charge(corners.saturating_sub(original))?;
        budget.vertices.release(original.saturating_sub(corners));
        self.positions = reindex(&self.positions, &self.indices);
        self.uv0 = self.uv0.as_ref().map(|v| reindex(v, &self.indices));
        self.uv1 = self.uv1.as_ref().map(|v| reindex(v, &self.indices));
        self.colors = self.colors.as_ref().map(|v| reindex(v, &self.indices));
        self.tangents = None;
        self.indices = (0..u32::try_from(self.positions.len())
            .map_err(|_| GltfError::invalid("too many triangle corners"))?)
            .collect();
        self.normals = Some(
            self.positions
                .chunks_exact(3)
                .flat_map(|p| [(p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero(); 3])
                .collect(),
        );
        Ok(())
    }

    fn generate_tangents(
        &mut self,
        uv_set: u32,
        transform: impl Fn(Vec2) -> Vec2,
    ) -> Result<(), GltfError> {
        let uv = match uv_set {
            0 => &self.uv0,
            1 => &self.uv1,
            _ => {
                return Err(GltfError::unsupported(
                    "normal texture uses a UV set above TEXCOORD_1",
                ));
            }
        }
        .as_ref()
        .ok_or(GltfError::Missing("normal texture coordinates"))?;
        let mut basis = vec![[Vec3::ZERO; 2]; self.positions.len()];
        for tri in self.indices.chunks_exact(3) {
            let corners = [tri[0], tri[1], tri[2]].map(|i| i as usize);
            let [origin, second, third] = corners.map(|i| self.positions[i]);
            let [uv_origin, uv_second, uv_third] =
                corners.map(|i| transform(Vec2::from_array(uv[i])));
            let duv1 = uv_second - uv_origin;
            let duv2 = uv_third - uv_origin;
            let det = duv1.perp_dot(duv2);
            if det == 0.0 {
                continue;
            }
            let edge1 = second - origin;
            let edge2 = third - origin;
            let tangent = (edge1 * duv2.y - edge2 * duv1.y) / det;
            let bitangent = (edge2 * duv1.x - edge1 * duv2.x) / det;
            for corner in corners {
                basis[corner][0] += tangent;
                basis[corner][1] += bitangent;
            }
        }
        let normals = self
            .normals
            .as_ref()
            .expect("normals prepared before tangents");
        self.tangents = Some(
            normals
                .iter()
                .zip(basis)
                .map(|(&normal, [t, b])| {
                    let n = normal.try_normalize().unwrap_or(Vec3::Z);
                    // UV-degenerate triangles have no directional derivative.
                    let t = (t - n * n.dot(t))
                        .try_normalize()
                        .unwrap_or_else(|| n.any_orthonormal_vector());
                    let sign = if n.cross(t).dot(b) < 0.0 { -1.0 } else { 1.0 };
                    t.extend(sign).to_array()
                })
                .collect(),
        );
        Ok(())
    }

    fn into_primitive(
        self,
        material: Option<usize>,
        space: GltfSpace,
    ) -> Result<GltfPrimitive, GltfError> {
        let normals = self
            .normals
            .expect("normals prepared before scene conversion");
        let positions = self
            .positions
            .into_iter()
            .map(|v| space.position(v).to_array())
            .collect::<Box<_>>();
        let position_scale = if space == GltfSpace::Authored {
            1000.0
        } else {
            1.0
        };
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let mut vertices = Vec::with_capacity(positions.len());
        for (index, (&position, normal)) in positions.iter().zip(normals).enumerate() {
            let point = Vec3::from_array(position);
            min = min.min(point);
            max = max.max(point);
            let tangent = self
                .tangents
                .as_ref()
                .map(|ts| {
                    let [x, y, z, w] = ts[index];
                    quantize(
                        space.direction(Vec3::new(x, y, z)).extend(w).to_array(),
                        1_000_000.0,
                    )
                })
                .transpose()?;
            vertices.push(SceneVertex {
                position_millimeters: quantize(position, position_scale)?,
                normal_micro: quantize(space.direction(normal).to_array(), 1_000_000.0)?,
                tangent_micro: tangent,
                texcoord_micro: quantize(
                    self.uv0.as_ref().map_or([0.0; 2], |uv| uv[index]),
                    1_000_000.0,
                )?,
            });
        }
        let lod = SceneMeshLod::new(0, vertices, self.indices, None)?;
        Ok(GltfPrimitive {
            mesh: SceneMesh::new(vec![lod])?,
            positions,
            material,
            uv1: self.uv1.map(Vec::into_boxed_slice),
            colors: self.colors.map(Vec::into_boxed_slice),
            bounds: (min.to_array(), max.to_array()),
        })
    }
}

fn reindex<T: Copy>(values: &[T], indices: &[u32]) -> Vec<T> {
    indices.iter().map(|&i| values[i as usize]).collect()
}

fn quantize<const N: usize>(values: [f32; N], scale: f64) -> Result<[i64; N], GltfError> {
    let mut result = [0; N];
    for (dst, src) in result.iter_mut().zip(values) {
        *dst = (f64::from(src) * scale)
            .round()
            .to_i64()
            .ok_or_else(|| GltfError::invalid("vertex value exceeds scene precision range"))?;
    }
    Ok(result)
}
