use glam::{Mat4, Quat, Vec3};
use gltf::accessor::{DataType, Dimensions, Iter};
use serde_json::Value;

use super::{GltfError, GltfOptions, GltfSpace, limits::Budget, nodes};

const EXTENSION: &str = "EXT_mesh_gpu_instancing";

pub(super) fn load(
    document: &gltf::Document,
    blob: &[u8],
    worlds: &[Mat4],
    options: GltfOptions,
) -> Result<Vec<Vec<Mat4>>, GltfError> {
    let mut budget = Budget::new("mesh instances", options.limits.max_mesh_instances);
    let mut result = Budget::new("nodes", options.limits.max_nodes).capacity(worlds.len())?;
    let mut accessors = Vec::new();
    for (node, &world) in document.nodes().zip(worlds) {
        let Some(extension) = node.extension_value(EXTENSION) else {
            result.push(Vec::new());
            continue;
        };
        if node.mesh().is_none() {
            return Err(GltfError::invalid("instanced node needs a mesh"));
        }
        // Index once, only for files using the extension. Nodes may share streams.
        if accessors.is_empty() {
            accessors = Budget::new("accessors", options.limits.max_accessors)
                .collect(document.accessors().len(), document.accessors())?;
        }
        let mut streams = Streams::read(extension, &accessors, blob)?;
        budget.charge(streams.count)?;
        let placements = budget.try_collect(
            streams.count,
            (0..streams.count).map(|_| streams.placement(world, options.space)),
        )?;
        result.push(placements);
    }
    Ok(result)
}

#[derive(Default)]
struct Streams<'a> {
    count: usize,
    translation: Option<Vector<'a>>,
    rotation: Option<Rotation<'a>>,
    scale: Option<Vector<'a>>,
}

impl<'a> Streams<'a> {
    fn read(
        extension: &Value,
        accessors: &[gltf::Accessor<'_>],
        blob: &'a [u8],
    ) -> Result<Self, GltfError> {
        let attributes = extension
            .get("attributes")
            .and_then(Value::as_object)
            .filter(|map| !map.is_empty())
            .ok_or_else(|| GltfError::invalid("instance attributes must be a nonempty object"))?;
        let mut streams = Self::default();
        for (semantic, reference) in attributes {
            let accessor = reference
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .and_then(|index| accessors.get(index))
                .ok_or_else(|| GltfError::invalid("invalid instance accessor reference"))?;
            if streams.count != 0 && streams.count != accessor.count() {
                return Err(GltfError::invalid("instance attribute counts differ"));
            }
            // buffers::validate already checked every accessor's nonzero count and range.
            streams.count = accessor.count();
            match semantic.as_str() {
                "TRANSLATION" => streams.translation = Some(Vector::read(accessor, blob)?),
                "SCALE" => streams.scale = Some(Vector::read(accessor, blob)?),
                "ROTATION" => streams.rotation = Some(Rotation::read(accessor, blob)?),
                name if name.starts_with('_') => continue,
                _ => return Err(GltfError::invalid("unknown instance attribute")),
            }
        }
        Ok(streams)
    }

    fn placement(&mut self, world: Mat4, space: GltfSpace) -> Result<Mat4, GltfError> {
        let translation = self
            .translation
            .as_mut()
            .map_or(Ok(Vec3::ZERO), Vector::read_next)?;
        let scale = self
            .scale
            .as_mut()
            .map_or(Ok(Vec3::ONE), Vector::read_next)?;
        let rotation = self
            .rotation
            .as_mut()
            .map_or(Ok(Quat::IDENTITY), Rotation::read_next)?;
        let local = Mat4::from_scale_rotation_translation(scale, rotation, translation);
        let placement = world * nodes::transform(local, space);
        if !placement.is_finite() {
            return Err(GltfError::invalid("instance world transform is nonfinite"));
        }
        Ok(placement)
    }
}

// Use the same sparse-aware accessors as mesh geometry, advancing once per placement.
struct Vector<'a>(Iter<'a, [f32; 3]>);

impl<'a> Vector<'a> {
    fn read(accessor: &gltf::Accessor<'_>, blob: &'a [u8]) -> Result<Self, GltfError> {
        if accessor.dimensions() != Dimensions::Vec3
            || accessor.data_type() != DataType::F32
            || accessor.normalized()
        {
            return Err(GltfError::invalid(
                "translation and scale must be float VEC3",
            ));
        }
        Iter::new(accessor.clone(), |_| Some(blob))
            .map(Self)
            .ok_or_else(short_stream)
    }

    fn read_next(&mut self) -> Result<Vec3, GltfError> {
        let value = Vec3::from_array(self.0.next().ok_or_else(short_stream)?);
        if !value.is_finite() {
            return Err(GltfError::invalid("instance vector is nonfinite"));
        }
        Ok(value)
    }
}

enum Rotation<'a> {
    Float(Iter<'a, [f32; 4]>),
    I8(Iter<'a, [i8; 4]>),
    I16(Iter<'a, [i16; 4]>),
}

impl<'a> Rotation<'a> {
    fn read(accessor: &gltf::Accessor<'_>, blob: &'a [u8]) -> Result<Self, GltfError> {
        let invalid = || GltfError::invalid("rotation must be float or normalized signed VEC4");
        if accessor.dimensions() != Dimensions::Vec4 {
            return Err(invalid());
        }
        match (accessor.data_type(), accessor.normalized()) {
            (DataType::F32, false) => Iter::new(accessor.clone(), |_| Some(blob)).map(Self::Float),
            (DataType::I8, true) => Iter::new(accessor.clone(), |_| Some(blob)).map(Self::I8),
            (DataType::I16, true) => Iter::new(accessor.clone(), |_| Some(blob)).map(Self::I16),
            _ => return Err(invalid()),
        }
        .ok_or_else(short_stream)
    }

    fn read_next(&mut self) -> Result<Quat, GltfError> {
        // Rounding four signed lanes to nearest can change length by one quantization step.
        let (lanes, tolerance): ([f32; 4], f32) = match self {
            Self::Float(iter) => (iter.next().ok_or_else(short_stream)?, 1e-4),
            Self::I8(iter) => (
                iter.next()
                    .ok_or_else(short_stream)?
                    .map(|v| f32::from(v.max(-127)) / 127.0),
                1.0 / 127.0,
            ),
            Self::I16(iter) => (
                iter.next()
                    .ok_or_else(short_stream)?
                    .map(|v| f32::from(v.max(-32_767)) / 32_767.0),
                1.0 / 32_767.0,
            ),
        };
        let value = Quat::from_array(lanes);
        if !value.is_finite() || (value.length() - 1.0).abs() > tolerance {
            return Err(GltfError::invalid(
                "instance rotation must be a finite unit quaternion",
            ));
        }
        Ok(value.normalize())
    }
}

fn short_stream() -> GltfError {
    GltfError::invalid("instance accessor exceeds input data")
}
