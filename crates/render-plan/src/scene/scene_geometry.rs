use super::{
    SceneMesh, SceneObject, SceneSkeleton, SceneSkinPose, SceneValidationError, SkeletonHandle,
};

/// Mesh, skeleton and pose tables plus ordered objects of one scene.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneGeometry {
    pub(super) meshes: std::sync::Arc<Vec<SceneMesh>>,
    pub(super) objects: std::sync::Arc<[SceneObject]>,
    pub(super) skeletons: std::sync::Arc<[SceneSkeleton]>,
    pub(super) skin_poses: std::sync::Arc<Vec<SceneSkinPose>>,
    pub(super) declared_formats: std::sync::Arc<[super::DeclaredVertexFormat]>,
}

impl SceneGeometry {
    /// Adopts the mesh table and ordered objects.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] when mesh chains, transforms or
    /// skinning cross-references violate their closure.
    pub fn new(
        meshes: Vec<SceneMesh>,
        objects: Vec<SceneObject>,
    ) -> Result<Self, SceneValidationError> {
        Self::new_with_skinning_resources(meshes, objects, Vec::new(), Vec::new())
    }

    /// Adopts meshes, objects, reusable skeletons and per-instance poses together.
    pub fn new_with_skinning_resources(
        meshes: Vec<SceneMesh>,
        objects: Vec<SceneObject>,
        skeletons: Vec<SceneSkeleton>,
        skin_poses: Vec<SceneSkinPose>,
    ) -> Result<Self, SceneValidationError> {
        let geometry = Self {
            meshes: meshes.into(),
            objects: objects.into(),
            skeletons: skeletons.into(),
            skin_poses: std::sync::Arc::new(skin_poses),
            declared_formats: std::sync::Arc::default(),
        };
        geometry.validate_internal(false)?;
        Ok(geometry)
    }

    /// Validates and adopts the scene-wide declared vertex format table.
    pub fn with_declared_formats(
        mut self,
        formats: Vec<super::DeclaredVertexFormat>,
    ) -> Result<Self, SceneValidationError> {
        for format in &formats {
            format.validate()?;
        }
        self.declared_formats = formats.into();
        self.validate()?;
        Ok(self)
    }

    /// Returns the declared vertex format table.
    #[must_use]
    pub fn declared_formats(&self) -> &[super::DeclaredVertexFormat] {
        &self.declared_formats
    }

    /// Returns the owned mesh table.
    #[must_use]
    pub fn meshes(&self) -> &[SceneMesh] {
        &self.meshes
    }

    pub(crate) fn shared_meshes(&self) -> std::sync::Arc<Vec<SceneMesh>> {
        self.meshes.clone()
    }

    /// Returns reusable skeleton resources.
    #[must_use]
    pub fn skeletons(&self) -> &[SceneSkeleton] {
        &self.skeletons
    }

    /// Returns per-instance skinning poses.
    #[must_use]
    pub fn skin_poses(&self) -> &[SceneSkinPose] {
        &self.skin_poses
    }

    /// Replaces the pose `handle` names with `pose`, which keeps its joint count.
    ///
    /// # Errors
    ///
    /// [`SceneValidationError::HandleOutOfRange`] for a handle beyond the pose table, and
    /// [`SceneValidationError::SkinResourceCount`] when `pose` has another joint count than the
    /// pose it replaces, which would move every later pose's palette.
    pub fn set_skin_pose(
        &mut self,
        handle: super::SkinPoseHandle,
        pose: SceneSkinPose,
    ) -> Result<(), SceneValidationError> {
        let limit = self.skin_poses.len() as u64;
        let slot = std::sync::Arc::make_mut(&mut self.skin_poses)
            .get_mut(handle.raw() as usize)
            .ok_or(SceneValidationError::HandleOutOfRange {
                part: "skin pose update",
                resource: "skin pose",
                handle: handle.raw(),
                limit,
            })?;
        pose.validate()?;
        if pose.joint_count() != slot.joint_count() {
            return Err(SceneValidationError::SkinResourceCount {
                part: "skin pose update",
                expected: slot.joint_count(),
                observed: pose.joint_count(),
            });
        }
        *slot = pose;
        Ok(())
    }

    /// Returns the ordered objects in authored draw order.
    #[must_use]
    pub fn objects(&self) -> &[SceneObject] {
        &self.objects
    }

    /// Validates geometry, skin resource tables, and their cross-references.
    pub fn validate(&self) -> Result<(), SceneValidationError> {
        self.validate_internal(true)
    }

    /// Initial construction passes false before the caller can attach a format table.
    fn validate_internal(&self, check_declared_formats: bool) -> Result<(), SceneValidationError> {
        for mesh in self.meshes.iter() {
            mesh.validate()?;
        }
        if check_declared_formats {
            for mesh in self.meshes.iter() {
                self.validate_declared_mesh(mesh)?;
            }
        }
        for skeleton in self.skeletons.iter() {
            skeleton.validate()?;
        }
        for pose in self.skin_poses.iter() {
            pose.validate()?;
        }
        for mesh in self.meshes.iter() {
            self.validate_mesh_skinning(mesh)?;
        }
        self.validate_objects()
    }

    /// Validates declared format, byte-length, and index closure for one mesh.
    /// Mesh admission and replacement use the same rule as full-scene validation.
    pub(in crate::scene) fn validate_declared_mesh(
        &self,
        mesh: &SceneMesh,
    ) -> Result<(), SceneValidationError> {
        for lod in mesh.lods() {
            let Some(declared) = lod.declared_vertices() else {
                continue;
            };
            let id = declared.format.raw();
            let format = self
                .declared_formats
                .get(usize::from(id))
                .ok_or(SceneValidationError::UnknownDeclaredFormat { id })?;
            match (format.skinned, lod.skeleton(), lod.declared_joint_count()) {
                (false, Some(_), _) => return Err(SceneValidationError::PackedSkinOnRigidFormat),
                (true, None, _) | (true, Some(_), None) => {
                    return Err(SceneValidationError::MissingPackedSkinDeclaration);
                }
                (true, Some(_), Some(0)) => {
                    return Err(SceneValidationError::PackedSkinJointCountZero);
                }
                (true, Some(handle), Some(count)) => {
                    let skeleton_limit = table_len(self.skeletons.len(), "skeleton table")?;
                    require_skin_handle("mesh lod", "skeleton", handle.raw(), skeleton_limit)?;
                    let skeleton_count = self.skeletons[handle.raw() as usize].joint_count();
                    if count > skeleton_count {
                        return Err(SceneValidationError::PackedSkinJointCountOutOfRange {
                            declared: count,
                            skeleton: skeleton_count,
                        });
                    }
                }
                _ => {}
            }
            format.validate_level(&declared.bytes, lod.indices())?;
        }
        Ok(())
    }

    /// Checks one mesh's skinned LODs against this geometry's skeleton table.
    pub(in crate::scene) fn validate_mesh_skinning(
        &self,
        mesh: &SceneMesh,
    ) -> Result<(), SceneValidationError> {
        let skeleton_limit = table_len(self.skeletons.len(), "skeleton table")?;
        for lod in mesh.lods() {
            let Some(skeleton_handle) = lod.skeleton() else {
                continue;
            };
            require_skin_handle(
                "mesh lod",
                "skeleton",
                skeleton_handle.raw(),
                skeleton_limit,
            )?;
            let skeleton = &self.skeletons[skeleton_handle.raw() as usize];
            let Some(influences) = lod.skin_influences() else {
                if lod.declared_joint_count().is_some() {
                    continue;
                }
                return Err(SceneValidationError::UnsupportedInput {
                    part: "skin influences and skeleton must be supplied together",
                });
            };
            for (vertex, influence) in influences.iter().copied().enumerate() {
                influence.validate(vertex, skeleton.joint_count())?;
            }
        }
        Ok(())
    }

    /// Checks every object's mesh and skin pose handles and pose joint counts.
    pub(in crate::scene) fn validate_objects(&self) -> Result<(), SceneValidationError> {
        let mesh_limit = table_len(self.meshes.len(), "mesh table")?;
        let pose_limit = table_len(self.skin_poses.len(), "skin pose table")?;
        for object in self.objects.iter() {
            object.transform().validate()?;
            require_skin_handle("scene object", "mesh", object.mesh().raw(), mesh_limit)?;
            let mesh = &self.meshes[object.mesh().raw() as usize];
            let has_skin = mesh.lods().iter().any(|lod| lod.skeleton().is_some());
            let pose = object.skin_pose();
            if has_skin && pose.is_none() {
                return Err(SceneValidationError::MissingSkinPose);
            }
            if let Some(pose_handle) = pose {
                require_skin_handle("scene object", "skin pose", pose_handle.raw(), pose_limit)?;
                let pose = &self.skin_poses[pose_handle.raw() as usize];
                for lod in mesh.lods() {
                    if let Some(skeleton_handle) = lod.skeleton() {
                        self.validate_pose_skeleton(pose, skeleton_handle)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_pose_skeleton(
        &self,
        pose: &SceneSkinPose,
        skeleton_handle: SkeletonHandle,
    ) -> Result<(), SceneValidationError> {
        let skeleton = &self.skeletons[skeleton_handle.raw() as usize];
        if pose.joint_count() != skeleton.joint_count() {
            return Err(SceneValidationError::SkinPoseJointCountMismatch {
                pose_joints: pose.joint_count(),
                skeleton_joints: skeleton.joint_count(),
            });
        }
        Ok(())
    }
}

fn table_len(len: usize, part: &'static str) -> Result<u64, SceneValidationError> {
    u64::try_from(len).map_err(|_| SceneValidationError::ArithmeticOverflow { part })
}

fn require_skin_handle(
    part: &'static str,
    resource: &'static str,
    handle: u32,
    limit: u64,
) -> Result<(), SceneValidationError> {
    if u64::from(handle) < limit {
        Ok(())
    } else {
        Err(SceneValidationError::HandleOutOfRange {
            part,
            resource,
            handle,
            limit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{
        BillboardPolicy, MaterialHandle, MeshHandle, SceneAffineMatrix, SceneMeshLod,
        SceneSkinInfluence, SceneTransform, SkinPoseHandle,
    };

    fn vertex() -> super::super::SceneVertex {
        super::super::SceneVertex {
            tangent_micro: None,
            position_millimeters: [0; 3],
            normal_micro: [0, 1_000_000, 0],
            texcoord_micro: [0; 2],
        }
    }

    fn transform() -> SceneTransform {
        SceneTransform::IDENTITY
    }

    fn skeleton(count: usize) -> SceneSkeleton {
        SceneSkeleton::new(vec![None; count], vec![SceneAffineMatrix::IDENTITY; count])
            .expect("synthetic skeleton validates")
    }

    fn skin_lod(influence: SceneSkinInfluence) -> SceneMeshLod {
        SceneMeshLod::new(0, vec![vertex()], vec![0, 0, 0], None)
            .expect("synthetic triangle validates")
            .with_skin_influences(SkeletonHandle::from_raw(0), vec![influence])
            .expect("one influence per vertex")
    }

    fn geometry(
        lod: SceneMeshLod,
        pose: Option<SkinPoseHandle>,
        skeleton_count: usize,
        pose_count: usize,
    ) -> Result<SceneGeometry, SceneValidationError> {
        let mut object = SceneObject::new(
            transform(),
            MeshHandle::from_raw(0),
            MaterialHandle::from_raw(0),
        );
        if let Some(pose) = pose {
            object = object.with_skin_pose(pose);
        }
        SceneGeometry::new_with_skinning_resources(
            vec![SceneMesh::new(vec![lod]).expect("mesh validates")],
            vec![object],
            vec![skeleton(skeleton_count)],
            vec![SceneSkinPose::rest_pose(pose_count).expect("pose")],
        )
    }

    fn influence(joints: [u8; 4], weights: [u8; 4]) -> SceneSkinInfluence {
        SceneSkinInfluence { joints, weights }
    }

    #[test]
    fn a_set_skin_pose_replaces_only_that_pose_and_refuses_bad_handles_and_counts() {
        let all = influence([0, 0, 0, 0], [255, 0, 0, 0]);
        let mut geometry =
            geometry(skin_lod(all), Some(SkinPoseHandle::from_raw(0)), 1, 1).expect("geometry");
        let moved = SceneAffineMatrix {
            translation_millimeters: [7, 0, 0],
            ..SceneAffineMatrix::IDENTITY
        };
        let next = geometry.skin_poses()[0]
            .advanced(vec![moved])
            .expect("one joint");
        geometry
            .set_skin_pose(SkinPoseHandle::from_raw(0), next.clone())
            .expect("pose 0 exists");
        assert_eq!(geometry.skin_poses(), &[next]);
        assert!(matches!(
            geometry.set_skin_pose(
                SkinPoseHandle::from_raw(1),
                SceneSkinPose::rest_pose(1).expect("pose")
            ),
            Err(SceneValidationError::HandleOutOfRange {
                handle: 1,
                limit: 1,
                ..
            })
        ));
        assert!(matches!(
            geometry.set_skin_pose(
                SkinPoseHandle::from_raw(0),
                SceneSkinPose::rest_pose(2).expect("pose")
            ),
            Err(SceneValidationError::SkinResourceCount {
                expected: 1,
                observed: 2,
                ..
            })
        ));
    }

    #[test]
    fn camera_facing_billboards_cannot_be_skinned() {
        for policy in [BillboardPolicy::YawLocked, BillboardPolicy::Spherical] {
            let lod = SceneMeshLod::new(0, vec![vertex()], vec![0, 0, 0], Some(policy))
                .expect("synthetic billboard triangle validates");
            assert!(matches!(
                lod.with_skin_influences(
                    SkeletonHandle::from_raw(0),
                    vec![influence([0; 4], [255, 0, 0, 0])]
                ),
                Err(SceneValidationError::UnsupportedInput { .. })
            ));
        }
    }

    #[test]
    fn crossed_quads_and_plain_lods_can_be_skinned() {
        for policy in [None, Some(BillboardPolicy::CrossQuads)] {
            let lod = SceneMeshLod::new(0, vec![vertex()], vec![0, 0, 0], policy)
                .expect("synthetic triangle validates")
                .with_skin_influences(
                    SkeletonHandle::from_raw(0),
                    vec![influence([0; 4], [255, 0, 0, 0])],
                )
                .expect("fixed-rotation LOD accepts influences");
            assert!(lod.validate().is_ok());
        }
    }

    #[test]
    fn wrong_influence_count_is_rejected() {
        let lod = SceneMeshLod::new(0, vec![vertex()], vec![0, 0, 0], None)
            .expect("synthetic triangle validates");
        assert!(matches!(
            lod.with_skin_influences(SkeletonHandle::from_raw(0), Vec::new()),
            Err(SceneValidationError::SkinInfluenceCount {
                expected: 1,
                observed: 0
            })
        ));
    }

    #[test]
    fn joint_indices_are_checked_even_in_zero_weight_lanes() {
        let result = geometry(
            skin_lod(influence([0, 0, 0, 2], [255, 0, 0, 0])),
            Some(SkinPoseHandle::from_raw(0)),
            2,
            2,
        );
        assert!(matches!(
            result,
            Err(SceneValidationError::SkinJointOutOfRange {
                vertex: 0,
                lane: 3,
                joint: 2,
                limit: 2
            })
        ));
    }

    #[test]
    fn skinned_object_requires_a_pose() {
        let result = geometry(skin_lod(influence([0; 4], [255, 0, 0, 0])), None, 1, 1);
        assert!(matches!(result, Err(SceneValidationError::MissingSkinPose)));
    }

    #[test]
    fn pose_joint_count_must_match_lod_skeleton() {
        let result = geometry(
            skin_lod(influence([0; 4], [255, 0, 0, 0])),
            Some(SkinPoseHandle::from_raw(0)),
            2,
            1,
        );
        assert!(matches!(
            result,
            Err(SceneValidationError::SkinPoseJointCountMismatch {
                pose_joints: 1,
                skeleton_joints: 2
            })
        ));
    }

    #[test]
    fn all_zero_weights_are_preserved_as_explicit_unweighted_vertices() {
        let all_zero = influence([0; 4], [0; 4]);
        let geometry = geometry(skin_lod(all_zero), Some(SkinPoseHandle::from_raw(0)), 1, 1)
            .expect("zero-weight source vertex is valid");
        assert_eq!(
            geometry.meshes()[0].lods()[0].skin_influences(),
            Some(&[all_zero][..])
        );
    }

    fn declared_format() -> super::super::DeclaredVertexFormat {
        use super::super::{AttributeFormat, DeclaredAttribute};
        super::super::DeclaredVertexFormat {
            name: "position".into(),
            skinned: false,
            stride: 12,
            attributes: vec![DeclaredAttribute {
                location: 0,
                offset: 0,
                format: AttributeFormat::Float32x3,
            }],
        }
    }

    fn declared_geometry(format_id: u16, bytes: Vec<u8>) -> SceneGeometry {
        use super::super::{DeclaredFormatId, DeclaredVertices};
        let lod = SceneMeshLod::declared(
            0,
            DeclaredVertices {
                format: DeclaredFormatId::from_raw(format_id),
                bytes: bytes.into_boxed_slice(),
                unpack: None,
            },
            vec![0, 1, 2].into_boxed_slice(),
            ([0; 3], [0; 3]),
        );
        SceneGeometry::new(vec![SceneMesh::new(vec![lod]).expect("mesh")], vec![])
            .expect("geometry")
    }

    #[test]
    fn declared_geometry_rejects_unknown_format_ids() {
        let geometry = declared_geometry(1, vec![0; 36]);
        assert!(matches!(
            geometry.validate(),
            Err(SceneValidationError::UnknownDeclaredFormat { id: 1 })
        ));
    }

    #[test]
    fn declared_geometry_rejects_bytes_outside_stride() {
        let result =
            declared_geometry(0, vec![0; 35]).with_declared_formats(vec![declared_format()]);
        assert!(matches!(
            result,
            Err(SceneValidationError::DeclaredVertexByteLength { stride: 12, .. })
        ));
    }

    #[test]
    fn declared_geometry_preserves_format_and_vertex_payload() {
        use super::super::{DeclaredFormatId, DeclaredVertices};
        let bytes = vec![0; 36].into_boxed_slice();
        let geometry = declared_geometry(0, bytes.to_vec())
            .with_declared_formats(vec![declared_format()])
            .expect("format table");
        geometry.validate().expect("declared geometry validates");
        assert_eq!(geometry.declared_formats(), &[declared_format()]);
        assert_eq!(
            geometry.meshes()[0].lods()[0].declared_vertices(),
            Some(&DeclaredVertices {
                format: DeclaredFormatId::from_raw(0),
                bytes,
                unpack: None,
            })
        );
    }

    #[test]
    fn engine_format_geometry_still_validates() {
        let lod = SceneMeshLod::new(0, vec![vertex()], vec![0, 0, 0], None).expect("engine lod");
        let geometry = SceneGeometry::new(vec![SceneMesh::new(vec![lod]).expect("mesh")], vec![])
            .expect("engine geometry");
        assert!(geometry.validate().is_ok());
        assert!(geometry.declared_formats().is_empty());
    }
}
