use super::*;

fn vertex() -> SceneVertex {
    SceneVertex {
        tangent_micro: None,
        position_millimeters: [0, 0, 0],
        normal_micro: [0, 1_000_000, 0],
        texcoord_micro: [0, 0],
    }
}

#[test]
fn triangle_lists_are_validated_inclusively() {
    let lod = SceneMeshLod::new(0, vec![vertex()], vec![0, 0, 0], None)
        .expect("whole triangles validate");
    assert_eq!(lod.level_index(), 0);
    assert!(matches!(
        SceneMeshLod::new(0, vec![vertex()], vec![0, 0], None),
        Err(SceneValidationError::NonTriangleList { observed: 2, .. })
    ));
    assert!(matches!(
        SceneMeshLod::new(0, vec![vertex()], vec![0, 1, 0], None),
        Err(SceneValidationError::IndexOutOfRange {
            index: 1,
            limit: 1,
            ..
        })
    ));
    assert!(matches!(
        SceneMeshLod::new(0, Vec::new(), vec![0, 0, 0], None),
        Err(SceneValidationError::EmptyCollection { .. })
    ));
}

#[test]
fn lod_chains_must_be_contiguous_from_zero() {
    let near =
        SceneMeshLod::new(0, vec![vertex()], vec![0, 0, 0], None).expect("near level validates");
    let far = SceneMeshLod::new(
        1,
        vec![vertex()],
        vec![0, 0, 0],
        Some(BillboardPolicy::CrossQuads),
    )
    .expect("far level validates");
    assert_eq!(far.billboard(), Some(BillboardPolicy::CrossQuads));
    SceneMesh::with_distances(vec![near, far], vec![10_000, 40_000])
        .expect("contiguous chain validates");
    let drifted =
        SceneMeshLod::new(2, vec![vertex()], vec![0, 0, 0], None).expect("level payload validates");
    assert!(matches!(
        SceneMesh::new(vec![drifted]),
        Err(SceneValidationError::LodOrdering {
            position: 0,
            expected: 0,
            observed: 2,
            ..
        })
    ));
}

#[test]
fn rotation_constructor_checks_normalization_and_scale() {
    let yaw = SceneRotation {
        x: 0,
        y: 0,
        z: 382_683,
        w: 923_880,
    };
    assert!(SceneTransform::from_rotation_scale([0; 3], yaw, 1_000_000).is_ok());
    let invalid = SceneRotation {
        x: 0,
        y: 0,
        z: 0,
        w: 999_000,
    };
    assert!(matches!(
        SceneTransform::from_rotation_scale([0; 3], invalid, 1_000_000),
        Err(SceneValidationError::RotationNotNormalized { .. })
    ));
    assert_eq!(
        SceneTransform::from_uniform_scale([0; 3], 0).validate(),
        Err(SceneValidationError::SingularObjectTransform)
    );
}

#[test]
fn shadow_only_defaults_off_and_is_independent_of_casting() {
    let object = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    assert!(!object.shadow_only());
    let only = object.with_shadow_only(true);
    assert!(only.shadow_only() && only.casts_shadow());
    assert_ne!(only, object);
    let silent = only.with_casts_shadow(false);
    assert!(silent.shadow_only() && !silent.casts_shadow());
    assert_eq!(only.with_shadow_only(false), object);
}
