use super::*;
use crate::scene::{DeclaredFormatId, DeclaredVertices};

#[test]
fn packed_skinned_lod_validate_rejects_facing_billboard() {
    let mut lod = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: vec![0; 36].into_boxed_slice(),
            unpack: None,
        },
        vec![0, 1, 2].into_boxed_slice(),
        ([0; 3], [0; 3]),
    );
    lod.skeleton = Some(SkeletonHandle::from_raw(0));
    lod.declared_joint_count = Some(2);
    lod.billboard = Some(BillboardPolicy::Spherical);

    assert!(matches!(
        lod.validate(),
        Err(SceneValidationError::UnsupportedInput {
            part: "skinned LOD with a camera-facing billboard"
        })
    ));
}
