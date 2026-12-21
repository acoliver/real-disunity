use super::*;
use crate::renderer::retained::Objects;
use crate::{ObjectId, RetainedHost, RetainedUpdate, SceneObjectEdit};
use worldrunner_render_scene::offscreen::RgbaImage;

fn camera_coverage(image: &RgbaImage) -> usize {
    image
        .pixels
        .chunks_exact(4)
        .filter(|pixel| pixel[..3] != [0, 0, 0])
        .count()
}

fn visibility_fixture() -> (GpuContext, RetainedHost, Resident, OffscreenTarget) {
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let scene = source();
    let host = RetainedHost::new(scene.clone(), crate::tests::options()).unwrap();
    let resident = Resident::new(
        &context,
        &scene,
        Some(shadow_settings()),
        crate::tests::CLAMP,
    )
    .unwrap();
    let target = OffscreenTarget::new(
        context.device(),
        Viewport {
            width: 64,
            height: 64,
        },
    )
    .unwrap();
    (context, host, resident, target)
}

#[test]
fn objects_hide_and_restore_same_caster() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (context, mut host, mut resident, mut target) = visibility_fixture();
    let handle = resident.scene_mut().instance_handles().next().unwrap();
    let casts_shadow = host.object(ObjectId(0)).unwrap().casts_shadow();
    let initial = frame(&mut resident, &context, &mut target);
    let visible_coverage = camera_coverage(&initial);
    assert!(visible_coverage > 0);
    let mut objects = Objects::default();
    objects
        .apply_updates(
            resident.scene_mut(),
            [RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
                id: ObjectId(0),
                visible: false,
            }])],
        )
        .unwrap();
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: false,
    }]))
    .unwrap();
    assert_eq!(
        host.object(ObjectId(0)).unwrap().casts_shadow(),
        casts_shadow
    );
    assert_eq!(resident.scene_mut().instance_handles().next(), Some(handle));
    assert!(
        resident
            .scene_mut()
            .flush_instances(context.device(), context.submission())
            .unwrap()
            .is_empty()
    );
    let hidden = frame(&mut resident, &context, &mut target);
    assert_eq!(camera_coverage(&hidden), 0);
    assert_ne!(hidden, initial);
    objects
        .apply_updates(
            resident.scene_mut(),
            [RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
                id: ObjectId(0),
                visible: true,
            }])],
        )
        .unwrap();
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: true,
    }]))
    .unwrap();
    assert_eq!(resident.scene_mut().instance_handles().next(), Some(handle));
    assert!(
        resident
            .scene_mut()
            .flush_instances(context.device(), context.submission())
            .unwrap()
            .is_empty()
    );
    let restored = frame(&mut resident, &context, &mut target);
    assert_eq!(camera_coverage(&restored), visible_coverage);
    assert_eq!(restored, initial);
}

#[test]
fn visibility_survives_materialization_and_picking_replay() {
    let mut host = RetainedHost::new(source(), crate::tests::options()).unwrap();
    let before = host.object(ObjectId(0)).unwrap();
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: false,
    }]))
    .unwrap();
    assert_eq!(host.object(ObjectId(0)), Some(before));
    let materialized = host.accepted_scene_for_test();
    assert_eq!(materialized.geometry().objects(), &[before]);
}

#[test]
fn unknown_visibility_id_refuses_the_entire_batch() {
    let mut host = RetainedHost::new(source(), crate::tests::options()).unwrap();
    let before = host.scene().clone();
    let result = host.apply(RetainedUpdate::Objects(vec![
        SceneObjectEdit::SetVisible {
            id: ObjectId(0),
            visible: false,
        },
        SceneObjectEdit::SetVisible {
            id: ObjectId(900),
            visible: false,
        },
    ]));
    assert!(result.is_err());
    assert_eq!(host.scene(), &before);
    assert!(host.object(ObjectId(0)).is_some());
}

#[test]
fn visible_shadow_only_control_keeps_caster_policy() {
    let mut host = RetainedHost::new(source(), crate::tests::options()).unwrap();
    let shadow_only = host.object(ObjectId(0)).unwrap().with_shadow_only(true);
    host.apply(RetainedUpdate::Replace {
        id: ObjectId(0),
        object: shadow_only,
    })
    .unwrap();
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: true,
    }]))
    .unwrap();
    let object = host.object(ObjectId(0)).unwrap();
    assert!(object.shadow_only());
    assert!(object.casts_shadow());
}
