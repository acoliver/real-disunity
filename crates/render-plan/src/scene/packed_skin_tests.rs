use super::*;

fn format(skinned: bool) -> DeclaredVertexFormat {
    DeclaredVertexFormat {
        name: "position".into(),
        stride: 12,
        skinned,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    }
}

fn packed(skeleton: Option<SkeletonHandle>, joints: usize) -> SceneMeshLod {
    let lod = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: vec![0; 36].into_boxed_slice(),
            unpack: None,
        },
        vec![0, 1, 2].into_boxed_slice(),
        ([0; 3], [0; 3]),
    );
    match skeleton {
        Some(handle) => lod
            .with_skin_declaration(handle, joints)
            .expect("declaration"),
        None => lod,
    }
}

fn skeleton(count: usize) -> SceneSkeleton {
    SceneSkeleton::new(vec![None; count], vec![SceneAffineMatrix::IDENTITY; count]).unwrap()
}

fn geometry(
    lod: SceneMeshLod,
    skinned: bool,
    pose_count: usize,
) -> Result<SceneGeometry, SceneValidationError> {
    let object = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    )
    .with_skin_pose(SkinPoseHandle::from_raw(0));
    let mesh = SceneMesh::new(vec![lod])?;
    SceneGeometry::new_with_skinning_resources(
        vec![mesh],
        vec![object],
        vec![skeleton(3)],
        vec![SceneSkinPose::rest_pose(pose_count).unwrap()],
    )
    .and_then(|geometry| geometry.with_declared_formats(vec![format(skinned)]))
}

#[test]
fn packed_skin_declaration_requires_skinned_format() {
    assert!(matches!(
        geometry(packed(Some(SkeletonHandle::from_raw(0)), 2), false, 3),
        Err(SceneValidationError::PackedSkinOnRigidFormat)
    ));
}

#[test]
fn skinned_format_requires_packed_skin_declaration() {
    assert!(matches!(
        geometry(packed(None, 0), true, 3),
        Err(SceneValidationError::MissingPackedSkinDeclaration)
    ));
}

#[test]
fn packed_skin_declaration_requires_at_least_one_joint() {
    assert!(matches!(
        geometry(packed(Some(SkeletonHandle::from_raw(0)), 0), true, 3),
        Err(SceneValidationError::PackedSkinJointCountZero)
    ));
}

#[test]
fn packed_skin_declaration_cannot_exceed_skeleton_joint_count() {
    assert!(matches!(
        geometry(packed(Some(SkeletonHandle::from_raw(0)), 4), true, 3),
        Err(SceneValidationError::PackedSkinJointCountOutOfRange { .. })
    ));
}

#[test]
fn packed_skin_declaration_requires_known_skeleton() {
    assert!(matches!(
        geometry(packed(Some(SkeletonHandle::from_raw(1)), 2), true, 3),
        Err(SceneValidationError::HandleOutOfRange {
            resource: "skeleton",
            ..
        })
    ));
}

#[test]
fn mixed_rigid_and_packed_skinned_lods_validate() {
    let near = packed(Some(SkeletonHandle::from_raw(0)), 2);
    let far = SceneMeshLod::declared(
        1,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(1),
            bytes: vec![0; 36].into_boxed_slice(),
            unpack: None,
        },
        vec![0, 1, 2].into_boxed_slice(),
        ([0; 3], [0; 3]),
    );
    let mesh = SceneMesh::with_distances(vec![near, far], vec![10, 20]).unwrap();
    let geometry = SceneGeometry::new_with_skinning_resources(
        vec![mesh],
        vec![
            SceneObject::new(
                SceneTransform::IDENTITY,
                MeshHandle::from_raw(0),
                MaterialHandle::from_raw(0),
            )
            .with_skin_pose(SkinPoseHandle::from_raw(0)),
        ],
        vec![skeleton(3)],
        vec![SceneSkinPose::rest_pose(3).unwrap()],
    )
    .unwrap()
    .with_declared_formats(vec![format(true), format(false)])
    .unwrap();
    assert!(geometry.validate().is_ok());
}

#[test]
fn packed_skinned_lod_pose_must_match_skeleton_joint_count() {
    let mesh = SceneMesh::new(vec![packed(Some(SkeletonHandle::from_raw(0)), 2)]).unwrap();
    let result = SceneGeometry::new_with_skinning_resources(
        vec![mesh],
        vec![
            SceneObject::new(
                SceneTransform::IDENTITY,
                MeshHandle::from_raw(0),
                MaterialHandle::from_raw(0),
            )
            .with_skin_pose(SkinPoseHandle::from_raw(0)),
        ],
        vec![skeleton(3)],
        vec![SceneSkinPose::rest_pose(1).unwrap()],
    );
    assert!(matches!(
        result,
        Err(SceneValidationError::SkinPoseJointCountMismatch {
            pose_joints: 1,
            skeleton_joints: 3
        })
    ));
}
