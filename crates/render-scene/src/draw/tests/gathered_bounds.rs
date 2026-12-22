//! Per-view GPU bounds follow the instance records that the same view gathered.

use super::compaction::{Rig, pose_at, unlit};
use crate::draw::selection_reuse::CAMERA;
use worldrunner_render_plan::SceneTransform;
use worldrunner_render_post::BufferReadback;

fn read_bounds(rig: &Rig) -> Vec<[[u32; 4]; 2]> {
    let Some(buffer) = rig.gpu.gathered_bounds_buffer_for_test(CAMERA) else {
        return Vec::new();
    };
    let bytes = rig.gpu.gathered_bounds_bytes_for_test(CAMERA);
    let mut encoder = rig
        .context
        .submission()
        .begin(rig.context.device())
        .unwrap();
    let mut readback = BufferReadback::new(rig.context.device(), bytes, 1 << 20).unwrap();
    readback.encode(&mut encoder, &buffer).unwrap();
    let submission = encoder.finish().submit().unwrap();
    readback
        .read_encoded(rig.context.device(), Some(submission.index().unwrap()))
        .unwrap()
        .chunks_exact(32)
        .map(|chunk| {
            std::array::from_fn(|bound| {
                std::array::from_fn(|index| {
                    let start = bound * 16 + index * 4;
                    u32::from_le_bytes(chunk[start..start + 4].try_into().unwrap())
                })
            })
        })
        .collect()
}

#[test]
fn gathered_bounds_follow_every_gathered_record_across_batches() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut rig = Rig::new(false);
    rig.gpu.set_indirect_draws_for_test(true);
    rig.render(&unlit(pose_at(0)));
    let expected = rig.gpu.gathered_bounds_for_test(CAMERA);
    let groups = rig.gpu.published_groups_for_test(CAMERA).unwrap();
    let batches: std::collections::BTreeSet<_> = groups.iter().map(|(batch, _)| batch).collect();
    let actual = read_bounds(&rig);
    assert_eq!(batches.len(), 2, "fixture gathers from two batches");
    assert!(expected.len() > 1, "fixture gathers multiple records");
    assert_eq!(actual.len(), expected.len());
    assert_eq!(
        actual, expected,
        "each GPU entry is the exact CPU box union"
    );
}

#[test]
fn moving_an_instance_refreshes_its_gathered_box() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut rig = Rig::new(false);
    rig.gpu.set_indirect_draws_for_test(true);
    rig.render(&unlit(pose_at(0)));
    let before = read_bounds(&rig);
    let handle = rig.handles()[0];
    let transform = SceneTransform {
        position_millimeters: [-4_500, -12_000, 0],
        ..SceneTransform::IDENTITY
    };
    rig.gpu.set_instance_transform(handle, transform).unwrap();
    rig.render(&unlit(pose_at(0)));
    let expected = rig.gpu.gathered_bounds_for_test(CAMERA);
    let after = read_bounds(&rig);
    assert_ne!(
        before, after,
        "moving a gathered instance changes its bounds"
    );
    assert_eq!(
        after, expected,
        "the updated GPU entries match refreshed CPU boxes"
    );
}

#[test]
fn direct_draws_do_not_allocate_gathered_bounds() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut rig = Rig::new(false);
    rig.gpu.set_indirect_draws_for_test(false);
    rig.render(&unlit(pose_at(0)));
    assert!(rig.gpu.gathered_bounds_buffer_for_test(CAMERA).is_none());
}
