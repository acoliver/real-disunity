use super::*;
use crate::{ObjectId, SceneObjectEdit};
use worldrunner_render_plan::{SceneBlend, SceneBlendKind, SceneLodMaterialSlot};
use worldrunner_render_post::FrameError::MeshAlphaNotConfigured;

#[test]
fn unconfigured_blend_refuses_remove_then_readd_without_losing_original() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = reflection_source_with_unused_blend();
    let mut fixture = Budgeted::with_source(scene, 16 * 1024 * 1024);
    let (id, original) = fixture.host.objects().next().unwrap();
    let replacement = SceneObject::new(
        *original.transform(),
        original.mesh(),
        MaterialHandle::from_raw(1),
    );
    let generation = fixture.host.ready_generation();
    assert!(matches!(
        fixture.host.apply(RetainedUpdate::Objects(vec![
            SceneObjectEdit::Remove(id),
            SceneObjectEdit::Add {
                id,
                object: replacement
            },
        ])),
        Err(ViewerError::Schedule(MeshAlphaNotConfigured))
    ));
    assert_eq!(fixture.host.object(id), Some(original));
    assert_eq!(fixture.host.accepted_generation(), generation);
    assert_eq!(fixture.host.ready_generation(), generation);
    let resident = fixture.resident.scene_mut();
    let handle = resident.instance_handles().next().unwrap();
    assert_eq!(resident.instance(handle).unwrap(), (original, true));
}

#[test]
fn unconfigured_blend_refuses_an_appended_lod_on_each_attempt() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(16 * 1024 * 1024);
    let lod = fixture.host.scene().geometry().meshes()[0].lods()[0].clone();
    let blend = reflection_source_with_unused_blend()
        .resources()
        .materials()[1];
    assert_eq!(
        blend.alpha_mode(),
        SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight))
    );
    let slot = SceneLodMaterialSlot::new(MaterialHandle::from_raw(1), 0..6).unwrap();
    let far = SceneMeshLod::new(1, lod.vertices().to_vec(), lod.indices().to_vec(), None)
        .unwrap()
        .with_material_slots(vec![slot])
        .unwrap();
    let mesh = SceneMesh::with_distances(vec![lod, far], vec![1000, 2000]).unwrap();
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![],
            materials: vec![blend],
            meshes: vec![mesh],
        }))
        .unwrap();
    let ready = fixture.host.ready_generation();
    assert_eq!(ready, 1);
    let id = ObjectId(100);
    let opaque = MaterialHandle::from_raw(0);
    let object = SceneObject::new(SceneTransform::IDENTITY, MeshHandle::from_raw(1), opaque);
    for _ in 0..2 {
        assert!(matches!(
            fixture.host.apply(RetainedUpdate::Add { id, object }),
            Err(ViewerError::Schedule(MeshAlphaNotConfigured))
        ));
        assert_eq!(fixture.host.object(id), None);
        assert_eq!(fixture.host.accepted_generation(), ready);
        assert_eq!(fixture.host.ready_generation(), ready);
        assert!(!fixture.resident.scene_mut().uses_stock_mesh_alpha());
    }
    let valid = SceneObject::new(SceneTransform::IDENTITY, MeshHandle::from_raw(0), opaque);
    fixture
        .apply(RetainedUpdate::Add { id, object: valid })
        .unwrap();
    assert_eq!(fixture.host.ready_generation(), ready + 1);
    assert_eq!(fixture.host.object(id), Some(valid));
}
