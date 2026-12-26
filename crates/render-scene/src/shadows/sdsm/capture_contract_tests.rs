use super::*;
use worldrunner_render_gpu::submission::capture::{WriteError, WriteKey};

const fn resource(id: u64) -> WriteKey {
    WriteKey::Resource { id, generation: 0 }
}

const ROUTE_COLOR: WriteKey = resource(20);
const FRAME_DEPTH: WriteKey = resource(22);

/// The writes of a capture whose route owns `ROUTE_COLOR`, with `borrowed` added to the suffix.
fn route_writes(shared: bool, borrowed: Option<WriteKey>) -> CaptureWrites {
    let (mut prefix, mut suffix) = (Vec::new(), vec![FRAME_DEPTH]);
    super::partition_route_keys(shared, vec![ROUTE_COLOR], &mut prefix, &mut suffix);
    suffix.extend(borrowed);
    let metadata = if shared {
        vec![FRAME_DEPTH]
    } else {
        Vec::new()
    };
    capture_writes(
        prefix,
        suffix,
        metadata,
        FRAME_DEPTH,
        WriteKey::Readback(24),
    )
    .unwrap()
}

fn in_prefix(writes: &CaptureWrites, key: WriteKey) -> bool {
    writes.prefix_keys().any(|owned| owned == key)
}

fn in_suffix(writes: &CaptureWrites, key: WriteKey) -> bool {
    writes.suffix_keys().any(|owned| owned == key)
}

#[test]
fn frame_depth_capture_colors() {
    let shared = route_writes(true, None);
    assert!(
        in_prefix(&shared, ROUTE_COLOR),
        "shared route color must be prefix-owned"
    );
    assert!(
        !in_suffix(&shared, ROUTE_COLOR),
        "engine-only shared color must not be suffix-owned"
    );
    assert!(
        in_prefix(&shared, FRAME_DEPTH),
        "metadata depth must be prefix-owned"
    );
    assert!(
        in_suffix(&shared, FRAME_DEPTH),
        "aliased metadata depth must remain suffix-owned"
    );
    assert!(
        in_suffix(&route_writes(false, None), ROUTE_COLOR),
        "private route color must remain suffix-owned"
    );
}

#[test]
fn frame_depth_capture_borrowed_colors() {
    let game_target = resource(23);
    let borrowed = route_writes(true, Some(game_target));
    assert!(
        in_suffix(&borrowed, game_target),
        "borrowed game target needs suffix authorization"
    );
    assert!(
        in_prefix(&borrowed, ROUTE_COLOR),
        "borrowed case retains shared prefix color"
    );
    assert!(
        !in_suffix(&borrowed, ROUTE_COLOR),
        "borrowed permission must not expose engine-only route color in suffix"
    );
    let borrowed_route = route_writes(true, Some(ROUTE_COLOR));
    assert!(
        in_prefix(&borrowed_route, ROUTE_COLOR),
        "shared route colour must stay prefix-owned when a game borrows it"
    );
    assert!(
        in_suffix(&borrowed_route, ROUTE_COLOR),
        "game-borrowed route colour must be authorized in the suffix"
    );
}

#[test]
fn aliased_metadata_depth_remains_owned_by_the_capture_suffix() {
    let scene = WriteKey::Resident(1);
    let depth = WriteKey::Resource {
        id: 2,
        generation: 0,
    };
    let normals = WriteKey::Resource {
        id: 3,
        generation: 0,
    };
    let linear = WriteKey::Resource {
        id: 4,
        generation: 0,
    };
    let material = WriteKey::Resource {
        id: 5,
        generation: 0,
    };
    let reduction = WriteKey::Readback(6);
    let receiver_a = WriteKey::Resource {
        id: 7,
        generation: 0,
    };
    let receiver_b = WriteKey::Resource {
        id: 8,
        generation: 0,
    };
    let writes = capture_writes(
        vec![scene],
        vec![
            scene, depth, normals, linear, material, receiver_a, receiver_b,
        ],
        vec![depth, normals, linear, material, receiver_a, receiver_b],
        depth,
        reduction,
    )
    .unwrap();
    let prefix: Vec<_> = writes.prefix_keys().collect();
    let suffix: Vec<_> = writes.suffix_keys().collect();
    assert!(prefix.contains(&depth));
    assert!(suffix.contains(&depth));
    for key in [normals, linear, material, receiver_a, receiver_b, reduction] {
        assert!(prefix.contains(&key));
        assert!(!suffix.contains(&key));
    }
    assert_eq!(
        CaptureWrites::new(prefix.clone(), suffix.clone(), [scene]).unwrap_err(),
        WriteError::Overlap(depth),
    );
    CaptureWrites::new(prefix, suffix, [scene, depth]).unwrap();
}

#[test]
fn independent_metadata_depth_is_prefix_only() {
    let scene = WriteKey::Resident(1);
    let depth = WriteKey::Resource {
        id: 2,
        generation: 0,
    };
    let metadata = WriteKey::Resource {
        id: 3,
        generation: 0,
    };
    let reduction = WriteKey::Readback(4);
    let writes = capture_writes(
        vec![scene],
        vec![scene, depth, metadata],
        vec![metadata],
        depth,
        reduction,
    )
    .unwrap();
    assert!(writes.prefix_keys().any(|key| key == metadata));
    assert!(!writes.prefix_keys().any(|key| key == depth));
    assert!(writes.suffix_keys().any(|key| key == depth));
    assert!(!writes.suffix_keys().any(|key| key == metadata));
}

#[test]
fn contour_capture_keeps_physical_target_and_publication_in_suffix_only() {
    let scene = WriteKey::Resident(1);
    let published = WriteKey::Resident(2);
    let target = WriteKey::Resource {
        id: 2,
        generation: 0,
    };
    let depth = WriteKey::Resource {
        id: 3,
        generation: 0,
    };
    let reduction = WriteKey::Readback(4);
    for active in [false, true] {
        let mut suffix = vec![scene, published, depth];
        suffix.extend(active.then_some(target));
        let writes = capture_writes(vec![scene], suffix, vec![depth], depth, reduction).unwrap();
        assert!(!writes.prefix_keys().any(|key| key == target));
        assert!(!writes.prefix_keys().any(|key| key == published));
        assert!(writes.suffix_keys().any(|key| key == published));
        assert_eq!(writes.suffix_keys().any(|key| key == target), active);
    }
}

#[test]
fn game_target_writes_and_publications_belong_to_the_capture_suffix_only() {
    let scene = WriteKey::Resident(1);
    let texture = WriteKey::Resource {
        id: 2,
        generation: 0,
    };
    let kept = WriteKey::Resident(3);
    let depth = WriteKey::Resource {
        id: 4,
        generation: 0,
    };
    let reduction = WriteKey::Readback(5);
    let writes = capture_writes(
        vec![scene],
        vec![scene, depth, texture, kept],
        vec![depth],
        depth,
        reduction,
    )
    .unwrap();
    for key in [texture, kept] {
        assert!(writes.suffix_keys().any(|suffix| suffix == key));
        assert!(!writes.prefix_keys().any(|prefix| prefix == key));
    }
    CaptureWrites::new(writes.prefix_keys(), writes.suffix_keys(), [scene, depth]).unwrap();
}
