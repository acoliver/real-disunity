use super::declared_tests::{mesh, scene};
use super::*;

#[test]
fn append_accepts_valid_declared_mesh() {
    scene()
        .append_resources(SceneAppend {
            meshes: vec![mesh(0, 36, vec![0, 1, 2])],
            ..SceneAppend::default()
        })
        .expect("valid packed mesh appends");
}

#[test]
fn replace_accepts_valid_declared_mesh() {
    scene()
        .replace_mesh(MeshHandle::from_raw(0), mesh(0, 36, vec![0, 1, 2]))
        .expect("valid packed mesh replaces");
}
