use std::collections::HashMap;

use super::{Budget, GltfError};
use crate::gltf::{GltfLimits, GltfNode};

pub(super) struct Pose<'a> {
    pub mesh: gltf::Mesh<'a>,
    pub weights: &'a [f32],
}

// The default poses occupy the original mesh slots. Append overrides in node
// order, so placement lookup needs no second mapping at traversal time.
pub(super) fn resolve<'a>(
    document: &'a gltf::Document,
    nodes: &mut [GltfNode],
    limits: GltfLimits,
) -> Result<Vec<Pose<'a>>, GltfError> {
    let mut meshes = Budget::new("meshes", limits.max_meshes);
    let defaults = document.meshes().len();
    meshes.charge(defaults)?;
    let overrides = document
        .nodes()
        .filter(|node| node.weights().is_some())
        .count();
    let capacity = overrides.min(meshes.remaining());
    let mut poses = meshes.capacity(defaults + capacity)?;
    poses.extend(document.meshes().map(|mesh| Pose {
        weights: mesh.weights().unwrap_or_default(),
        mesh,
    }));
    let mut cache = HashMap::new();
    cache
        .try_reserve(capacity)
        .map_err(|_| meshes.allocation_error())?;
    let keys = Budget::new("morph weights", limits.max_json_items);
    for (source, node) in document.nodes().zip(nodes) {
        let Some(weights) = source.weights() else {
            continue;
        };
        let mesh = source
            .mesh()
            .ok_or_else(|| GltfError::invalid("weights without mesh"))?;
        if same_as_default(weights, mesh.weights()) {
            continue;
        }
        // Validation excludes NaNs. Canonicalize signed zero so an explicit
        // negative zero never forces another copy of the same geometry.
        let bits = keys.collect(
            weights.len(),
            weights
                .iter()
                .map(|&w| if w == 0.0 { 0 } else { w.to_bits() }),
        )?;
        let entry = cache.entry((mesh.index(), bits));
        node.mesh = Some(match entry {
            std::collections::hash_map::Entry::Occupied(hit) => *hit.get(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                meshes.charge(1)?;
                let index = poses.len();
                poses.push(Pose { mesh, weights });
                slot.insert(index);
                index
            }
        });
    }
    Ok(poses)
}

fn same_as_default(weights: &[f32], defaults: Option<&[f32]>) -> bool {
    defaults.map_or_else(|| weights.iter().all(|&w| w == 0.0), |base| base == weights)
}
