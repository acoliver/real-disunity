//! Batches of texture and mesh replacements.
use super::*;

fn on_texture(handle: u32, texture: SceneTexture) -> (TextureHandle, SceneTexture) {
    (TextureHandle::from_raw(handle), texture)
}

fn on_mesh(handle: u32, mesh: SceneMesh) -> (MeshHandle, SceneMesh) {
    (MeshHandle::from_raw(handle), mesh)
}

fn room() -> RenderScene {
    build(
        vec![texture(10), texture(20), texture(30)],
        vec![material_on(0), material_on(1)],
        vec![mesh(), mesh(), mesh_with_slot(1)],
    )
}

fn assert_refused(
    mut scene: RenderScene,
    replacements: SceneReplacements,
    expected: &SceneValidationError,
) {
    let before = scene.clone();
    assert_eq!(
        scene.replace_resources(replacements).as_ref(),
        Err(expected)
    );
    assert_eq!(scene, before);
}

#[test]
fn a_batch_equals_the_same_edits_sent_singly() {
    let mut batched = room();
    batched
        .replace_resources(SceneReplacements {
            textures: vec![on_texture(2, texture(99)), on_texture(0, texture(77))],
            meshes: vec![on_mesh(2, mesh()), on_mesh(0, mesh_with_slot(1))],
        })
        .unwrap();
    let mut single = room();
    for (handle, texture) in [on_texture(0, texture(77)), on_texture(2, texture(99))] {
        single.replace_texture(handle, texture).unwrap();
    }
    for (handle, mesh) in [on_mesh(0, mesh_with_slot(1)), on_mesh(2, mesh())] {
        single.replace_mesh(handle, mesh).unwrap();
    }
    let rebuilt = build(
        vec![texture(77), texture(20), texture(99)],
        vec![material_on(0), material_on(1)],
        vec![mesh_with_slot(1), mesh(), mesh()],
    );
    assert_eq!(batched, single);
    assert_eq!(batched, rebuilt);
}

#[test]
fn a_batch_leaves_unnamed_payloads_in_place_and_an_earlier_clone_alone() {
    let mut scene = room();
    let kept = payload_address(&scene, 1);
    let edit = |value| SceneReplacements {
        textures: vec![on_texture(0, texture(value))],
        meshes: vec![on_mesh(1, mesh_with_slot(0))],
    };
    scene.replace_resources(edit(77)).unwrap();
    assert_eq!(payload_address(&scene, 1), kept);
    let clone = scene.clone();
    scene.replace_resources(edit(88)).unwrap();
    assert_eq!(clone.resources().textures()[0], texture(77));
    assert_eq!(scene.resources().textures()[0], texture(88));
}

#[test]
fn an_empty_batch_changes_nothing() {
    let mut scene = room();
    let empty = SceneReplacements::default();
    assert!(empty.is_empty());
    scene.replace_resources(empty).unwrap();
    assert_eq!(scene, room());
}

#[test]
fn a_repeated_handle_is_refused_and_changes_nothing() {
    assert_refused(
        room(),
        SceneReplacements {
            textures: vec![on_texture(1, texture(1)), on_texture(1, texture(2))],
            meshes: Vec::new(),
        },
        &SceneValidationError::DuplicateReplacement {
            resource: "texture",
            handle: 1,
        },
    );
    assert_refused(
        room(),
        SceneReplacements {
            textures: vec![on_texture(1, texture(1))],
            meshes: vec![on_mesh(2, mesh()), on_mesh(2, mesh())],
        },
        &SceneValidationError::DuplicateReplacement {
            resource: "mesh",
            handle: 2,
        },
    );
}

#[test]
fn a_missing_handle_after_valid_entries_changes_nothing() {
    assert_refused(
        room(),
        SceneReplacements {
            textures: vec![on_texture(0, texture(1)), on_texture(3, texture(2))],
            meshes: Vec::new(),
        },
        &SceneValidationError::HandleOutOfRange {
            part: "texture replacement",
            resource: "texture",
            handle: 3,
            limit: 3,
        },
    );
    assert_refused(
        room(),
        SceneReplacements {
            textures: vec![on_texture(0, texture(1))],
            meshes: vec![on_mesh(0, mesh_with_slot(1)), on_mesh(3, mesh())],
        },
        &SceneValidationError::HandleOutOfRange {
            part: "mesh replacement",
            resource: "mesh",
            handle: 3,
            limit: 3,
        },
    );
}

#[test]
fn a_mesh_the_scene_cannot_use_restores_the_textures_too() {
    assert_refused(
        packed_scene(TexelFormat::Rg8Unorm, true),
        SceneReplacements {
            textures: vec![on_texture(0, texture(9))],
            meshes: vec![on_mesh(0, mesh())],
        },
        &SceneValidationError::MissingTextureChannel {
            part: "material metalness",
            channel: crate::scene::TextureChannel::B,
        },
    );
}

#[test]
fn entries_that_are_valid_only_together_are_accepted() {
    let mut scene = packed_scene(TexelFormat::Rg8Unorm, true);
    scene
        .replace_resources(SceneReplacements {
            textures: vec![on_texture(1, scalar_texture(TexelFormat::Rgba8Unorm))],
            meshes: vec![on_mesh(0, mesh())],
        })
        .unwrap();
    assert_eq!(scene.geometry().meshes()[0], mesh());
}
