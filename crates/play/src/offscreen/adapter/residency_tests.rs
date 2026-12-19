//! The mapper's view of resident data, without a GPU or a player.

use super::{Available, FrameAssets, OffscreenAdapter, Settings, Stored};
use crate::offscreen::bounds::Bounds;
use crate::offscreen::frame::Skip;
use crate::offscreen::residency::ResidentMesh;
use crate::offscreen::residency::{EVICTED_LIMIT, TextureStatus, take_mesh_lookups};
use crate::offscreen::stand_ins::StandInReason;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn adapter() -> OffscreenAdapter {
    OffscreenAdapter::new(PathBuf::new(), Settings::default())
}

fn stored(usable: bool, empty: bool) -> Stored {
    Stored {
        generation: 7,
        sampler_generation: 11,
        usable,
        empty,
        last_named: 1,
    }
}

#[test]
fn mapper_reads_the_resident_submesh_slice_in_place() {
    let mut adapter = adapter();
    let mesh = 10;
    adapter
        .residency
        .store_mesh(mesh, stored(true, false), None, vec![6, 0, 3]);

    let available = Available::default();
    let wanted = BTreeSet::new();
    let meshes = FrameAssets::resident(&available, &adapter.residency, &wanted).meshes;
    let counts = meshes.submeshes_for_draw(mesh).unwrap();
    assert_eq!(counts, [6, 0, 3]);
    assert!(
        std::ptr::eq(
            counts,
            adapter.residency.meshes[&mesh].sub_meshes.as_slice()
        ),
        "mapping must borrow the resident submesh slice"
    );
}

#[test]
fn only_usable_resident_meshes_offer_bounds_and_submesh_counts() {
    let mut adapter = adapter();
    let (held, empty, malformed, absent) = (10, 11, 12, 13);
    let bounds = Bounds {
        min: [-1.0, 0.0, -3.0],
        max: [1.0, 2.0, 3.0],
    };
    // Whatever a mesh that is not usable holds is never offered.
    for (mesh, usable, empty) in [
        (held, true, false),
        (empty, false, true),
        (malformed, false, false),
    ] {
        adapter.residency.meshes.insert(
            mesh,
            ResidentMesh {
                stored: stored(usable, empty),
                bounds: Some(bounds),
                sub_meshes: vec![3],
            },
        );
    }

    let available = Available::default();
    let wanted = BTreeSet::new();
    let meshes = FrameAssets::resident(&available, &adapter.residency, &wanted).meshes;
    assert_eq!(meshes.bounds(held), Some(&bounds));
    assert!(meshes.is_usable(held));
    assert_eq!(meshes.submeshes_for_draw(held).unwrap(), [3]);
    for (mesh, skip) in [
        (empty, Skip::EmptyMesh),
        (malformed, Skip::MeshUnavailable),
        (absent, Skip::MeshUnavailable),
    ] {
        assert!(!meshes.is_usable(mesh));
        assert_eq!(meshes.bounds(mesh), None);
        assert_eq!(meshes.submeshes_for_draw(mesh), Err(skip));
    }
}

#[test]
fn each_question_about_a_resident_mesh_is_one_lookup() {
    let mut adapter = adapter();
    let (held, empty, absent) = (10, 11, 12);
    let bounds = Bounds {
        min: [-1.0; 3],
        max: [1.0; 3],
    };
    adapter
        .residency
        .store_mesh(held, stored(true, false), Some(bounds), vec![6]);
    adapter
        .residency
        .store_mesh(empty, stored(false, true), None, Vec::new());

    let available = Available::default();
    let wanted = BTreeSet::new();
    let meshes = FrameAssets::resident(&available, &adapter.residency, &wanted).meshes;
    take_mesh_lookups();
    for mesh in [held, empty, absent] {
        meshes.is_usable(mesh);
        assert_eq!(take_mesh_lookups(), 1, "is_usable of {mesh}");
        let _ = meshes.bounds(mesh);
        assert_eq!(take_mesh_lookups(), 1, "bounds of {mesh}");
        let _ = meshes.submeshes_for_draw(mesh);
        assert_eq!(take_mesh_lookups(), 1, "submeshes_for_draw of {mesh}");
    }
}

#[test]
fn resident_texture_membership_is_global_but_revisions_and_refusals_are_wanted_only() {
    let mut adapter = adapter();
    let (ready, refused, other_ready, other_refused, absent) = (20, 21, 22, 23, 24);
    for texture in [ready, other_ready] {
        adapter
            .residency
            .textures
            .insert(texture, stored(true, false));
    }
    let reason = StandInReason::UnsupportedFormat;
    for texture in [refused, other_refused] {
        adapter
            .residency
            .textures
            .insert(texture, stored(false, false));
        adapter.residency.refused.insert(texture, reason);
    }

    let available = Available::default();
    let wanted = BTreeSet::from([ready, refused, absent]);
    let textures = FrameAssets::resident(&available, &adapter.residency, &wanted).textures;
    for (id, usable, revisions, refusal) in [
        (ready, true, Some((7, 11)), None),
        (refused, false, Some((7, 11)), Some(reason)),
        (other_ready, true, None, None),
        (other_refused, false, None, None),
        (absent, false, None, None),
    ] {
        assert_eq!(textures.is_usable(id), usable);
        assert_eq!(textures.refusal(id), refusal);
        assert_eq!(
            textures.status(id),
            TextureStatus {
                revisions,
                usable,
                refusal,
            }
        );
    }
}

#[test]
fn the_record_of_storage_given_back_stays_bounded_and_forgets_the_oldest_first() {
    let mut adapter = adapter();
    let extra = 10;
    for identity in 0..(EVICTED_LIMIT as u64 + extra) {
        adapter
            .residency
            .evicted_textures
            .note(identity, 100 + identity, identity);
    }
    assert_eq!(adapter.residency.evicted_textures.len(), EVICTED_LIMIT);
    assert_eq!(adapter.residency.evicted_textures.take(0), None);
    assert_eq!(adapter.residency.evicted_textures.take(extra - 1), None);
    assert_eq!(
        adapter.residency.evicted_textures.take(extra),
        Some(100 + extra)
    );
    assert_eq!(
        adapter.residency.evicted_textures.take(extra),
        None,
        "taken once"
    );
}
