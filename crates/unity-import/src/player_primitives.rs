//! Typed references to the built-in meshes in a player's default resources.

use serde::Serialize;

use crate::player_resources::ObjectKey;

/// A built-in shape named by the player's default resources.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum PrimitiveShape {
    Quad,
    Plane,
    Cube,
    Sphere,
}

/// A built-in mesh asset carries its shape, not generated vertex or index data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct PrimitiveMesh {
    pub(crate) shape: PrimitiveShape,
}

const DEFAULT_RESOURCES: &str = "unity default resources";
const CUBE_PATH_ID: i64 = 10202;
const SPHERE_PATH_ID: i64 = 10207;
const PLANE_PATH_ID: i64 = 10209;
const QUAD_PATH_ID: i64 = 10210;

/// Identifies one of the four supported default-resource meshes without opening its file.
pub(crate) fn primitive_mesh(key: &ObjectKey) -> Option<PrimitiveMesh> {
    let (path, path_id) = key;
    if path.file_name()?.to_str()? != DEFAULT_RESOURCES {
        return None;
    }
    let shape = match *path_id {
        QUAD_PATH_ID => PrimitiveShape::Quad,
        PLANE_PATH_ID => PrimitiveShape::Plane,
        CUBE_PATH_ID => PrimitiveShape::Cube,
        SPHERE_PATH_ID => PrimitiveShape::Sphere,
        _ => return None,
    };
    Some(PrimitiveMesh { shape })
}
