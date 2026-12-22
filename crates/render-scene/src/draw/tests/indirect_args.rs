//! The indirect argument records of a compacted view match the CPU groups they draw, and a
//! recording that cannot take an indirect draw falls back to the direct one. The scene is the
//! compaction scene: two batches of cards, several LOD groups, holes between the ranges.

use super::compaction::{Rig, pose_at, unlit};
use super::*;
use crate::draw::selection_reuse::CAMERA;
use crate::instances::BatchKey;

/// The indirect argument records the camera view's last gather wrote, in group order, with the
/// `(batch, LOD)` key each belongs to.
fn indirect_records(
    gpu: &SceneGpu,
) -> Vec<(
    (BatchKey, usize),
    std::ops::Range<u32>,
    crate::draw::compaction::IndirectArgs,
)> {
    gpu.indirect_records_for_test(CAMERA)
}

/// The `(batch, LOD)` groups of the camera view's last published selection, in view order.
fn groups(gpu: &SceneGpu) -> Vec<(BatchKey, usize)> {
    gpu.published_groups_for_test(CAMERA)
        .expect("published groups for the camera view")
}

/// Each group's instance count, from the published selection's groups.
fn group_instance_counts(gpu: &SceneGpu) -> Vec<u32> {
    gpu.published_group_counts_for_test(CAMERA)
        .expect("group counts for the camera view")
}

#[test]
fn indirect_records_match_the_cpu_group_for_every_group() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut rig = Rig::new(false);
    rig.gpu.set_indirect_draws_for_test(true);
    rig.render(&unlit(pose_at(0)));
    let records = indirect_records(&rig.gpu);
    let keys = groups(&rig.gpu);
    let counts = group_instance_counts(&rig.gpu);
    assert!(!records.is_empty(), "no indirect records were written");
    assert_eq!(counts.len(), keys.len(), "one count per group");
    for (key, indices, record) in &records {
        assert!(keys.contains(key), "record belongs to a selected group");
        assert!(record.instance_count > 0, "a record draws instances");
        assert!(record.index_count > 0, "a record draws indices");
        assert_eq!(
            record.first_index, indices.start,
            "first index matches its slot"
        );
        assert_eq!(record.index_count, indices.end - indices.start);
        assert_eq!(record.first_index % 3, 0, "a record draws whole triangles");
    }
    for (index, key) in keys.iter().enumerate() {
        let group_records: Vec<_> = records
            .iter()
            .filter(|(group, _, _)| group == key)
            .collect();
        assert!(
            !group_records.is_empty(),
            "each group has a direct draw record"
        );
        assert!(
            group_records
                .iter()
                .all(|(_, _, record)| { record.instance_count == counts[index] })
        );
    }
}

#[test]
fn a_view_with_no_selection_writes_no_indirect_records_and_records_no_draws() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut rig = Rig::new(false);
    rig.gpu.set_indirect_draws_for_test(true);
    // The pose at this x puts every card outside the view.
    let image = rig.render(&unlit(pose_at(50_000)));
    assert!(
        image.pixels.chunks_exact(4).all(|p| p == [0, 0, 0, 255]),
        "a view outside every card draws nothing"
    );
    assert!(indirect_records(&rig.gpu).is_empty());
}

#[test]
fn indirect_records_are_the_same_whether_the_pass_is_forced_direct() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut rig = Rig::new(false);
    rig.gpu.set_indirect_draws_for_test(true);
    rig.render(&unlit(pose_at(0)));
    let indirect_stats = rig.gpu.statistics().passes.opaque_objects;
    rig.gpu.set_indirect_draws_for_test(false);
    rig.render(&unlit(pose_at(0)));
    assert_eq!(
        rig.gpu.statistics().passes.opaque_objects,
        indirect_stats,
        "forcing the direct path changes no published draw counts"
    );
}

#[test]
fn two_material_lod_indirect_draws_match_direct_pixels() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut indirect = Rig::new(false);
    let mut direct = Rig::new(true);
    indirect.gpu.set_indirect_draws_for_test(true);
    let frame = unlit(pose_at(0));
    assert_eq!(indirect.render(&frame).pixels, direct.render(&frame).pixels);
}
