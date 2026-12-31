mod attributes;
mod indices;
mod morph;
mod poses;
pub(super) mod position_predicate;

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;
use gltf::mesh::{Primitive, Semantic};
use num_traits::ToPrimitive;

use crate::{SceneMesh, SceneMeshLod, SceneVertex};

use super::{
    GltfError, GltfMaterial, GltfMesh, GltfOptions, GltfPrimitive, GltfSpace, GltfTextureBinding,
    Mapping,
    limits::{Budget, GeometryBudget},
    select_uv, tangents,
};

pub(super) struct MaterialTable<'a> {
    pub(super) materials: &'a [GltfMaterial],
    pub(super) fallback: Option<&'a GltfMaterial>,
    pub(super) variant_count: usize,
}

pub(super) fn load_meshes(
    document: &gltf::Document,
    blob: &[u8],
    table: &MaterialTable<'_>,
    options: GltfOptions,
    nodes: &mut [super::GltfNode],
) -> Result<Vec<GltfMesh>, GltfError> {
    let quantization = document
        .as_json()
        .extensions_required
        .iter()
        .any(|name| name == super::extensions::QUANTIZATION);
    let input = attributes::Input { blob, quantization };
    let mut budget = GeometryBudget::new(options.limits);
    let poses = poses::resolve(document, nodes, options.limits)?;
    Budget::new("meshes", options.limits.max_meshes).try_collect(
        poses.len(),
        poses
            .iter()
            .enumerate()
            .map(|(index, pose)| load(index, pose, input, &mut budget, table, options)),
    )
}

fn load(
    index: usize,
    pose: &poses::Pose<'_>,
    input: attributes::Input<'_>,
    budget: &mut GeometryBudget,
    table: &MaterialTable<'_>,
    options: GltfOptions,
) -> Result<GltfMesh, GltfError> {
    let mesh = &pose.mesh;
    budget.primitives.charge(mesh.primitives().len())?;
    let allocation = budget.primitives;
    let primitives = allocation.try_collect(
        mesh.primitives().len(),
        mesh.primitives()
            .map(|primitive| load_primitive(&primitive, input, budget, table, options, pose)),
    )?;
    Ok(GltfMesh {
        // Keep names on source slots only. A large name must not be cloned per pose.
        name: mesh
            .name()
            .filter(|_| index == mesh.index())
            .map(str::to_owned),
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
    input: attributes::Input<'_>,
    budget: &mut GeometryBudget,
    table: &MaterialTable<'_>,
    options: GltfOptions,
    pose: &poses::Pose<'_>,
) -> Result<GltfPrimitive, GltfError> {
    let mesh = pose.mesh.index();
    let material = primitive
        .material()
        .index()
        .map_or(table.fallback, |index| table.materials.get(index))
        .ok_or_else(|| GltfError::invalid("missing primitive material"))?;
    let mappings = super::variants::mappings(
        primitive.extension_value(super::variants::EXT),
        table.variant_count,
        table.materials.len(),
        &mut budget.variant_bindings,
    )?;
    let extra_uvs = material_uvs(primitive, material, table.materials, &mappings)?;
    let mut data = read_streams(primitive, input, budget, extra_uvs)?;
    if primitive.morph_targets().len() > 0 {
        data.validate_authored_frames(options.space, mesh, primitive.index())?;
        morph::apply(&mut data, primitive, input, pose.weights, budget)?;
    }
    data.pack_positions(options.space, &budget.vertices)?;
    data.validate_authored_frames(options.space, mesh, primitive.index())?;
    let rounding = rounding_losses(options.space, &data);
    data.generate_flat_normals(budget, mesh, primitive.index())?;
    let authored_tangents = data.tangents.is_some();
    let normal = material.tangent_binding(material.active_normal());
    let tangent_uv = material
        .tangent_binding(material.normal)
        .map_or(0, |binding| binding.tex_coord);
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
        mappings,
    )
}

fn rounding_losses(space: GltfSpace, data: &Streams) -> RoundingLosses {
    let mut losses = RoundingLosses::default();
    for triangle in data.indices.as_chunks::<3>().0 {
        let before = triangle.map(|i| space.direction(data.positions[i as usize]));
        let after = triangle.map(|i| data.packed_positions[i as usize]);
        match position_predicate::classify(before, after) {
            position_predicate::Change::None => {}
            position_predicate::Change::Collapsed => losses.collapsed += 1,
            position_predicate::Change::Reversed => losses.reversed += 1,
        }
    }
    losses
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

fn material_uvs(
    primitive: &Primitive<'_>,
    base: &GltfMaterial,
    materials: &[GltfMaterial],
    mappings: &[(usize, usize)],
) -> Result<BTreeSet<u32>, GltfError> {
    let mut extra_uvs = BTreeSet::new();
    validate_material_uvs(primitive, base, &mut extra_uvs)?;
    // Every retained set expands with flat normals and tangent splits. Bound
    // the multiplier even if many attributes alias a single accessor.
    let base_sets = extra_uvs.len();
    for &(_, index) in mappings {
        validate_material_uvs(primitive, &materials[index], &mut extra_uvs)?;
        super::limits::check_limit(
            "additional variant UV sets",
            extra_uvs.len() - base_sets,
            16,
        )?;
    }
    Ok(extra_uvs)
}

fn validate_material_uvs(
    primitive: &Primitive<'_>,
    material: &GltfMaterial,
    extra_uvs: &mut BTreeSet<u32>,
) -> Result<(), GltfError> {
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
    Ok(())
}

fn read_streams(
    primitive: &Primitive<'_>,
    input: attributes::Input<'_>,
    budget: &mut GeometryBudget,
    extra_uvs: BTreeSet<u32>,
) -> Result<Streams, GltfError> {
    let position = validate_streams(primitive, input.quantization)?;
    let count = position.count();
    budget.vertices.charge(count)?;
    let index_count = indices::charge(primitive, count, &mut budget.indices)?;
    let vertices = &budget.vertices;
    let positions = attributes::vectors(position, input.blob, vertices)?;
    if positions.iter().any(|v| !v.is_finite()) {
        return Err(GltfError::invalid("nonfinite vertex data"));
    }
    let indices = indices::read(primitive, input.blob, count, index_count, &budget.indices)?;
    let read_uv = |set| {
        primitive
            .get(&Semantic::TexCoords(set))
            .map(|accessor| attributes::uvs(accessor, input.blob, vertices))
            .transpose()
    };
    let mut extra = BTreeMap::new();
    for set in extra_uvs {
        let coords = read_uv(set)?.ok_or(GltfError::Missing("material UVs"))?;
        extra.insert(set, coords);
    }
    let normals = primitive
        .get(&Semantic::Normals)
        .map(|accessor| attributes::vectors(accessor, input.blob, vertices))
        .transpose()?;
    let tangents = normals
        .as_ref()
        .and_then(|_| primitive.get(&Semantic::Tangents))
        .map(|accessor| attributes::tangents(accessor, input.blob, vertices))
        .transpose()?;
    let data = Streams {
        positions,
        packed_positions: Vec::new(),
        indices,
        normals,
        uv0: read_uv(0)?,
        uv1: read_uv(1)?,
        extra_uvs: extra,
        colors: primitive
            .reader(|_| Some(input.blob))
            .read_colors(0)
            .map(|color| vertices.collect(count, color.into_rgba_f32()))
            .transpose()?,
        tangents,
        generated_frames: None,
    };
    data.validate_floats()?;
    Ok(data)
}

fn validate_streams<'a>(
    primitive: &Primitive<'a>,
    quantization: bool,
) -> Result<gltf::Accessor<'a>, GltfError> {
    let position = primitive
        .get(&Semantic::Positions)
        .ok_or(GltfError::Missing("POSITION"))?;
    let count = position.count();
    for (semantic, accessor) in primitive.attributes() {
        attributes::validate_layout(&accessor)?;
        if accessor.count() != count || !attributes::valid(&semantic, &accessor, quantization) {
            return Err(GltfError::Invalid(format!("invalid {semantic:?} accessor")));
        }
    }
    Ok(position)
}

impl Streams {
    fn pack_positions(&mut self, space: GltfSpace, vertices: &Budget) -> Result<(), GltfError> {
        self.packed_positions = vertices.try_collect(
            self.positions.len(),
            self.positions.iter().map(|&v| packed_position(space, v)),
        )?;
        Ok(())
    }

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
            let normal = position_predicate::source_cross(*points)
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
        self.indices = indices::generated(corners, &budget.indices)?;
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
        let frames = tangents::generate(
            tangents::Inputs {
                positions: &self.positions,
                normals: tangents::Normals::Raw(normals),
                uv,
                transform: normal.transform.unwrap_or_default(),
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
        variant_mappings: Vec<(usize, usize)>,
    ) -> Result<GltfPrimitive, GltfError> {
        let space = info.options.space;
        let normals = self.normals.ok_or(GltfError::Missing("normals"))?;
        let positions = budget
            .collect(
                self.positions.len(),
                self.positions.iter().map(|&v| space.position(v).to_array()),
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
            authored_positions: (space == GltfSpace::EngineScene)
                .then(|| self.positions.into_boxed_slice()),
            material: info.material,
            variant_mappings,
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
    values: [impl Into<f64>; N],
    scale: f64,
) -> Result<[i64; N], GltfError> {
    let mut result = [0; N];
    for (dst, src) in result.iter_mut().zip(values) {
        *dst = (src.into() * scale)
            .round()
            .to_i64()
            .ok_or_else(|| GltfError::invalid("vertex value exceeds scene precision range"))?;
    }
    Ok(result)
}
