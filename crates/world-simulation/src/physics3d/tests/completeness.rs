//! Traversal completeness: the BVH must reach every leaf whose own test reports a hit.

use crate::physics3d::{Box3, ColliderDesc, ColliderGroup, QueryService, RapierQueries, Segment};
use glam::DVec3;

const DECK: ColliderGroup = ColliderGroup(1);

fn owned(hit: Option<crate::physics3d::SegmentHit<'_>>) -> Option<(String, u64)> {
    hit.map(|hit| (hit.id.to_owned(), hit.fraction.to_bits()))
}

fn assert_complete(queries: &RapierQueries, segment: Segment, context: &str) {
    assert_eq!(
        owned(queries.cast_segment(DECK, segment).unwrap()),
        owned(queries.cast_without_bvh(DECK, segment)),
        "{context}"
    );
}

#[test]
fn tiny_box_at_large_coordinate_is_hit_from_its_corner() {
    let top = 2.0_f64.powi(40);
    let step = 2.0_f64.powi(-13);
    let shape = Box3::try_from_min_max(
        DVec3::new(top - step, top - step, 0.0),
        DVec3::new(top, top, 1.0),
    )
    .unwrap();
    let mut queries = RapierQueries::new();
    queries
        .replace_group(
            DECK,
            vec![ColliderDesc {
                id: "speck".into(),
                shape,
            }],
        )
        .unwrap();
    let segment = Segment::try_new(
        DVec3::new(top, top - step, 0.5),
        DVec3::new(top - step, top, 0.5),
    )
    .unwrap();
    let hit = queries.cast_segment(DECK, segment).unwrap();
    assert_eq!(
        hit.map(|hit| (hit.id, hit.fraction.to_bits())),
        Some(("speck", 0.5_f64.to_bits()))
    );
}

/// The `SplitMix64` generator, so the generated cases are the same on every run and platform.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    /// A coordinate of magnitude 2^e for a random e in 10..=40, with a random sign and mantissa.
    fn coordinate(&mut self) -> f64 {
        let exponent = 10 + i32::try_from(self.below(31)).expect("below 31");
        let mantissa =
            1.0 + f64::from(u32::try_from(self.below(1 << 20)).expect("20 bits")) / 1_048_576.0;
        let sign = if self.below(2) == 0 { 1.0 } else { -1.0 };
        (sign * mantissa * 2.0_f64.powi(exponent)).clamp(-2.0_f64.powi(40), 2.0_f64.powi(40))
    }

    /// `x` moved by a random number of ulps in -limit..=limit.
    fn nudge(&mut self, mut x: f64, limit: u64) -> f64 {
        let steps = self.below(2 * limit + 1);
        for _ in 0..steps.min(limit) {
            x = x.next_down();
        }
        for _ in limit..steps {
            x = x.next_up();
        }
        x
    }
}

fn speck(rng: &mut Rng, base: DVec3) -> Box3 {
    let mut max = base;
    for axis in 0..3 {
        for _ in 0..rng.below(4) {
            max[axis] = max[axis].next_up();
        }
    }
    let min = base.min(max);
    let max = base.max(max);
    let clamp = DVec3::splat(2.0_f64.powi(40));
    Box3::try_from_min_max(min.clamp(-clamp, clamp), max.clamp(-clamp, clamp)).unwrap()
}

#[test]
fn bvh_finds_every_leaf_hit_for_tiny_boxes_at_large_coordinates() {
    let mut rng = Rng(0x005e_ed0f_5711_ab0a);
    let mut compared = 0;
    for case in 0..400 {
        let base = DVec3::new(rng.coordinate(), rng.coordinate(), rng.coordinate());
        let colliders: Vec<_> = (0..6)
            .map(|i| {
                let corner = DVec3::new(
                    rng.nudge(base.x, 6),
                    rng.nudge(base.y, 6),
                    rng.nudge(base.z, 6),
                );
                ColliderDesc {
                    id: format!("speck{i}"),
                    shape: speck(&mut rng, corner),
                }
            })
            .collect();
        let mut queries = RapierQueries::new();
        queries.replace_group(DECK, colliders).unwrap();
        for _ in 0..8 {
            let start = DVec3::new(
                rng.nudge(base.x, 8),
                rng.nudge(base.y, 8),
                rng.nudge(base.z, 8),
            );
            let end = DVec3::new(
                rng.nudge(base.x, 8),
                rng.nudge(base.y, 8),
                rng.nudge(base.z, 8),
            );
            if let Ok(segment) = Segment::try_new(start, end) {
                assert_complete(&queries, segment, &format!("case {case} {start} -> {end}"));
                compared += 1;
            }
        }
    }
    assert!(compared > 2_000, "{compared}");
}
