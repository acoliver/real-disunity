use glam::{Mat4, Quat, Vec3};
use gltf::accessor::{DataType, Dimensions};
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
        let streams = Streams::read(extension, &accessors, blob)?;
        budget.charge(streams.count)?;
        let placements = budget.try_collect(
            streams.count,
            (0..streams.count).map(|item| streams.placement(item, world, options.space)),
        )?;
        result.push(placements);
    }
    Ok(result)
}

#[derive(Default)]
struct Streams<'a> {
    count: usize,
    translation: Option<Stream<'a>>,
    rotation: Option<Stream<'a>>,
    scale: Option<Stream<'a>>,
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
            // validate_buffers already checked every accessor's nonzero count and range.
            streams.count = accessor.count();
            let slot = match semantic.as_str() {
                "TRANSLATION" => &mut streams.translation,
                "SCALE" => &mut streams.scale,
                "ROTATION" => &mut streams.rotation,
                name if name.starts_with('_') => continue,
                _ => return Err(GltfError::invalid("unknown instance attribute")),
            };
            *slot = Some(Stream::read(accessor, blob, semantic == "ROTATION")?);
        }
        Ok(streams)
    }

    fn placement(&self, item: usize, world: Mat4, space: GltfSpace) -> Result<Mat4, GltfError> {
        let translation = self
            .translation
            .as_ref()
            .map_or(Ok(Vec3::ZERO), |s| s.vector(item))?;
        let scale = self
            .scale
            .as_ref()
            .map_or(Ok(Vec3::ONE), |s| s.vector(item))?;
        let rotation = self
            .rotation
            .as_ref()
            .map_or(Ok(Quat::IDENTITY), |s| s.quaternion(item))?;
        let local = Mat4::from_scale_rotation_translation(scale, rotation, translation);
        let placement = world * nodes::transform(local, space);
        if !placement.is_finite() {
            return Err(GltfError::invalid("instance world transform is nonfinite"));
        }
        Ok(placement)
    }
}

struct Stream<'a> {
    bytes: &'a [u8],
    stride: usize,
    component: DataType,
}

impl<'a> Stream<'a> {
    fn read(
        accessor: &gltf::Accessor<'_>,
        blob: &'a [u8],
        rotation: bool,
    ) -> Result<Self, GltfError> {
        let component = accessor.data_type();
        let float = component == DataType::F32 && !accessor.normalized();
        if rotation {
            let integer =
                matches!(component, DataType::I8 | DataType::I16) && accessor.normalized();
            if accessor.dimensions() != Dimensions::Vec4 || !(float || integer) {
                return Err(GltfError::invalid(
                    "rotation must be float or normalized signed VEC4",
                ));
            }
        } else if accessor.dimensions() != Dimensions::Vec3 || !float {
            return Err(GltfError::invalid(
                "translation and scale must be float VEC3",
            ));
        }
        let view = accessor
            .view()
            .ok_or_else(|| GltfError::invalid("instance accessor needs a view"))?;
        let bytes = blob
            .get(view.offset()..)
            .and_then(|data| data.get(..view.length()))
            .and_then(|data| data.get(accessor.offset()..))
            .ok_or_else(short_stream)?;
        Ok(Self {
            bytes,
            stride: view.stride().unwrap_or(accessor.size()),
            component,
        })
    }

    fn lanes<const N: usize, const WIDTH: usize>(
        &self,
        item: usize,
    ) -> Result<[[u8; WIDTH]; N], GltfError> {
        let offset = item.checked_mul(self.stride).ok_or_else(short_stream)?;
        let bytes = self.bytes.get(offset..).ok_or_else(short_stream)?;
        let (lanes, _) = bytes.as_chunks::<WIDTH>();
        lanes.first_chunk::<N>().copied().ok_or_else(short_stream)
    }

    fn vector(&self, item: usize) -> Result<Vec3, GltfError> {
        let value = Vec3::from_array(self.lanes(item)?.map(f32::from_le_bytes));
        if !value.is_finite() {
            return Err(GltfError::invalid("instance vector is nonfinite"));
        }
        Ok(value)
    }

    fn quaternion(&self, item: usize) -> Result<Quat, GltfError> {
        // Rounding four signed lanes to nearest can change length by one quantization step.
        let (lanes, tolerance): ([f32; 4], f32) = match self.component {
            DataType::F32 => (self.lanes(item)?.map(f32::from_le_bytes), 1e-4),
            DataType::I8 => (
                self.lanes(item)?
                    .map(|v| f32::from(i8::from_le_bytes(v).max(-127)) / 127.0),
                1.0 / 127.0,
            ),
            DataType::I16 => (
                self.lanes(item)?
                    .map(|v| f32::from(i16::from_le_bytes(v).max(-32_767)) / 32_767.0),
                1.0 / 32_767.0,
            ),
            _ => return Err(GltfError::invalid("invalid instance rotation format")),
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
