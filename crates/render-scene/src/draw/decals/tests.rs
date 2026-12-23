use super::*;
use crate::draw::tests::decals::{decal, source};

#[test]
fn two_thousand_authored_placements_are_culled_before_the_frame_bound() {
    let placements: Vec<_> = (0..2000)
        .map(|i| {
            let mut d = decal();
            d.transform.position_millimeters[0] = if i < 3 { 0 } else { 1_000_000 + i * 1000 };
            d
        })
        .collect();
    let scene = source(false, false).with_decals(placements).unwrap();
    let entries: Vec<_> = scene
        .decals()
        .iter()
        .enumerate()
        .map(|(i, &d)| entry(&scene, i as u64, d))
        .collect();
    assert_eq!(scene.decals().len(), 2000);
    assert_eq!(
        selected(&entries, Mat4::IDENTITY, Vec3::ZERO),
        vec![0, 1, 2]
    );
    let matrix = Mat4::from_translation(Vec3::new(-1003.0, 0.0, 0.0));
    assert!(!selected(&entries, matrix, Vec3::new(1003.0, 0.0, 0.0)).is_empty());
}

#[test]
fn overflow_uses_priority_distance_and_stable_id_but_preserves_compositing_order() {
    let scene = source(false, false);
    let mut entries: Vec<_> = (0..40).map(|i| entry(&scene, 100 - i, decal())).collect();
    entries[0].decal.priority = 1;
    entries[1].model.w_axis.x = 0.1;
    let chosen = selected(&entries, Mat4::IDENTITY, Vec3::ZERO);
    let mut expected = vec![0];
    expected.extend(9..40);
    assert_eq!(chosen, expected);
    assert_eq!(chosen, selected(&entries, Mat4::IDENTITY, Vec3::ZERO));
    let moved = selected(&entries, Mat4::IDENTITY, Vec3::new(0.1, 0.0, 0.0));
    assert!(moved.contains(&1));
    assert_eq!(moved.len(), LIMIT);
}

#[test]
fn alpha_test_selection_packing_preserves_default_receiver_bytes_and_boundaries() {
    let mut d = decal();
    assert_eq!(receiver_and_alpha_test(&d), d.receivers.bits());
    for cutoff in [0, 501_961, 1_000_000] {
        d.alpha_test_cutoff_micro = Some(cutoff);
        let packed = receiver_and_alpha_test(&d);
        assert_eq!(packed & 3, d.receivers.bits());
        assert_ne!(packed & (1 << 22), 0);
        assert_eq!((packed >> 2) & 0xfffff, cutoff);
    }
}

#[test]
fn empty_decal_texture_and_frame_buffers_count_while_they_live() {
    use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, texture_bytes};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let census = context.submission().census().clone();
    let before = census.snapshot();
    let texture = tracked_empty_texture(context.device(), &census).unwrap();
    let snapshot = census.snapshot();
    assert_eq!(
        snapshot.get(ResourceClass::Texture) - before.get(ResourceClass::Texture),
        texture_bytes(&texture),
        "the empty decal texture counts as a texture"
    );
    assert!(
        snapshot
            .owners()
            .contains(&("empty decal array".to_owned(), texture_bytes(&texture)))
    );
    drop(texture);
    assert_eq!(census.snapshot(), before);

    let census = MemoryCensus::new();
    let decals = empty_buffer(context.device(), &census).unwrap();
    let previous = previous_buffer(context.device(), &census).unwrap();
    assert_eq!(
        census.snapshot().get(ResourceClass::Uniform),
        decals.size() + previous.size()
    );
    assert!(
        census
            .snapshot()
            .owners()
            .contains(&("decal volumes".to_owned(), decals.size()))
    );
    assert!(
        census
            .snapshot()
            .owners()
            .contains(&("previous frame".to_owned(), previous.size()))
    );
    drop((decals, previous));
    assert_eq!(
        census.snapshot(),
        worldrunner_render_gpu::census::CensusSnapshot::default()
    );
}
