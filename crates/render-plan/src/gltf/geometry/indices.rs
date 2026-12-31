use gltf::mesh::{Mode, Primitive};

use super::{Budget, GltfError};

pub(super) fn charge(
    primitive: &Primitive<'_>,
    vertex_count: usize,
    budget: &mut Budget,
) -> Result<usize, GltfError> {
    let source = primitive.indices().map_or(vertex_count, |a| a.count());
    let count = match primitive.mode() {
        Mode::Triangles => source,
        Mode::TriangleStrip | Mode::TriangleFan => {
            if source < 3 {
                return Err(GltfError::invalid(
                    "triangle strip or fan needs at least three indices",
                ));
            }
            (source - 2).checked_mul(3).ok_or_else(|| budget.error())?
        }
        _ => return Err(GltfError::unsupported("non-triangle primitive mode")),
    };
    budget.charge(count)?;
    Ok(count)
}

pub(super) fn read(
    primitive: &Primitive<'_>,
    blob: &[u8],
    vertex_count: usize,
    index_count: usize,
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
                assert!(
                    result.len() < accessor.count(),
                    "the validated index iterator is bounded by its accessor count"
                );
                if index == reserved {
                    return Err(GltfError::invalid("reserved index value"));
                }
                result.push(index);
            }
            if result.len() != accessor.count() {
                return Err(GltfError::invalid("incomplete index accessor"));
            }
            result
        }
        None => generated(vertex_count, budget)?,
    };
    if indices.is_empty()
        || !index_count.is_multiple_of(3)
        || indices.iter().any(|&index| index as usize >= vertex_count)
    {
        return Err(GltfError::invalid(
            "indices do not describe a valid triangle list",
        ));
    }
    expand_triangles(indices, primitive.mode(), index_count, budget)
}

fn expand_triangles(
    mut indices: Vec<u32>,
    mode: Mode,
    output: usize,
    budget: &Budget,
) -> Result<Vec<u32>, GltfError> {
    let source = indices.len();
    if output == source {
        return Ok(indices);
    }
    budget.reserve(&mut indices, output - source)?;
    indices.resize(output, 0);
    // Work backwards so each write leaves the unread prefix and first face intact.
    for triangle in (1..source - 2).rev() {
        let a = indices[triangle];
        let b = indices[triangle + 1];
        let c = indices[triangle + 2];
        let face = match mode {
            Mode::TriangleFan => [indices[0], b, c],
            Mode::TriangleStrip if triangle % 2 == 1 => [b, a, c],
            Mode::TriangleStrip => [a, b, c],
            _ => unreachable!("only strips and fans expand"),
        };
        let start = triangle * 3;
        indices[start..start + 3].copy_from_slice(&face);
    }
    Ok(indices)
}

pub(super) fn generated(count: usize, budget: &Budget) -> Result<Vec<u32>, GltfError> {
    budget.collect(count, 0..u32::try_from(count).map_err(|_| budget.error())?)
}
