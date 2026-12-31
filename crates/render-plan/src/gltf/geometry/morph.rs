use glam::Vec3;
use gltf::{
    Accessor,
    accessor::DataType,
    mesh::{Primitive, Semantic},
};

use super::{GeometryBudget, GltfError, Streams, attributes};

pub(super) fn apply(
    data: &mut Streams,
    primitive: &Primitive<'_>,
    input: attributes::Input<'_>,
    weights: &[f32],
    budget: &mut GeometryBudget,
) -> Result<(), GltfError> {
    let count = data.positions.len();
    let mut normal_changed = false;
    let mut tangent_changed = false;
    for (index, target) in primitive.morph_targets().enumerate() {
        let weight = weights.get(index).copied().unwrap_or_default();
        if let Some(accessor) = target.positions() {
            let deltas = decode(accessor, &Semantic::Positions, input, count, budget)?;
            add(&mut data.positions, deltas, weight)?;
        }
        if let Some(accessor) = target.normals() {
            let deltas = decode(accessor, &Semantic::Normals, input, count, budget)?;
            let normals = data
                .normals
                .as_mut()
                .ok_or_else(|| GltfError::invalid("missing base normals"))?;
            add(normals, deltas, weight)?;
            normal_changed |= weight != 0.0;
        }
        if let Some(accessor) = target.tangents() {
            // Tangent deltas have the normal's XYZ format. Validate even when
            // missing base normals mean we discard the authored tangent frame.
            let deltas = decode(accessor, &Semantic::Normals, input, count, budget)?;
            if let Some(tangents) = &mut data.tangents
                && weight != 0.0
            {
                for (tangent, delta) in tangents.iter_mut().zip(deltas) {
                    let value = weighted(Vec3::from_slice(tangent), delta, weight)?;
                    tangent[..3].copy_from_slice(&value.to_array());
                }
                tangent_changed = true;
            }
        }
    }
    if normal_changed {
        for normal in data.normals.iter_mut().flatten() {
            *normal = direction(*normal);
        }
    }
    if tangent_changed {
        for tangent in data.tangents.iter_mut().flatten() {
            let value = direction(Vec3::from_slice(tangent));
            tangent[..3].copy_from_slice(&value.to_array());
        }
    }
    Ok(())
}

fn decode(
    accessor: Accessor<'_>,
    format: &Semantic,
    input: attributes::Input<'_>,
    count: usize,
    budget: &mut GeometryBudget,
) -> Result<Vec<Vec3>, GltfError> {
    attributes::validate_layout(&accessor)?;
    if accessor.count() != count
        || !attributes::valid(format, &accessor, input.quantization)
        || !matches!(
            accessor.data_type(),
            DataType::F32 | DataType::I8 | DataType::I16
        )
    {
        return Err(GltfError::invalid("invalid morph target accessor"));
    }
    budget.morph_deltas.charge(count)?;
    let values = attributes::vectors(accessor, input.blob, &budget.morph_deltas)?;
    if values.iter().any(|value| !value.is_finite()) {
        return Err(GltfError::invalid("nonfinite morph target data"));
    }
    Ok(values)
}

fn add(stream: &mut [Vec3], deltas: Vec<Vec3>, weight: f32) -> Result<(), GltfError> {
    if weight != 0.0 {
        for (value, delta) in stream.iter_mut().zip(deltas) {
            *value = weighted(*value, delta, weight)?;
        }
    }
    Ok(())
}

fn weighted(base: Vec3, delta: Vec3, weight: f32) -> Result<Vec3, GltfError> {
    let result = base + delta * weight;
    if !result.is_finite() {
        return Err(GltfError::invalid("morph target arithmetic overflow"));
    }
    Ok(result)
}

fn direction(value: Vec3) -> Vec3 {
    // Squaring large finite f32 components can overflow. Leave exact zero
    // for frame validation, which reports the affected mesh and vertex.
    value.as_dvec3().normalize_or_zero().as_vec3()
}
