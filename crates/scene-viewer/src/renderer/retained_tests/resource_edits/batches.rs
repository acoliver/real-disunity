//! Batches of texture and mesh replacements, as the renderer draws them.
use super::*;
use worldrunner_render_plan::{
    MeshHandle, SceneAppend, SceneMesh, SceneReplacements, SceneTexture, TextureHandle,
};

fn on_texture(handle: u32, value: u8) -> (TextureHandle, SceneTexture) {
    (TextureHandle::from_raw(handle), texture(value))
}

fn on_mesh(handle: u32, half: i64) -> (MeshHandle, SceneMesh) {
    (MeshHandle::from_raw(handle), mesh(half))
}

/// The source quad with a second object that uses only appended items.
fn furnished(shadows: Option<DirectionalShadowSettings>) -> Fixture {
    let mut fixture = Fixture::new(shadows);
    fixture.apply(RetainedUpdate::AppendResources(append()));
    fixture.apply(RetainedUpdate::Add {
        id: ObjectId(1),
        object: object(1, 1),
    });
    fixture
}

#[test]
fn a_batch_draws_what_the_same_edits_draw_singly() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for shadows in both_residents() {
        let mut batched = furnished(shadows);
        let before = batched.frame();
        batched.apply(RetainedUpdate::ReplaceResources(SceneReplacements {
            textures: vec![on_texture(0, 120), on_texture(1, 60)],
            meshes: vec![on_mesh(0, 700), on_mesh(1, 300)],
        }));
        let drawn = batched.frame();
        assert_ne!(drawn, before);
        assert_eq!(drawn, batched.rebuilt_frame(shadows));

        let mut single = furnished(shadows);
        for (handle, texture) in [on_texture(0, 120), on_texture(1, 60)] {
            single.apply(RetainedUpdate::ReplaceTexture { handle, texture });
        }
        for (handle, mesh) in [on_mesh(0, 700), on_mesh(1, 300)] {
            single.apply(RetainedUpdate::ReplaceMesh { handle, mesh });
        }
        assert_eq!(drawn, single.frame());
    }
}

#[test]
fn releasing_one_rooms_items_leaves_the_other_rooms_picture() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for shadows in both_residents() {
        let mut fixture = furnished(shadows);
        fixture.apply(RetainedUpdate::Remove(ObjectId(0)));
        let before = fixture.frame();
        assert!(camera_coverage(&before) > 0);
        fixture.apply(RetainedUpdate::ReplaceResources(SceneReplacements {
            textures: vec![on_texture(0, 0)],
            meshes: vec![on_mesh(0, 1), on_mesh(2, 1)],
        }));
        assert_eq!(fixture.frame(), before);
    }
}

#[test]
fn a_batch_keeps_its_place_between_an_append_and_an_object_edit() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for shadows in both_residents() {
        let mut fixture = Fixture::new(shadows);
        let updates = [
            RetainedUpdate::AppendResources(append()),
            RetainedUpdate::ReplaceResources(SceneReplacements {
                textures: vec![on_texture(1, 60)],
                meshes: vec![on_mesh(1, 300)],
            }),
            RetainedUpdate::AppendResources(SceneAppend {
                materials: vec![material_on(1)],
                ..SceneAppend::default()
            }),
            RetainedUpdate::Add {
                id: ObjectId(1),
                object: object(1, 2),
            },
        ];
        for update in updates {
            fixture.host.apply(update).unwrap();
        }
        publish(
            &fixture.context,
            &mut fixture.streaming,
            &mut fixture.resident,
            &mut fixture.host,
        );
        assert_eq!(fixture.frame(), fixture.rebuilt_frame(shadows));
    }
}
