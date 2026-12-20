use crate::physics3d::{
    Box3, ColliderDesc, ColliderGroup, Physics3dError, QueryService, RapierQueries, Segment,
};
use glam::DVec3;

const DECK: ColliderGroup = ColliderGroup(7);

fn cube(id: &str, min: [f64; 3], max: [f64; 3]) -> ColliderDesc {
    ColliderDesc {
        id: id.to_owned(),
        shape: Box3::try_from_min_max(DVec3::from(min), DVec3::from(max)).unwrap(),
    }
}

fn service(colliders: Vec<ColliderDesc>) -> RapierQueries {
    let mut queries = RapierQueries::new();
    queries.replace_group(DECK, colliders).unwrap();
    queries
}

fn segment(start: [f64; 3], end: [f64; 3]) -> Segment {
    Segment::try_new(DVec3::from(start), DVec3::from(end)).unwrap()
}

/// The nearest hit as an owned id and the fraction's bits.
fn cast(queries: &RapierQueries, ray: Segment) -> Option<(String, u64)> {
    queries
        .cast_segment(DECK, ray)
        .unwrap()
        .map(|hit| (hit.id.to_owned(), hit.fraction.to_bits()))
}

fn hit(id: &str, fraction: f64) -> (String, u64) {
    (id.to_owned(), fraction.to_bits())
}

#[test]
fn segment_from_inside_box_hits_at_zero() {
    let queries = service(vec![cube("room", [-1.0; 3], [1.0; 3])]);
    assert_eq!(
        cast(&queries, segment([0.0; 3], [4.0, 0.0, 0.0])),
        Some(hit("room", 0.0))
    );
}

#[test]
fn segment_starting_on_min_face_moving_out_hits_at_zero() {
    let queries = service(vec![cube("crate", [0.0; 3], [1.0; 3])]);
    let away = segment([0.0, 0.5, 0.5], [-4.0, 0.5, 0.5]);
    assert_eq!(cast(&queries, away), Some(hit("crate", 0.0)));
}

#[test]
fn segment_on_face_plane_parallel_to_face_hits() {
    // The segment runs in the plane y = 1, the box's max face, so the y slab is closed.
    let queries = service(vec![cube("shelf", [2.0, 0.0, 0.0], [4.0, 1.0, 1.0])]);
    let along = segment([0.0, 1.0, 0.5], [8.0, 1.0, 0.5]);
    assert_eq!(cast(&queries, along), Some(hit("shelf", 0.25)));
}

#[test]
fn segment_through_zero_size_box_hits_at_analytic_fraction() {
    let queries = service(vec![cube("pin", [3.0, 0.0, 0.0], [3.0, 0.0, 0.0])]);
    assert_eq!(
        cast(&queries, segment([0.0; 3], [4.0, 0.0, 0.0])),
        Some(hit("pin", 0.75))
    );
}

#[test]
fn segment_entering_through_edge_and_corner_hits() {
    let queries = service(vec![cube("block", [1.0; 3], [2.0; 3])]);
    let corner = segment([0.0; 3], [4.0; 3]);
    assert_eq!(cast(&queries, corner), Some(hit("block", 0.25)));
    let edge = segment([0.0, 0.0, 1.5], [4.0, 4.0, 1.5]);
    assert_eq!(cast(&queries, edge), Some(hit("block", 0.25)));
}

#[test]
fn box_behind_start_is_not_hit() {
    let queries = service(vec![cube("behind", [-3.0, -1.0, -1.0], [-2.0, 1.0, 1.0])]);
    assert_eq!(cast(&queries, segment([0.0; 3], [8.0, 0.0, 0.0])), None);
}

#[test]
fn equal_fractions_resolve_to_earlier_collider() {
    let first = cube("first", [2.0, -1.0, -1.0], [3.0, 0.0, 1.0]);
    let second = cube("second", [2.0, 0.0, -1.0], [3.0, 1.0, 1.0]);
    let ray = segment([0.0; 3], [8.0, 0.0, 0.0]);
    assert_eq!(
        cast(&service(vec![first.clone(), second.clone()]), ray),
        Some(hit("first", 0.25))
    );
    assert_eq!(
        cast(&service(vec![second, first]), ray),
        Some(hit("second", 0.25))
    );
}

#[test]
fn nearest_hit_is_independent_of_insertion_order_when_fractions_differ() {
    let near = cube("near", [2.0, -1.0, -1.0], [3.0, 1.0, 1.0]);
    let far = cube("far", [6.0, -1.0, -1.0], [7.0, 1.0, 1.0]);
    let ray = segment([0.0; 3], [8.0, 0.0, 0.0]);
    let mut many: Vec<_> = (0..40)
        .map(|i| {
            let y = 10.0 + f64::from(i);
            cube(&format!("aside{i}"), [0.0, y, 0.0], [1.0, y + 0.5, 1.0])
        })
        .collect();
    many.push(far.clone());
    many.push(near.clone());
    assert_eq!(cast(&service(many.clone()), ray), Some(hit("near", 0.25)));
    many.reverse();
    assert_eq!(cast(&service(many), ray), Some(hit("near", 0.25)));
}

#[test]
fn fraction_matches_analytic_value_for_axis_aligned_segment() {
    let queries = service(vec![cube("door", [-1.0, 5.0, 0.0], [1.0, 5.25, 2.0])]);
    for (start_y, end_y, fraction) in [(0.0, 8.0, 0.625), (1.0, 9.0, 0.5), (4.0, 6.0, 0.5)] {
        let ray = segment([0.0, start_y, 1.0], [0.0, end_y, 1.0]);
        assert_eq!(
            cast(&queries, ray),
            Some(hit("door", fraction)),
            "from {start_y}"
        );
    }
}

#[test]
fn unknown_group_is_rejected() {
    let queries = service(vec![cube("room", [-1.0; 3], [1.0; 3])]);
    let other = ColliderGroup(8);
    assert_eq!(
        queries.cast_segment(other, segment([0.0; 3], [1.0, 0.0, 0.0])),
        Err(Physics3dError::UnknownGroup(other))
    );
}

#[test]
fn duplicate_id_in_batch_leaves_group_and_others_unchanged() {
    let mut queries = service(vec![cube("old", [2.0, -1.0, -1.0], [3.0, 1.0, 1.0])]);
    let other = ColliderGroup(9);
    queries
        .replace_group(
            other,
            vec![cube("elsewhere", [4.0, -1.0, -1.0], [5.0, 1.0, 1.0])],
        )
        .unwrap();
    let batch = vec![
        cube("twin", [-1.0; 3], [1.0; 3]),
        cube("twin", [5.0; 3], [6.0; 3]),
    ];
    assert_eq!(
        queries.replace_group(DECK, batch),
        Err(Physics3dError::DuplicateId {
            group: DECK,
            id: "twin".to_owned()
        })
    );
    let ray = segment([0.0; 3], [8.0, 0.0, 0.0]);
    assert_eq!(cast(&queries, ray), Some(hit("old", 0.25)));
    let elsewhere = queries.cast_segment(other, ray).unwrap().unwrap();
    assert_eq!(
        (elsewhere.id, elsewhere.fraction.to_bits()),
        ("elsewhere", 0.5_f64.to_bits())
    );
}

#[test]
fn replacing_a_group_drops_its_old_colliders() {
    let mut queries = service(vec![cube("old", [2.0, -1.0, -1.0], [3.0, 1.0, 1.0])]);
    queries
        .replace_group(DECK, vec![cube("new", [6.0, -1.0, -1.0], [7.0, 1.0, 1.0])])
        .unwrap();
    assert_eq!(
        cast(&queries, segment([0.0; 3], [8.0, 0.0, 0.0])),
        Some(hit("new", 0.75))
    );
    queries.replace_group(DECK, Vec::new()).unwrap();
    assert_eq!(cast(&queries, segment([0.0; 3], [8.0, 0.0, 0.0])), None);
}

#[test]
fn start_on_max_face_with_negative_delta_does_not_beat_earlier_containing_box() {
    // The earlier box contains the start; the later box has the start on its max x face and
    // the segment moves toward -x, where parry reports a time of -0.0.
    let containing = cube("containing", [-1.0; 3], [1.0; 3]);
    let touching = cube("touching", [-2.0, -1.0, -1.0], [0.0, 1.0, 1.0]);
    let inward = segment([0.0; 3], [-4.0, 0.0, 0.0]);
    assert_eq!(
        cast(&service(vec![containing, touching.clone()]), inward),
        Some(hit("containing", 0.0))
    );
    assert_eq!(
        cast(&service(vec![touching]), inward),
        Some(hit("touching", 0.0))
    );
}

#[test]
fn hit_exactly_at_segment_end_is_not_reported() {
    let queries = service(vec![cube("beyond", [4.0, -1.0, -1.0], [5.0, 1.0, 1.0])]);
    assert_eq!(cast(&queries, segment([0.0; 3], [4.0, 0.0, 0.0])), None);
    assert_eq!(
        cast(&queries, segment([0.0; 3], [4.0_f64.next_up(), 0.0, 0.0])).map(|(id, _)| id),
        Some("beyond".to_owned())
    );
}
