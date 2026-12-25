//! Batches of texture and mesh replacements, as the host accepts them.
use super::*;
use worldrunner_render_plan::SceneReplacements;

fn on_texture(handle: u32, value: u8) -> (TextureHandle, SceneTexture) {
    (TextureHandle::from_raw(handle), texture(value))
}

fn on_mesh(handle: u32, half: i64) -> (MeshHandle, SceneMesh) {
    (MeshHandle::from_raw(handle), mesh(half))
}

/// A host whose scene holds two textures, two materials and three meshes.
fn furnished(limit: usize) -> RetainedHost {
    let scene = combined(&crate::renderer::retained_tests::source(), &append());
    RetainedHost::with_preparation_limit(scene, crate::tests::options(), limit).unwrap()
}

#[test]
fn a_batch_takes_one_slot_and_equals_the_same_edits_sent_singly() {
    let mut batched = furnished(1);
    batched
        .apply(RetainedUpdate::ReplaceResources(SceneReplacements {
            textures: vec![on_texture(0, 77), on_texture(1, 99)],
            meshes: vec![on_mesh(0, 300), on_mesh(2, 400)],
        }))
        .unwrap();
    assert_eq!(batched.preparations_in_flight(), 1);
    assert_eq!(batched.accepted_generation(), 1);

    let mut single = furnished(4);
    for (handle, texture) in [on_texture(0, 77), on_texture(1, 99)] {
        single
            .apply(RetainedUpdate::ReplaceTexture { handle, texture })
            .unwrap();
    }
    for (handle, mesh) in [on_mesh(0, 300), on_mesh(2, 400)] {
        single
            .apply(RetainedUpdate::ReplaceMesh { handle, mesh })
            .unwrap();
    }
    assert_eq!(batched.scene(), single.scene());
}

#[test]
fn an_empty_batch_takes_no_slot() {
    let mut host = furnished(1);
    host.apply(RetainedUpdate::ReplaceResources(
        SceneReplacements::default(),
    ))
    .unwrap();
    assert_eq!(host.accepted_generation(), 0);
    assert_eq!(host.preparations_in_flight(), 0);
}

#[test]
fn a_refused_entry_refuses_the_whole_batch() {
    let cube = SceneSpecularCube::rgba16_float(4, 1, vec![0; 768].into()).unwrap();
    let refused = [
        (
            SceneReplacements {
                textures: vec![on_texture(0, 77)],
                meshes: vec![on_mesh(0, 300), on_mesh(4, 300)],
            },
            "mesh handle 4",
        ),
        (
            SceneReplacements {
                textures: vec![on_texture(0, 77), on_texture(3, 77)],
                meshes: vec![on_mesh(0, 300)],
            },
            "texture handle 3",
        ),
        (
            SceneReplacements {
                textures: vec![on_texture(1, 77), on_texture(1, 99)],
                meshes: Vec::new(),
            },
            "texture 1 more than once",
        ),
        (
            SceneReplacements {
                textures: vec![on_texture(0, 77)],
                meshes: vec![on_mesh(2, 300), on_mesh(2, 400)],
            },
            "mesh 2 more than once",
        ),
        (
            SceneReplacements {
                textures: vec![
                    on_texture(0, 77),
                    (TextureHandle::from_raw(1), SceneTexture::SpecularCube(cube)),
                ],
                meshes: vec![on_mesh(0, 300)],
            },
            "texture 1",
        ),
    ];
    for (batch, named) in refused {
        let mut host = furnished(4);
        let before = snapshot(&host);
        let error = host
            .apply(RetainedUpdate::ReplaceResources(batch))
            .unwrap_err();
        assert!(error.to_string().contains(named), "{named}: {error}");
        assert_eq!(snapshot(&host), before, "{named}");
    }
}
