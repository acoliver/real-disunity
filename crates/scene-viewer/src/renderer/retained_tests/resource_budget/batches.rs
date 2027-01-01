//! The device memory census admits a batch of replacements as a whole.
use super::cap_reservations_alpha::{capped, large_textures};
use super::replacement_tests::{append_two_squares, next_handles};
use super::*;
use crate::retained::resource_edits::tests::{mesh, texture};
use worldrunner_render_plan::SceneReplacements;

const MIB: u64 = 1024 * 1024;

fn large_replacements(handles: &[u32]) -> RetainedUpdate {
    RetainedUpdate::ReplaceResources(SceneReplacements {
        textures: handles
            .iter()
            .map(|&handle| (TextureHandle::from_raw(handle), large_texture()))
            .collect(),
        meshes: Vec::new(),
    })
}

#[test]
fn a_batch_releases_every_reservation_it_replaces_on_retire() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = Budgeted::new(256 * MIB);
    let (image, _) = next_handles(&fixture);
    fixture.apply(large_textures(image.raw(), 2)).unwrap();
    let (first, _) = append_two_squares(&mut fixture);
    let large = fixture.reserved();
    assert_eq!(large, fixture.resident());

    fixture
        .apply(RetainedUpdate::ReplaceResources(SceneReplacements {
            textures: (0..2)
                .map(|offset| (TextureHandle::from_raw(image.raw() + offset), texture(120)))
                .collect(),
            meshes: (0..2)
                .map(|offset| (MeshHandle::from_raw(first.raw() + offset), mesh(300)))
                .collect(),
        }))
        .unwrap();
    assert!(
        fixture.reserved() > large,
        "the replaced storage stays reserved until the queue is done with it"
    );
    fixture.retire();
    assert!(fixture.resident() < large);
    assert_eq!(fixture.reserved(), fixture.resident());
}

/// Two large textures leave room for one more, so either replacement fits and both do not.
#[test]
fn a_batch_that_does_not_fit_as_a_whole_changes_nothing() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let furnished = || {
        let mut fixture = capped(13 * MIB);
        fixture.apply(large_textures(1, 2)).unwrap();
        fixture.retire();
        fixture
    };
    for handle in [1, 2] {
        furnished().apply(large_replacements(&[handle])).unwrap();
    }

    let mut fixture = furnished();
    let (reserved, resident) = (fixture.reserved(), fixture.resident());
    let (texture_bytes, mesh_bytes) = {
        let statistics = fixture.resident.scene_mut().statistics();
        (
            statistics.textures.resident_bytes,
            statistics.mesh_buffers.resident_bytes,
        )
    };
    let census = fixture.context.submission().census().clone();
    let free = census.free().unwrap();
    let error = fixture.apply(large_replacements(&[1, 2])).unwrap_err();
    assert!(
        matches!(
            &error,
            crate::ViewerError::Draw(worldrunner_render_scene::draw::DrawError::Memory(refusal))
                if refusal.bytes == 8 * MIB && refusal.free == free
        ),
        "the census refuses the combined replacement with its actual request and free bytes: {error}"
    );
    assert_eq!(
        fixture.reserved(),
        reserved,
        "refusal releases every new reservation"
    );
    assert_eq!(
        fixture.resident(),
        resident,
        "refusal preserves total resident storage"
    );
    let statistics = fixture.resident.scene_mut().statistics();
    assert_eq!(
        statistics.textures.resident_bytes, texture_bytes,
        "refusal preserves textures"
    );
    assert_eq!(
        statistics.mesh_buffers.resident_bytes, mesh_bytes,
        "refusal preserves meshes"
    );
    assert!(
        fixture.host.preparations_for_test()[0].edit.is_some(),
        "the refused batch stays queued"
    );
}
