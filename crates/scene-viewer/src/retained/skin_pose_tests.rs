use super::*;
use worldrunner_render_plan::{SceneAffineMatrix, SceneGeometry, SceneSkinPose, SkinPoseHandle};

/// The retained test scene with two one-joint rest poses no object uses.
fn posed_host() -> RetainedHost {
    let base = crate::renderer::retained_tests::source();
    let geometry = SceneGeometry::new_with_skinning_resources(
        base.geometry().meshes().to_vec(),
        base.geometry().objects().to_vec(),
        Vec::new(),
        vec![SceneSkinPose::rest_pose(1).unwrap(); 2],
    )
    .unwrap();
    let scene = base
        .with_resources(base.resources().clone(), geometry, base.effects().cloned())
        .unwrap();
    RetainedHost::with_preparation_limit(scene, crate::tests::options(), 4).unwrap()
}

fn walked(pose: &SceneSkinPose, millimeters: i64) -> SceneSkinPose {
    pose.advanced(vec![SceneAffineMatrix {
        translation_millimeters: [millimeters, 0, 0],
        ..SceneAffineMatrix::IDENTITY
    }])
    .unwrap()
}

#[test]
fn a_skin_pose_batch_is_atomic_and_names_a_refused_edit() {
    let mut host = posed_host();
    let before = host.scene().geometry().skin_poses().to_vec();
    let generation = host.accepted_generation();
    let first = walked(&before[0], 5);

    let error = host
        .apply(RetainedUpdate::SkinPoses(vec![
            (SkinPoseHandle::from_raw(0), first.clone()),
            (
                SkinPoseHandle::from_raw(1),
                SceneSkinPose::rest_pose(2).unwrap(),
            ),
        ]))
        .unwrap_err();
    assert!(error.to_string().contains("skin pose edit 1"), "{error}");
    assert_eq!(host.scene().geometry().skin_poses(), before.as_slice());
    assert_eq!(host.accepted_generation(), generation);

    host.apply(RetainedUpdate::SkinPoses(Vec::new())).unwrap();
    assert_eq!(host.accepted_generation(), generation);

    host.apply(RetainedUpdate::SkinPoses(vec![(
        SkinPoseHandle::from_raw(0),
        first.clone(),
    )]))
    .unwrap();
    assert_eq!(host.accepted_generation(), generation + 1);
    assert_eq!(
        host.scene().geometry().skin_poses(),
        [first, before[1].clone()]
    );
}

#[test]
fn skin_pose_and_camera_updates_share_objects_and_skip_per_update_copies() {
    let mut host = posed_host();
    host.apply(RetainedUpdate::Decal(crate::DecalUpdate::Add {
        id: 7,
        decal: crate::retained::decals::test_decal(),
    }))
    .unwrap();
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: false,
    }]))
    .unwrap();
    host.stage_render();

    let objects_ptr = host.scene().geometry().objects().as_ptr();
    let decals_ptr = host.scene().decals().as_ptr();
    let first = walked(&host.scene().geometry().skin_poses()[0], 11);

    host.apply(RetainedUpdate::SkinPoses(vec![(
        SkinPoseHandle::from_raw(0),
        first,
    )]))
    .unwrap();
    assert_eq!(host.scene().geometry().objects().as_ptr(), objects_ptr);
    assert_eq!(host.scene().decals().as_ptr(), decals_ptr);

    let pose_prep = host.staged_preparations.back().unwrap();
    assert!(pose_prep.decal_ids.is_empty());
    assert!(pose_prep.visibility.is_empty());

    host.apply(RetainedUpdate::Camera {
        pose: host.options.pose,
        lens: host.options.camera,
        convention: host.options.camera_convention,
    })
    .unwrap();
    let cam_prep = host.staged_preparations.back().unwrap();
    assert!(cam_prep.decal_ids.is_empty());
    assert!(cam_prep.visibility.is_empty());
}
