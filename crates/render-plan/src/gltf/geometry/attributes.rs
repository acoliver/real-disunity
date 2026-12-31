use glam::Vec3;
use gltf::{
    Accessor,
    accessor::{DataType, Dimensions, Iter},
    mesh::Semantic,
};

use super::{Budget, GltfError};

#[derive(Clone, Copy)]
pub(super) struct Input<'a> {
    pub(super) blob: &'a [u8],
    pub(super) quantization: bool,
}

pub(super) fn validate_layout(accessor: &Accessor<'_>) -> Result<(), GltfError> {
    // A zero base has no vertex stride. Sparse replacements are packed separately.
    if let Some(view) = accessor.view() {
        let stride = view.stride().unwrap_or(accessor.size());
        if !accessor.offset().is_multiple_of(4) || !stride.is_multiple_of(4) {
            return Err(GltfError::invalid("invalid vertex alignment or stride"));
        }
    }
    Ok(())
}

pub(super) fn valid(semantic: &Semantic, accessor: &Accessor<'_>, quantization: bool) -> bool {
    let ty = accessor.data_type();
    let dims = accessor.dimensions();
    let normalized = accessor.normalized();
    let float = ty == DataType::F32 && !normalized;
    let signed = matches!(ty, DataType::I8 | DataType::I16);
    let unsigned = matches!(ty, DataType::U8 | DataType::U16);
    let core_uv_or_color = float || (unsigned && normalized);
    let integer = quantization && (signed || unsigned);
    let direction = float || (quantization && signed && normalized);
    match semantic {
        Semantic::Positions => dims == Dimensions::Vec3 && (float || integer),
        Semantic::Normals => dims == Dimensions::Vec3 && direction,
        Semantic::Tangents => dims == Dimensions::Vec4 && direction,
        Semantic::TexCoords(_) => dims == Dimensions::Vec2 && (core_uv_or_color || integer),
        Semantic::Colors(_) => {
            matches!(dims, Dimensions::Vec3 | Dimensions::Vec4) && core_uv_or_color
        }
        _ => false,
    }
}

fn collect<T: Into<f32>, const N: usize, V: From<[f32; N]>>(
    values: Option<impl Iterator<Item = [T; N]>>,
    count: usize,
    divisor: Option<f32>,
    budget: &Budget,
) -> Result<Vec<V>, GltfError> {
    let missing = || GltfError::invalid("incomplete vertex accessor");
    let decode = |lane: T| {
        let value = lane.into();
        // Signed minima and the next value both represent -1. Unsigned lanes
        // never reach the lower bound. Raw values must bypass the clamp.
        divisor.map_or(value, |max| (value / max).max(-1.0))
    };
    let rows = values
        .ok_or_else(missing)?
        .map(|row| V::from(row.map(decode)));
    let data = budget.collect(count, rows)?;
    if data.len() != count {
        return Err(missing());
    }
    Ok(data)
}

// Iter needs a concrete array width. Dispatch once per validated accessor and
// convert only after sparse substitution, directly into the final allocation.
macro_rules! reader {
    ($name:ident, $width:literal, $output:ty) => {
        pub(super) fn $name(
            accessor: Accessor<'_>,
            blob: &[u8],
            budget: &Budget,
        ) -> Result<Vec<$output>, GltfError> {
            let count = accessor.count();
            let normalized = accessor.normalized();
            let buffer = |_: gltf::Buffer<'_>| Some(blob);
            match accessor.data_type() {
                DataType::F32 => collect(
                    Iter::<[f32; $width]>::new(accessor, buffer),
                    count,
                    None,
                    budget,
                ),
                DataType::I8 => collect(
                    Iter::<[i8; $width]>::new(accessor, buffer),
                    count,
                    normalized.then_some(127.0),
                    budget,
                ),
                DataType::U8 => collect(
                    Iter::<[u8; $width]>::new(accessor, buffer),
                    count,
                    normalized.then_some(255.0),
                    budget,
                ),
                DataType::I16 => collect(
                    Iter::<[i16; $width]>::new(accessor, buffer),
                    count,
                    normalized.then_some(32_767.0),
                    budget,
                ),
                DataType::U16 => collect(
                    Iter::<[u16; $width]>::new(accessor, buffer),
                    count,
                    normalized.then_some(65_535.0),
                    budget,
                ),
                DataType::U32 => Err(GltfError::invalid("invalid vertex component type")),
            }
        }
    };
}

reader!(vectors, 3, Vec3);
reader!(tangents, 4, [f32; 4]);
reader!(uvs, 2, [f32; 2]);
