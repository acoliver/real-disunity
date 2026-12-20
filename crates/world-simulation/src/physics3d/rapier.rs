//! The query service on Rapier. No Rapier, parry or nalgebra type leaves this module.

use super::{
    Box3, COORDINATE_LIMIT, ColliderDesc, ColliderGroup, Physics3dError, QueryService, Segment,
    SegmentHit,
};
use glam::DVec3;
use rapier3d_f64::na::{Point3, Vector3};
use rapier3d_f64::parry::bounding_volume::Aabb;
use rapier3d_f64::prelude::{
    Collider, ColliderBuilder, ColliderSet, QueryFilter, QueryPipeline, Ray, RigidBodySet,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

/// The engine's query service. Each group holds its own Rapier collider set and query
/// pipeline, rebuilt from scratch whenever the group is replaced.
#[derive(Default)]
pub struct RapierQueries {
    groups: BTreeMap<ColliderGroup, GroupSet>,
    /// Rapier's ray query takes a body set; colliders here have no parent body.
    bodies: RigidBodySet,
}

struct GroupSet {
    ids: Vec<String>,
    colliders: ColliderSet,
    pipeline: QueryPipeline,
}

impl RapierQueries {
    pub fn new() -> Self {
        Self::default()
    }
}

impl QueryService for RapierQueries {
    fn replace_group(
        &mut self,
        group: ColliderGroup,
        colliders: Vec<ColliderDesc>,
    ) -> Result<(), Physics3dError> {
        check_unique_ids(group, &colliders)?;
        self.groups.insert(group, build_group(colliders));
        Ok(())
    }

    fn cast_segment(
        &self,
        group: ColliderGroup,
        segment: Segment,
    ) -> Result<Option<SegmentHit<'_>>, Physics3dError> {
        let set = self
            .groups
            .get(&group)
            .ok_or(Physics3dError::UnknownGroup(group))?;
        let ray = Ray::new(point(segment.start), vector(segment.delta));
        let mut nearest: Option<(f64, usize)> = None;
        set.pipeline.intersections_with_ray(
            &self.bodies,
            &set.colliders,
            &ray,
            1.0,
            true,
            QueryFilter::default(),
            |handle, hit| {
                fold_hit(&mut nearest, &set.colliders[handle], hit.time_of_impact);
                true
            },
        );
        Ok(set.hit(nearest))
    }
}

impl GroupSet {
    fn hit(&self, nearest: Option<(f64, usize)>) -> Option<SegmentHit<'_>> {
        nearest.map(|(fraction, index)| SegmentHit {
            id: &self.ids[index],
            fraction,
        })
    }
}

#[cfg(test)]
impl RapierQueries {
    /// The nearest hit by running Rapier's own leaf test on every collider, without the BVH.
    pub(super) fn cast_without_bvh(
        &self,
        group: ColliderGroup,
        segment: Segment,
    ) -> Option<SegmentHit<'_>> {
        let set = &self.groups[&group];
        let ray = Ray::new(point(segment.start), vector(segment.delta));
        let mut nearest = None;
        for (_, collider) in set.colliders.iter() {
            if let Some(hit) =
                collider
                    .shape()
                    .cast_ray_and_get_normal(collider.position(), &ray, 1.0, true)
            {
                fold_hit(&mut nearest, collider, hit.time_of_impact);
            }
        }
        set.hit(nearest)
    }
}

/// Folds one reported hit into the running nearest `(fraction, index)`. Rapier also reports a
/// hit at exactly `max_toi`; the segment's end is excluded.
fn fold_hit(nearest: &mut Option<(f64, usize)>, collider: &Collider, time: f64) {
    if time >= 1.0 {
        return;
    }
    let index = usize::try_from(collider.user_data).expect("user_data holds the collider's index");
    let candidate = (canonical_zero(time), index);
    if nearest.is_none_or(|best| precedes(candidate, best)) {
        *nearest = Some(candidate);
    }
}

/// Parry reports -0.0 when the start lies on a box's max face and the segment moves inward
/// on that axis. Under `total_cmp` that would sort before a +0.0 hit, so both zeros become
/// +0.0 and ties at the start go to the earlier collider.
fn canonical_zero(time: f64) -> f64 {
    if time == 0.0 { 0.0 } else { time }
}

/// Orders hits by fraction, then by the collider's position in the group, so the result
/// does not depend on the order Rapier visits colliders in.
fn precedes((fraction, index): (f64, usize), (best_fraction, best_index): (f64, usize)) -> bool {
    match fraction.total_cmp(&best_fraction) {
        Ordering::Less => true,
        Ordering::Equal => index < best_index,
        Ordering::Greater => false,
    }
}

fn check_unique_ids(
    group: ColliderGroup,
    colliders: &[ColliderDesc],
) -> Result<(), Physics3dError> {
    let mut seen = HashSet::with_capacity(colliders.len());
    for collider in colliders {
        if !seen.insert(collider.id.as_str()) {
            return Err(Physics3dError::DuplicateId {
                group,
                id: collider.id.clone(),
            });
        }
    }
    Ok(())
}

/// Absolute outward margin of every BVH node box, in metres: `4 * EPSILON * COORDINATE_LIMIT`,
/// exactly 2^-10. It exceeds the at most `3 * EPSILON * COORDINATE_LIMIT` by which rounding can
/// move the leaf test's numerators relative to the node test's, so a node box always contains
/// every segment position its leaf accepts. Rapier's default node boxes are widened only in
/// proportion to each box's extent, which is zero for a box a few ulps wide at a large
/// coordinate.
const NODE_MARGIN: f64 = 4.0 * f64::EPSILON * COORDINATE_LIMIT;

fn node_aabb(shape: &Box3) -> Aabb {
    let margin = DVec3::splat(NODE_MARGIN);
    let lo = (shape.center - shape.half_extents) - margin;
    let hi = (shape.center + shape.half_extents) + margin;
    Aabb::new(point(lo), point(hi))
}

/// A fresh collider set filled in argument order, so every handle and the BVH depend only on
/// the group's contents and order. Each collider's `user_data` is its index in the group, and
/// the BVH is built from the conservative node boxes rather than Rapier's own.
fn build_group(colliders: Vec<ColliderDesc>) -> GroupSet {
    let mut set = ColliderSet::new();
    let mut ids = Vec::with_capacity(colliders.len());
    let mut leaves = Vec::with_capacity(colliders.len());
    for (index, desc) in colliders.into_iter().enumerate() {
        let half = desc.shape.half_extents;
        let handle = set.insert(
            ColliderBuilder::cuboid(half.x, half.y, half.z)
                .translation(vector(desc.shape.center))
                .user_data(u128::try_from(index).expect("a group's index fits in u128"))
                .build(),
        );
        leaves.push((handle, node_aabb(&desc.shape)));
        ids.push(desc.id);
    }
    let mut pipeline = QueryPipeline::new();
    pipeline.update_with_generator(leaves.into_iter());
    GroupSet {
        ids,
        colliders: set,
        pipeline,
    }
}

fn point(v: DVec3) -> Point3<f64> {
    Point3::new(v.x, v.y, v.z)
}

fn vector(v: DVec3) -> Vector3<f64> {
    Vector3::new(v.x, v.y, v.z)
}
