use glam::{Mat4, Vec3};

use super::{GltfError, GltfNode, GltfSpace};

pub(super) fn load(
    document: &gltf::Document,
    space: GltfSpace,
) -> Result<(Vec<GltfNode>, Vec<Mat4>), GltfError> {
    let mut nodes = document
        .nodes()
        .map(|node| {
            let local = affine_transform(node.index(), node.transform().matrix())?;
            Ok(GltfNode {
                name: node.name().map(str::to_owned),
                parent: None,
                local_transform: transform(local, space),
                mesh: node.mesh().map(|mesh| mesh.index()),
            })
        })
        .collect::<Result<Vec<_>, GltfError>>()?;
    for node in document.nodes() {
        for child in node.children() {
            if nodes[child.index()].parent.replace(node.index()).is_some() {
                return Err(GltfError::invalid("node has multiple parents"));
            }
        }
    }
    let worlds = world_transforms(document, &nodes)?;
    Ok((nodes, worlds))
}

fn world_transforms(document: &gltf::Document, nodes: &[GltfNode]) -> Result<Vec<Mat4>, GltfError> {
    let mut pending = nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.parent.is_none())
        .map(|(index, _)| (index, Mat4::IDENTITY))
        .collect::<Vec<_>>();
    let mut worlds = vec![Mat4::IDENTITY; nodes.len()];
    let mut visited = 0;
    while let Some((index, parent)) = pending.pop() {
        let world = parent * nodes[index].local_transform;
        if !world.is_finite() {
            return Err(GltfError::Invalid(format!(
                "node {index} has a nonfinite world transform"
            )));
        }
        worlds[index] = world;
        visited += 1;
        pending.extend(
            document
                .nodes()
                .nth(index)
                .expect("node index validated")
                .children()
                .map(|child| (child.index(), world)),
        );
    }
    if visited != nodes.len() {
        return Err(GltfError::invalid("node hierarchy contains a cycle"));
    }
    Ok(worlds)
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

fn transform(matrix: Mat4, space: GltfSpace) -> Mat4 {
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
