//! The query service on Rapier. No Rapier, parry or nalgebra type leaves this module.

use super::{ColliderDesc, ColliderGroup, Physics3dError, QueryService, Segment, SegmentHit};
use glam::DVec3;
use rapier3d_f64::na::{Point3, Vector3};
use rapier3d_f64::prelude::{
    ColliderBuilder, ColliderSet, QueryFilter, QueryPipeline, Ray, RigidBodySet,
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
                // Rapier also reports a hit at exactly max_toi; the segment's end is excluded.
                if hit.time_of_impact >= 1.0 {
                    return true;
                }
                let index = usize::try_from(set.colliders[handle].user_data)
                    .expect("user_data holds the collider's index");
                let candidate = (canonical_zero(hit.time_of_impact), index);
                if nearest.is_none_or(|best| precedes(candidate, best)) {
                    nearest = Some(candidate);
                }
                true
            },
        );
        Ok(nearest.map(|(fraction, index)| SegmentHit {
            id: &set.ids[index],
            fraction,
        }))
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

/// A fresh collider set filled in argument order, so every handle and the BVH depend only on
/// the group's contents and order. Each collider's `user_data` is its index in the group.
fn build_group(colliders: Vec<ColliderDesc>) -> GroupSet {
    let mut set = ColliderSet::new();
    let mut ids = Vec::with_capacity(colliders.len());
    for (index, desc) in colliders.into_iter().enumerate() {
        let half = desc.shape.half_extents;
        set.insert(
            ColliderBuilder::cuboid(half.x, half.y, half.z)
                .translation(vector(desc.shape.center))
                .user_data(u128::try_from(index).expect("a group's index fits in u128"))
                .build(),
        );
        ids.push(desc.id);
    }
    let mut pipeline = QueryPipeline::new();
    pipeline.update(&set);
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
