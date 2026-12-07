use std::collections::{BTreeMap, BTreeSet};

use glam::{DVec3, Vec3};
use gltf::mesh::{Primitive, Semantic};
use num_traits::ToPrimitive;

use crate::{SceneMesh, SceneMeshLod, SceneVertex};

use super::{
    GltfError, GltfMaterial, GltfMesh, GltfOptions, GltfPrimitive, GltfSpace, GltfTextureBinding,
    GltfTextureTransform, Mapping,
    limits::{Budget, GeometryBudget},
    select_uv, tangents,
};

pub(super) fn load(
    mesh: &gltf::Mesh<'_>,
    blob: &[u8],
    budget: &mut GeometryBudget,
    materials: &[GltfMaterial],
    default_material: Option<&GltfMaterial>,
    options: GltfOptions,
) -> Result<GltfMesh, GltfError> {
    let allocation = budget.primitives;
    let primitives = allocation.try_collect(
        mesh.primitives().len(),
        mesh.primitives().map(|primitive| {
            let material = primitive
                .material()
                .index()
                .map_or(default_material, |index| materials.get(index))
                .ok_or_else(|| GltfError::invalid("missing primitive material"))?;
            load_primitive(&primitive, blob, budget, material, options, mesh.index())
        }),
    )?;
    Ok(GltfMesh {
        name: mesh.name().map(str::to_owned),
        primitives,
    })
}

#[derive(Clone, Copy)]
struct PrimitiveInfo {
    material: Option<usize>,
    options: GltfOptions,
    authored_tangents: bool,
    tangent_uv: u32,
    generated_mapping: Option<Mapping>,
    rounding: RoundingLosses,
    scope: super::FrameScope,
}

/// Triangles whose winding or area changes across the rounding of scene
/// positions to whole millimetres.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RoundingLosses {
    pub collapsed: usize,
    pub reversed: usize,
}

struct Streams {
    positions: Vec<Vec3>,
    packed_positions: Vec<[i64; 3]>,
    normals: Option<Vec<Vec3>>,
    uv0: Option<Vec<[f32; 2]>>,
    uv1: Option<Vec<[f32; 2]>>,
    extra_uvs: BTreeMap<u32, Vec<[f32; 2]>>,
    colors: Option<Vec<[f32; 4]>>,
    tangents: Option<Vec<[f32; 4]>>,
    /// Generated frames arrive from `tangents::generate` already quantized.
    generated_frames: Option<Vec<[i64; 4]>>,
    indices: Vec<u32>,
}

fn load_primitive(
    primitive: &Primitive<'_>,
    blob: &[u8],
    budget: &mut GeometryBudget,
    material: &GltfMaterial,
    options: GltfOptions,
    mesh: usize,
) -> Result<GltfPrimitive, GltfError> {
    let extra_uvs = validate_material_uvs(primitive, material)?;
    let mut data = read_streams(primitive, blob, budget, extra_uvs, options.space)?;
    data.validate_authored_frames(options.space, mesh, primitive.index())?;
    let rounding = rounding_losses(options.space, &data);
    data.generate_flat_normals(budget, mesh, primitive.index())?;
    let authored_tangents = data.tangents.is_some();
    let normal = material.tangent_binding(material.active_normal());
    let tangent_uv = normal.map_or(0, |binding| binding.tex_coord);
    let scope = super::FrameScope {
        mesh,
        primitive: primitive.index(),
    };
    let generated_mapping = if let Some(normal) = normal.filter(|_| !authored_tangents) {
        data.generate_tangents(normal, budget, scope, options.space)?;
        Some(normal.into())
    } else {
        None
    };
    data.into_primitive(
        &PrimitiveInfo {
            material: primitive.material().index(),
            options,
            authored_tangents,
            tangent_uv,
            generated_mapping,
            rounding,
            scope,
        },
        &budget.vertices,
    )
}

fn rounding_losses(space: GltfSpace, data: &Streams) -> RoundingLosses {
    let mut losses = RoundingLosses::default();
    for triangle in data.indices.as_chunks::<3>().0 {
        let [origin, first, second] =
            triangle.map(|i| space.direction(data.positions[i as usize]).as_dvec3());
        let before = (first - origin).cross(second - origin);
        if before == DVec3::ZERO {
            continue;
        }
        let after = packed_cross(triangle.map(|i| data.packed_positions[i as usize]));
        if after == DVec3::ZERO {
            losses.collapsed += 1;
        } else if before.dot(after) < 0.0 {
            losses.reversed += 1;
        }
    }
    losses
}

fn packed_cross([origin, first, second]: [[i64; 3]; 3]) -> DVec3 {
    let edge = |end: [i64; 3]| {
        std::array::from_fn::<_, 3, _>(|i| i128::from(end[i]) - i128::from(origin[i]))
    };
    let (first, second) = (edge(first), edge(second));
    DVec3::from_array(std::array::from_fn(|axis| {
        let (j, k) = ((axis + 1) % 3, (axis + 2) % 3);
        exact_determinant(first[j], second[k], first[k], second[j])
    }))
}

fn exact_determinant(lhs_a: i128, lhs_b: i128, rhs_a: i128, rhs_b: i128) -> f64 {
    // Each edge magnitude is at most u64::MAX. The determinant magnitude
    // is twice the area of a triangle in a square of side u64::MAX, so it
    // also fits u128. Keep the sign separate until after cancellation.
    let lhs = lhs_a.unsigned_abs() * lhs_b.unsigned_abs();
    let rhs = rhs_a.unsigned_abs() * rhs_b.unsigned_abs();
    let lhs_negative = (lhs_a < 0) != (lhs_b < 0);
    let rhs_negative = (rhs_a < 0) != (rhs_b < 0);
    let (magnitude, negative) = if lhs_negative == rhs_negative {
        (lhs.abs_diff(rhs), lhs_negative ^ (lhs < rhs))
    } else {
        (lhs + rhs, lhs_negative)
    };
    let magnitude = magnitude
        .to_f64()
        .expect("packed determinant fits f64 range");
    if negative { -magnitude } else { magnitude }
}

fn packed_position(space: GltfSpace, position: Vec3) -> Result<[i64; 3], GltfError> {
    let [x, y, z] = quantize(position.to_array(), 1000.0)?;
    match space {
        GltfSpace::Authored => Ok([x, y, z]),
        GltfSpace::EngineScene => Ok([
            x,
            z.checked_neg()
                .ok_or_else(|| GltfError::invalid("vertex value exceeds scene precision range"))?,
            y,
        ]),
    }
}

fn validate_material_uvs(
    primitive: &Primitive<'_>,
    material: &GltfMaterial,
) -> Result<BTreeSet<u32>, GltfError> {
    let mut extra_uvs = BTreeSet::new();
    for (slot, binding) in material.bindings() {
        let set = binding.effective_tex_coord();
        if primitive.get(&Semantic::TexCoords(set)).is_none() {
            return Err(GltfError::Invalid(format!(
                "material {:?} slot {slot} references missing TEXCOORD_{set}",
                material.name
            )));
        }
        if set > 1 {
            extra_uvs.insert(set);
        }
    }
    Ok(extra_uvs)
}

fn read_streams(
    primitive: &Primitive<'_>,
    blob: &[u8],
    budget: &mut GeometryBudget,
    extra_uvs: BTreeSet<u32>,
    space: GltfSpace,
) -> Result<Streams, GltfError> {
    let count = validate_streams(primitive)?;
    budget.vertices.charge(count)?;
    budget
        .indices
        .charge(primitive.indices().map_or(count, |a| a.count()))?;
    let reader = primitive.reader(|_| Some(blob));
    let positions = reader
        .read_positions()
        .ok_or(GltfError::Missing("POSITION"))?;
    let vertices = &budget.vertices;
    let positions = vertices.collect(count, positions.map(Vec3::from_array))?;
    if positions.iter().any(|v| !v.is_finite()) {
        return Err(GltfError::invalid("nonfinite vertex data"));
    }
    let indices = read_indices(primitive, blob, count, &budget.indices)?;
    let read_uv = |set| {
        reader
            .read_tex_coords(set)
            .map(|uv| vertices.collect(count, uv.into_f32()))
            .transpose()
    };
    let mut extra = BTreeMap::new();
    for set in extra_uvs {
        let coords = read_uv(set)?.ok_or(GltfError::Missing("material UVs"))?;
        extra.insert(set, coords);
    }
    let normals = reader
        .read_normals()
        .map(|n| vertices.collect(count, n.map(Vec3::from_array)))
        .transpose()?;
    let tangents = if normals.is_some() {
        reader
            .read_tangents()
            .map(|t| vertices.collect(count, t))
            .transpose()?
    } else {
        None
    };
    let packed_positions =
        vertices.try_collect(count, positions.iter().map(|&v| packed_position(space, v)))?;
    let data = Streams {
        positions,
        packed_positions,
        indices,
        normals,
        uv0: read_uv(0)?,
        uv1: read_uv(1)?,
        extra_uvs: extra,
        colors: reader
            .read_colors(0)
            .map(|color| vertices.collect(count, color.into_rgba_f32()))
            .transpose()?,
        tangents,
        generated_frames: None,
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
        if !accessor.offset().is_multiple_of(4) || !stride.is_multiple_of(4) {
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
            _ => unreachable!("unsupported semantics passed document validation"),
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
    budget: &Budget,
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
            let mut result = budget.capacity(accessor.count())?;
            for index in indices {
                if result.len() == accessor.count() {
                    return Err(GltfError::invalid(
                        "index stream exceeds its declared count",
                    ));
                }
                if index == reserved {
                    return Err(GltfError::invalid("reserved index value"));
                }
                result.push(index);
            }
            result
        }
        None => generated_indices(vertex_count, budget)?,
    };
    if indices.is_empty()
        || !indices.len().is_multiple_of(3)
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
            .uv0
            .iter()
            .chain(&self.uv1)
            .chain(self.extra_uvs.values())
            .flatten()
            .flatten()
            .any(|v| !v.is_finite())
            || self
                .colors
                .iter()
                .flatten()
                .flatten()
                .any(|v| !v.is_finite())
        {
            return Err(GltfError::invalid("nonfinite vertex data"));
        }
        Ok(())
    }

    fn validate_authored_frames(
        &self,
        space: GltfSpace,
        mesh: usize,
        primitive: usize,
    ) -> Result<(), GltfError> {
        let error = |vertex, attribute| GltfError::InvalidVertexFrame {
            mesh,
            primitive,
            vertex,
            attribute,
        };
        for (vertex, &normal) in self.normals.iter().flatten().enumerate() {
            let normal = quantized_normal(space, normal).map_err(|_| error(vertex, "NORMAL"))?;
            if normal == [0; 3] {
                return Err(error(vertex, "NORMAL"));
            }
        }
        for (vertex, &tangent) in self.tangents.iter().flatten().enumerate() {
            let err = || error(vertex, "TANGENT");
            if !matches!(tangent[3], -1.0 | 1.0) {
                return Err(err());
            }
            let tangent = quantized_tangent(space, tangent).map_err(|_| err())?;
            if let Some(normals) = &self.normals {
                let normal = quantized_normal(space, *stream_element(normals, vertex)?)?;
                if !SceneVertex::tangent_frame_is_valid(normal, tangent) {
                    return Err(err());
                }
            }
        }
        Ok(())
    }

    fn generate_flat_normals(
        &mut self,
        budget: &mut GeometryBudget,
        mesh: usize,
        primitive: usize,
    ) -> Result<(), GltfError> {
        if self.normals.is_some() {
            return Ok(());
        }
        let original = self.positions.len();
        let corners = self.indices.len();
        budget.vertices.charge(corners.saturating_sub(original))?;
        budget.vertices.release(original.saturating_sub(corners));
        let vertices = &budget.vertices;
        self.positions = reindex(&self.positions, &self.indices, vertices)?;
        self.packed_positions = reindex(&self.packed_positions, &self.indices, vertices)?;
        let mut normals = vertices.capacity(corners)?;
        for (triangle, points) in self.positions.as_chunks::<3>().0.iter().enumerate() {
            let [a, b, c] = points.map(Vec3::as_dvec3);
            let normal =
                (b - a)
                    .cross(c - a)
                    .try_normalize()
                    .ok_or(GltfError::DegenerateTriangle {
                        mesh,
                        primitive,
                        triangle,
                    })?;
            normals.extend([normal.as_vec3(); 3]);
        }
        self.uv0 = self
            .uv0
            .as_ref()
            .map(|v| reindex(v, &self.indices, vertices))
            .transpose()?;
        self.uv1 = self
            .uv1
            .as_ref()
            .map(|v| reindex(v, &self.indices, vertices))
            .transpose()?;
        self.colors = self
            .colors
            .as_ref()
            .map(|v| reindex(v, &self.indices, vertices))
            .transpose()?;
        for uv in self.extra_uvs.values_mut() {
            *uv = reindex(uv, &self.indices, vertices)?;
        }
        self.indices = generated_indices(corners, &budget.indices)?;
        self.normals = Some(normals);
        Ok(())
    }

    fn generate_tangents(
        &mut self,
        normal: GltfTextureBinding,
        budget: &mut GeometryBudget,
        scope: super::FrameScope,
        space: GltfSpace,
    ) -> Result<(), GltfError> {
        let uv = select_uv(
            normal.effective_tex_coord(),
            self.uv0.as_ref(),
            self.uv1.as_ref(),
            &self.extra_uvs,
        )
        .ok_or(GltfError::Missing("material UVs"))?;
        let normals = self.normals.as_mut().ok_or(GltfError::Missing("normals"))?;
        let linear = normal
            .transform
            .map_or(glam::Mat2::IDENTITY, GltfTextureTransform::linear);
        let frames = tangents::generate(
            tangents::Inputs {
                positions: &self.positions,
                normals: tangents::Normals::Raw(normals),
                uv,
                linear: linear.as_dmat2(),
                scope,
                space,
            },
            &mut self.indices,
            &mut budget.vertices,
            &budget.indices,
        )?;
        extend_stream(&mut self.positions, &frames.splits, &budget.vertices)?;
        extend_stream(&mut self.packed_positions, &frames.splits, &budget.vertices)?;
        extend_stream(normals, &frames.splits, &budget.vertices)?;
        for stream in self
            .uv0
            .iter_mut()
            .chain(&mut self.uv1)
            .chain(self.extra_uvs.values_mut())
        {
            extend_stream(stream, &frames.splits, &budget.vertices)?;
        }
        if let Some(colors) = &mut self.colors {
            extend_stream(colors, &frames.splits, &budget.vertices)?;
        }
        self.generated_frames = Some(frames.frames);
        Ok(())
    }

    fn into_primitive(
        self,
        info: &PrimitiveInfo,
        budget: &Budget,
    ) -> Result<GltfPrimitive, GltfError> {
        let space = info.options.space;
        let normals = self.normals.ok_or(GltfError::Missing("normals"))?;
        let positions = budget
            .collect(
                self.positions.len(),
                self.positions
                    .into_iter()
                    .map(|v| space.position(v).to_array()),
            )?
            .into_boxed_slice();
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let mut vertices = budget.capacity(positions.len())?;
        for (index, (&position, normal)) in positions.iter().zip(normals).enumerate() {
            let point = Vec3::from_array(position);
            min = min.min(point);
            max = max.max(point);
            let tangent = match (&self.tangents, &self.generated_frames) {
                (Some(ts), _) => Some(quantized_tangent(space, *stream_element(ts, index)?)?),
                (None, Some(frames)) => Some(*stream_element(frames, index)?),
                (None, None) => None,
            };
            vertices.push(SceneVertex {
                position_millimeters: *stream_element(&self.packed_positions, index)?,
                normal_micro: quantized_normal(space, normal)?,
                tangent_micro: tangent,
                texcoord_micro: quantize(
                    self.uv0
                        .as_ref()
                        .map(|uv| stream_element(uv, index).copied())
                        .transpose()?
                        .unwrap_or([0.0; 2]),
                    1_000_000.0,
                )?,
            });
        }
        let lod = SceneMeshLod::new(0, vertices, self.indices, None)?;
        Ok(GltfPrimitive {
            mesh: SceneMesh::new(vec![lod])?,
            positions,
            material: info.material,
            uv0: self.uv0.map(Vec::into_boxed_slice),
            uv1: self.uv1.map(Vec::into_boxed_slice),
            extra_uvs: self
                .extra_uvs
                .into_iter()
                .map(|(set, uv)| (set, uv.into_boxed_slice()))
                .collect(),
            colors: self.colors.map(Vec::into_boxed_slice),
            bounds: (min.to_array(), max.to_array()),
            authored_tangents: info.authored_tangents,
            vertex_limit: info.options.limits.max_vertices,
            index_limit: info.options.limits.max_indices,
            tangent_uv: info.tangent_uv,
            generated_mapping: info.generated_mapping,
            rounding: info.rounding,
            scope: info.scope,
        })
    }
}

pub(super) fn quantized_normal(space: GltfSpace, normal: Vec3) -> Result<[i64; 3], GltfError> {
    quantize(space.direction(normal).to_array(), 1_000_000.0)
}

fn quantized_tangent(space: GltfSpace, [x, y, z, w]: [f32; 4]) -> Result<[i64; 4], GltfError> {
    quantize(
        space.direction(Vec3::new(x, y, z)).extend(w).to_array(),
        1_000_000.0,
    )
}

fn generated_indices(count: usize, budget: &Budget) -> Result<Vec<u32>, GltfError> {
    budget.collect(count, 0..u32::try_from(count).map_err(|_| budget.error())?)
}

fn stream_element<T>(values: &[T], index: usize) -> Result<&T, GltfError> {
    values
        .get(index)
        .ok_or_else(|| GltfError::invalid("vertex index exceeds its stream"))
}

fn reindex<T: Copy>(values: &[T], indices: &[u32], budget: &Budget) -> Result<Vec<T>, GltfError> {
    budget.try_collect(
        indices.len(),
        indices
            .iter()
            .map(|&i| stream_element(values, i as usize).copied()),
    )
}

pub(super) fn extend_stream<T: Copy>(
    values: &mut Vec<T>,
    source_indices: &[usize],
    budget: &Budget,
) -> Result<(), GltfError> {
    budget.reserve(values, source_indices.len())?;
    for &index in source_indices {
        values.push(*stream_element(values, index)?);
    }
    Ok(())
}

pub(super) fn quantize<const N: usize>(
    values: [f32; N],
    scale: f64,
) -> Result<[i64; N], GltfError> {
    let mut result = [0; N];
    for (dst, src) in result.iter_mut().zip(values) {
        *dst = (f64::from(src) * scale)
            .round()
            .to_i64()
            .ok_or_else(|| GltfError::invalid("vertex value exceeds scene precision range"))?;
    }
    Ok(result)
}
