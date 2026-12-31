use std::ops::Range;

use glam::{Mat4, Quat, Vec3};
use serde_json::Value;

use super::{GltfError, GltfLimits, GltfNode, GltfScene, GltfSpace, limits::Budget};

pub(super) struct NodeTables {
    pub nodes: Vec<GltfNode>,
    pub worlds: Vec<Mat4>,
    pub order: Vec<usize>,
    pub root_ranges: Vec<Range<usize>>,
}

pub(super) fn validate_transform(index: usize, node: &Value) -> Result<(), GltfError> {
    let field_value = |field: &str| node.get(field).filter(|value| !value.is_null());
    if field_value("matrix").is_some() {
        for field in ["translation", "rotation", "scale"] {
            if field_value(field).is_some() {
                return Err(GltfError::Invalid(format!(
                    "node {index} cannot specify both matrix and {field}"
                )));
            }
        }
    }
    if let Some(rotation) = field_value("rotation") {
        const ROTATION_LENGTH_TOLERANCE: f64 = 1e-4;
        let length = rotation.as_array().and_then(|lanes| {
            if lanes.len() != 4 {
                return None;
            }
            let squared = lanes.iter().try_fold(0.0, |sum, lane| {
                let n = lane.as_f64()?;
                Some(n.mul_add(n, sum))
            })?;
            Some(squared.sqrt())
        });
        if !length.is_some_and(|n| (n - 1.0).abs() <= ROTATION_LENGTH_TOLERANCE) {
            return Err(GltfError::Invalid(format!(
                "node {index} rotation must be a unit quaternion within {ROTATION_LENGTH_TOLERANCE} of length one"
            )));
        }
    }
    Ok(())
}

pub(super) fn load(
    document: &gltf::Document,
    space: GltfSpace,
    limits: GltfLimits,
    light_count: usize,
) -> Result<NodeTables, GltfError> {
    let budget = Budget::new("nodes", limits.max_nodes);
    let mut nodes = budget.try_collect(
        document.nodes().len(),
        document.nodes().map(|node| {
            let local = node_transform(node.index(), &node.transform())?;
            Ok(GltfNode {
                name: node.name().map(str::to_owned),
                parent: None,
                local_transform: transform(local, space),
                mesh: node.mesh().map(|mesh| mesh.index()),
                camera: node.camera().map(|camera| camera.index()),
                light: super::lights::binding(
                    node.extension_value(super::lights::EXT),
                    node.index(),
                    light_count,
                )?,
            })
        }),
    )?;
    for (index, node) in document.as_json().nodes.iter().enumerate() {
        for child in node.children.iter().flatten() {
            let child = nodes.get_mut(child.value()).ok_or_else(invalid_node)?;
            if child.parent.replace(index).is_some() {
                return Err(GltfError::invalid("node has multiple parents"));
            }
        }
    }
    world_transforms(document, nodes, &budget)
}

fn invalid_node() -> GltfError {
    GltfError::invalid("invalid node reference")
}

fn world_transforms(
    document: &gltf::Document,
    nodes: Vec<GltfNode>,
    budget: &Budget,
) -> Result<NodeTables, GltfError> {
    let count = nodes.len();
    let mut pending = budget.capacity(count)?;
    let mut worlds = budget.capacity(count)?;
    worlds.resize(count, Mat4::IDENTITY);
    let mut order = budget.capacity(count)?;
    let mut root_ranges = budget.capacity(count)?;
    root_ranges.resize(count, 0..0);
    for (root, node) in nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.parent.is_none())
    {
        let start = order.len();
        pending.push((root, node.local_transform));
        while let Some((index, world)) = pending.pop() {
            if !world.is_finite() {
                return Err(GltfError::Invalid(format!(
                    "node {index} has a nonfinite world transform"
                )));
            }
            *worlds.get_mut(index).ok_or_else(invalid_node)? = world;
            order.push(index);
            let source = document
                .as_json()
                .nodes
                .get(index)
                .ok_or_else(invalid_node)?;
            for child in source.children.iter().flatten().rev() {
                let i = child.value();
                let child = nodes.get(i).ok_or_else(invalid_node)?;
                pending.push((i, world * child.local_transform));
            }
        }
        *root_ranges.get_mut(root).ok_or_else(invalid_node)? = start..order.len();
    }
    if order.len() != count {
        return Err(GltfError::invalid("node hierarchy contains a cycle"));
    }
    Ok(NodeTables {
        nodes,
        worlds,
        order,
        root_ranges,
    })
}

pub(super) fn scenes(
    document: &gltf::Document,
    nodes: &[GltfNode],
    limits: GltfLimits,
) -> Result<Vec<GltfScene>, GltfError> {
    let budget = Budget::new("scenes", limits.max_scenes);
    let root_budget = Budget::new("scene roots", nodes.len());
    let mut seen = root_budget.capacity(nodes.len())?;
    seen.resize(nodes.len(), None);
    let scenes = &document.as_json().scenes;
    budget.try_collect(
        scenes.len(),
        scenes.iter().enumerate().map(|(index, scene)| {
            let roots = root_budget.try_collect(
                scene.nodes.len(),
                scene.nodes.iter().map(|node| {
                    let root = node.value();
                    let entry = seen.get_mut(root).ok_or_else(invalid_node)?;
                    if *entry == Some(index)
                        || nodes.get(root).ok_or_else(invalid_node)?.parent.is_some()
                    {
                        return Err(GltfError::invalid(
                            "scene roots must be distinct parentless nodes",
                        ));
                    }
                    *entry = Some(index);
                    Ok(root)
                }),
            )?;
            Ok(GltfScene {
                name: scene.name.clone(),
                roots,
            })
        }),
    )
}

/// Builds one local transform. A TRS rotation may carry up to `1e-4` of
/// length roundoff, which the shape check accepts; building the basis from the
/// unnormalized quaternion would leave the basis vectors off unit length.
/// The multiplication order matches the crate's own decomposed matrix,
/// translation times rotation times scale.
fn node_transform(index: usize, transform: &gltf::scene::Transform) -> Result<Mat4, GltfError> {
    match transform {
        gltf::scene::Transform::Decomposed {
            translation,
            rotation,
            scale,
        } => {
            let rotation =
                Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]).normalize();
            let columns = Mat4::from_rotation_translation(rotation, Vec3::from(*translation))
                * Mat4::from_scale(Vec3::from(*scale));
            affine_transform(index, columns.to_cols_array_2d())
        }
        gltf::scene::Transform::Matrix { matrix } => affine_transform(index, *matrix),
    }
}

fn affine_transform(index: usize, columns: [[f32; 4]; 4]) -> Result<Mat4, GltfError> {
    const EPSILON: f32 = 1e-6;
    let mut matrix = Mat4::from_cols_array_2d(&columns);
    if !matrix.is_finite() || !matrix.row(3).abs_diff_eq(Mat4::IDENTITY.w_axis, EPSILON) {
        return Err(GltfError::Invalid(format!(
            "node {index} transform must be finite and affine"
        )));
    }
    // Tolerated roundoff must not become perspective when local transforms compose.
    matrix.x_axis.w = 0.0;
    matrix.y_axis.w = 0.0;
    matrix.z_axis.w = 0.0;
    matrix.w_axis.w = 1.0;
    Ok(matrix)
}

pub(super) fn transform(matrix: Mat4, space: GltfSpace) -> Mat4 {
    if space == GltfSpace::Authored {
        return matrix;
    }
    let basis = Mat4::from_cols(
        Vec3::X.extend(0.0),
        Vec3::Z.extend(0.0),
        Vec3::NEG_Y.extend(0.0),
        Mat4::IDENTITY.w_axis,
    );
    let mut converted = basis * matrix * basis.transpose();
    converted.w_axis = space.position(matrix.w_axis.truncate()).extend(1.0);
    converted
}
