//! Shadow caster bounds, and the depth fit that extends a cascade toward the light over its
//! casters.
use std::collections::BinaryHeap;

use glam::{Mat4, Vec3};
use worldrunner_render_plan::SceneObject;

use super::placement::{self, BatchShape, largest_relief};
use super::{Bounds, MeshSelection};
use crate::instances::slot_bounds::{Node, SlotBounds};
use crate::instances::{InstanceHandle, Instances};
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
pub(in crate::draw) use test_hooks::caster_matrix;

/// Caster bounds of a visible shadow-casting placement, before any view's relief stretch.
pub(in crate::draw) fn caster_placement(
    instances: &Instances,
    meshes: &[MeshSelection],
    handle: InstanceHandle,
    eligible: Option<&dyn Fn(usize) -> bool>,
) -> Option<super::super::caster_edits::CasterBounds> {
    let (key, slot) = instances.location(handle).ok()?;
    let (object, visible) = instances.batches[&key].get(slot);
    if !visible || !object.casts_shadow() {
        return None;
    }
    let mesh = &meshes[key.1];
    let shape = if let Some(eligible) = eligible
        && !mesh.lod_materials(key.2).all(eligible)
    {
        let materials: Vec<_> = mesh
            .lod_materials(key.2)
            .filter(|&material| eligible(material))
            .collect();
        if materials.is_empty() {
            return None;
        }
        BatchShape::with_materials(mesh, instances, materials)
    } else {
        BatchShape::new(mesh, instances, key.2)
    };
    let mut boxes = vec![[Vec3::ZERO; 2]; shape.reliefs().len()];
    shape.fill(mesh, instances, &object, &mut boxes);
    Some(super::super::caster_edits::CasterBounds {
        bounds: placement::placement(&boxes, shape.reliefs(), 0.0),
        relief: largest_relief(shape.reliefs()),
    })
}

/// Whether an animated caster inside the light volume of `matrix` moves by a texel of a map of
/// `resolution` texels. Skinned meshes always move. A wind-bent material moves by its wind extent
/// projected onto the map's axes. Each batch's box stands in for its casters, so the answer errs
/// toward moving.
pub(in crate::draw) fn animated_reach(
    instances: &Instances,
    meshes: &[MeshSelection],
    matrix: Mat4,
    resolution: u32,
) -> bool {
    placement::refresh_all(instances, meshes);
    let rows = matrix.transpose();
    let texels_per_clip = f32::from(u16::try_from(resolution).expect("bounded resolution")) * 0.5;
    instances.batches.iter().any(|(key, batch)| {
        let skinned = instances.skin.is_skinned(key.1);
        let wind = meshes[key.1]
            .lod_materials(key.2)
            .map(|material| instances.wind_extents[material])
            .fold(Vec3::ZERO, Vec3::max);
        if !skinned && wind == Vec3::ZERO {
            return false;
        }
        let bounds = batch.bounds.read();
        let Some(root) = bounds.tree().root() else {
            return false;
        };
        let [min, max] = bounds.tree().node(root).bounds();
        let light = Bounds { min, max }.transformed_enclosing(matrix);
        let reaches = light.max.x >= -1.0
            && light.min.x <= 1.0
            && light.max.y >= -1.0
            && light.min.y <= 1.0
            && light.max.z >= 0.0
            && light.min.z <= 1.0;
        let motion = rows
            .x_axis
            .truncate()
            .abs()
            .dot(wind)
            .max(rows.y_axis.truncate().abs().dot(wind))
            * texels_per_clip;
        reaches && (skinned || motion >= 1.0)
    })
}

/// Capacity a frame's fits keep for the next frame: the search heap and the batch roots.
#[derive(Debug, Default)]
pub(in crate::draw) struct FitScratch {
    heap: BinaryHeap<Candidate>,
    roots: Vec<Root>,
}

/// The root box of one batch that holds placements.
#[derive(Debug)]
struct Root {
    batch: usize,
    bounds: Bounds,
}

impl MeshSelection {
    pub(in crate::draw) fn lod_materials(&self, base: usize) -> impl Iterator<Item = usize> {
        self.material_slots.iter().flat_map(move |slots| {
            slots.is_none().then_some(base).into_iter().chain(
                slots
                    .iter()
                    .flatten()
                    .map(|slot| slot.material().raw() as usize),
            )
        })
    }
}

/// Every batch's casters, borrowed once to fit any number of receivers, as the cascades of a
/// frame do. Placements and bounds do not change while the scan is held, which keeps the
/// batch bounds borrowed.
pub(in crate::draw) struct CasterScan<'a> {
    instances: &'a Instances,
    meshes: &'a [MeshSelection],
    scratch: &'a mut FitScratch,
    eligible: Option<&'a dyn Fn(usize) -> bool>,
    /// Made by the first fit, so a scan that fits nothing refreshes and borrows nothing.
    batches: Option<Batches<'a>>,
}

/// The batches of one scan and the box that encloses every root.
struct Batches<'a> {
    casters: Vec<Casters<'a>>,
    all: Option<Bounds>,
}

impl<'a> CasterScan<'a> {
    pub(in crate::draw) fn new(
        instances: &'a Instances,
        meshes: &'a [MeshSelection],
        scratch: &'a mut FitScratch,
        eligible: Option<&'a dyn Fn(usize) -> bool>,
    ) -> Self {
        Self {
            instances,
            meshes,
            scratch,
            eligible,
            batches: None,
        }
    }

    /// Extend only the toward-light depth end of the authored receiver volume.
    /// XY coverage and its far end stay fixed. Casters beyond the original near
    /// plane must also fit the depth projection, not merely survive CPU culling.
    pub(in crate::draw) fn matrix(&mut self, terrain: Option<Bounds>, receiver: Mat4) -> Mat4 {
        let (instances, meshes, eligible) = (self.instances, self.meshes, self.eligible);
        let FitScratch { heap, roots } = &mut *self.scratch;
        let batches = self.batches.get_or_insert_with(|| {
            placement::refresh_all(instances, meshes);
            let casters: Vec<_> = instances
                .batches
                .iter()
                .filter_map(|(key, batch)| {
                    let mesh = &meshes[key.1];
                    let filtered = if let Some(eligible) = eligible
                        && !mesh.lod_materials(key.2).all(eligible)
                    {
                        let mut materials: Vec<_> = mesh
                            .lod_materials(key.2)
                            .filter(|&material| eligible(material))
                            .collect();
                        if materials.is_empty() {
                            return None;
                        }
                        materials.sort_unstable();
                        materials.dedup();
                        Some(FilteredBounds {
                            mesh,
                            instances,
                            shape: BatchShape::with_materials(mesh, instances, materials),
                        })
                    } else {
                        None
                    };
                    Some(Casters {
                        placements: batch.slots(),
                        bounds: batch.bounds.read(),
                        filtered,
                    })
                })
                .collect();
            let all = collect_roots(&casters, roots);
            Batches { casters, all }
        });
        let near = fit_near(
            &batches.casters,
            roots,
            batches.all,
            receiver,
            terrain.map_or(0.0, |bounds| caster_near(bounds, receiver)),
            heap,
        );
        let scale = (1.0 - near).recip();
        let mut remap = Mat4::IDENTITY;
        remap.z_axis.z = scale;
        remap.w_axis.z = -near * scale;
        remap * receiver
    }
}

/// Fills `roots` with the root box of every batch that holds placements, and returns the box
/// enclosing all of them.
fn collect_roots(casters: &[Casters<'_>], roots: &mut Vec<Root>) -> Option<Bounds> {
    roots.clear();
    let mut all: Option<Bounds> = None;
    for (batch, casters) in casters.iter().enumerate() {
        let tree = casters.bounds.tree();
        if let Some(root) = tree.root() {
            let [min, max] = tree.node(root).bounds();
            let bounds = Bounds { min, max };
            all = Some(all.map_or(bounds, |all| placement::union(all, bounds)));
            roots.push(Root { batch, bounds });
        }
    }
    all
}

/// One batch's placements and refreshed bounds.
struct Casters<'a> {
    placements: &'a [Option<(SceneObject, bool)>],
    bounds: parking_lot::RwLockReadGuard<'a, SlotBounds>,
    filtered: Option<FilteredBounds<'a>>,
}

struct FilteredBounds<'a> {
    mesh: &'a MeshSelection,
    instances: &'a Instances,
    shape: BatchShape,
}

impl FilteredBounds<'_> {
    fn placement(&self, object: &SceneObject) -> Bounds {
        let mut boxes = vec![[Vec3::ZERO; 2]; self.shape.reliefs().len()];
        self.shape
            .fill(self.mesh, self.instances, object, &mut boxes);
        placement::placement(&boxes, self.shape.reliefs(), 0.0)
    }
}

impl Casters<'_> {
    /// The receiver depth `slot` reaches toward the light, when it is a visible caster.
    fn near(&self, slot: usize, receiver: Mat4) -> Option<f32> {
        let (object, visible) = self.placements[slot]?;
        (visible && object.casts_shadow()).then(|| {
            let bounds = self.filtered.as_ref().map_or_else(
                || placement::placement(self.bounds.boxes(slot), self.bounds.reliefs(), 0.0),
                |filtered| filtered.placement(&object),
            );
            caster_near(bounds, receiver)
        })
    }
}

/// A tree node waiting to be examined, ordered so the node reaching furthest toward the
/// light comes first and the fit converges early.
#[derive(Debug)]
struct Candidate {
    light: Bounds,
    batch: usize,
    node: usize,
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Candidate {}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // `BinaryHeap` pops the greatest, so the lowest depth must compare greatest.
        other
            .light
            .min
            .z
            .total_cmp(&self.light.min.z)
            .then(other.batch.cmp(&self.batch))
            .then(other.node.cmp(&self.node))
    }
}

/// Whether no caster inside a node with this enclosing light-space box can change `near`.
/// Casters outside the receiver's XY square or wholly beyond its near plane contribute
/// `+0.0`; casters no nearer than a negative `near` contribute at least `near`.
fn settled(light: Bounds, near: f32) -> bool {
    let zero = light.max.x < -1.0
        || light.min.x > 1.0
        || light.max.y < -1.0
        || light.min.y > 1.0
        || light.min.z > 0.0;
    (zero && !is_negative_zero(near)) || (near < 0.0 && light.min.z >= near)
}

fn is_negative_zero(value: f32) -> bool {
    value.to_bits() == (-0.0_f32).to_bits()
}

/// The minimum of `start` and every caster's reach, visiting nodes nearest the light first and
/// skipping nodes that cannot lower it. A negative minimum is unique whatever the order. A zero
/// minimum after a `-0.0` reach takes its sign from the order of `f32::min` calls, so that case
/// repeats the scan in batch and slot order.
fn fit_near(
    casters: &[Casters<'_>],
    roots: &[Root],
    all: Option<Bounds>,
    receiver: Mat4,
    start: f32,
    heap: &mut BinaryHeap<Candidate>,
) -> f32 {
    let mut near = start;
    let mut negative_zero = is_negative_zero(start);
    heap.clear();
    // Every caster lies inside `all`, so when `all` is settled no caster can change the fit.
    if all.is_none_or(|all| settled(all.transformed_enclosing(receiver), start)) {
        return start;
    }
    let consider =
        |heap: &mut BinaryHeap<Candidate>, near: f32, (batch, node): (usize, usize), bounds| {
            let light = Bounds::transformed_enclosing(bounds, receiver);
            if !settled(light, near) {
                heap.push(Candidate { light, batch, node });
            }
        };
    for root in roots {
        consider(heap, near, (root.batch, 0), root.bounds);
    }
    while let Some(candidate) = heap.pop() {
        if settled(candidate.light, near) {
            continue;
        }
        let batch = &casters[candidate.batch];
        let tree = batch.bounds.tree();
        match tree.node(candidate.node) {
            Node::Inner { children, .. } => {
                for child in children {
                    let [min, max] = tree.node(child).bounds();
                    consider(heap, near, (candidate.batch, child), Bounds { min, max });
                }
            }
            Node::Leaf { slots, .. } => {
                for reach in slots
                    .iter()
                    .filter_map(|&slot| batch.near(slot as usize, receiver))
                {
                    negative_zero |= is_negative_zero(reach);
                    near = near.min(reach);
                }
            }
        }
    }
    if near == 0.0 && negative_zero {
        near = casters.iter().fold(start, |near, batch| {
            (0..batch.placements.len())
                .filter_map(|slot| batch.near(slot, receiver))
                .fold(near, f32::min)
        });
    }
    near
}

pub(super) fn caster_near(bounds: Bounds, receiver: Mat4) -> f32 {
    let bounds = bounds.transformed(receiver);
    if bounds.min.x <= 1.0
        && bounds.max.x >= -1.0
        && bounds.min.y <= 1.0
        && bounds.max.y >= -1.0
        && bounds.min.z <= 1.0
    {
        bounds.min.z.min(0.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_plan::{MaterialHandle, MeshHandle, SceneTransform};

    /// One batch whose casters have exactly `boxes` as bounds.
    fn batch(boxes: &[[Vec3; 2]]) -> TestBatch {
        let transform = SceneTransform::IDENTITY;
        let object = SceneObject::new(
            transform,
            MeshHandle::from_raw(0),
            MaterialHandle::from_raw(0),
        );
        let mut bounds = SlotBounds::default();
        let mut next = boxes.iter();
        bounds.refresh(
            &[0.0_f32.to_bits()],
            &crate::instances::slot_bounds::Shape::default(),
            &vec![Some(transform); boxes.len()],
            |_, stored, _| stored[0] = *next.next().unwrap(),
        );
        (
            vec![Some((object, true)); boxes.len()],
            parking_lot::RwLock::new(bounds),
        )
    }

    type TestBatch = (
        Vec<Option<(SceneObject, bool)>>,
        parking_lot::RwLock<SlotBounds>,
    );

    fn casters_of<'a>(batches: &[&'a TestBatch]) -> Vec<Casters<'a>> {
        batches
            .iter()
            .map(|&(placements, bounds)| Casters {
                placements,
                bounds: bounds.read(),
                filtered: None,
            })
            .collect()
    }

    fn fit(casters: &[Casters<'_>], receiver: Mat4, start: f32) -> f32 {
        let mut roots = Vec::new();
        let all = collect_roots(casters, &mut roots);
        fit_near(
            casters,
            &roots,
            all,
            receiver,
            start,
            &mut BinaryHeap::new(),
        )
    }

    #[test]
    fn a_zero_fit_takes_the_sign_the_slot_order_scan_gives() {
        let mut receiver = Mat4::IDENTITY;
        receiver.w_axis.z = -0.0;
        // Reaches exactly -0.0 in light depth, then +0.0 outside the square and in front.
        let at_zero = Vec3::new(-0.5, -0.5, -0.0);
        let first = batch(&[[at_zero, at_zero], [Vec3::splat(5.0), Vec3::splat(6.0)]]);
        let second = batch(&[[Vec3::new(0.4, 0.4, 0.5), Vec3::new(0.6, 0.6, 0.7)]]);
        assert!(is_negative_zero(
            Bounds {
                min: at_zero,
                max: at_zero
            }
            .transformed(receiver)
            .min
            .z
        ));
        let casters = casters_of(&[&first, &second]);
        let scan = casters.iter().fold(0.0_f32, |near, batch| {
            (0..batch.placements.len())
                .filter_map(|slot| batch.near(slot, receiver))
                .fold(near, f32::min)
        });
        for start in [0.0, -0.0] {
            let expected = casters.iter().fold(start, |near, batch| {
                (0..batch.placements.len())
                    .filter_map(|slot| batch.near(slot, receiver))
                    .fold(near, f32::min)
            });
            assert_eq!(fit(&casters, receiver, start).to_bits(), expected.to_bits());
        }
        assert_eq!(scan.abs().to_bits(), 0.0_f32.to_bits());
        // A negative reach anywhere decides the fit whatever the order.
        let deep = batch(&[[Vec3::new(0.0, 0.0, -2.0), Vec3::new(0.1, 0.1, 0.5)]]);
        let casters = casters_of(&[&first, &second, &deep]);
        assert_eq!(fit(&casters, receiver, 0.0).to_bits(), (-2.0_f32).to_bits());
    }

    #[test]
    fn a_negative_zero_start_survives_casters_that_all_reach_positive_zero() {
        let mut receiver = Mat4::IDENTITY;
        receiver.w_axis.z = -0.0;
        // Wholly outside the receiver's XY square, so every reach is +0.0.
        let outside = batch(&[[Vec3::splat(5.0), Vec3::splat(6.0)]]);
        let casters = casters_of(&[&outside]);
        for start in [0.0, -0.0] {
            let expected = casters.iter().fold(start, |near, batch| {
                (0..batch.placements.len())
                    .filter_map(|slot| batch.near(slot, receiver))
                    .fold(near, f32::min)
            });
            assert_eq!(fit(&casters, receiver, start).to_bits(), expected.to_bits());
        }
    }
}
