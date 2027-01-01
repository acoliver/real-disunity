//! The order a drawing list puts its draws in.

use std::cmp::Ordering;

use glam::Vec3;
use worldrunner_world_simulation::graphics::{RendererMesh, RendererView};

use super::{Candidate, origin_of};

/// The bit of a list's sorting that orders by sorting layer.
pub(super) const SORT_BY_LAYER: u32 = 1;

/// The point whose distance from the camera a list compares for `view`'s draws.
pub(super) fn sort_origin(view: &RendererView, by_layer: bool) -> Vec3 {
    match (view.group_origin, &view.mesh) {
        (Some(group), _) if by_layer => Vec3::from_array(group),
        (_, RendererMesh::Generated { sort_origin, .. }) => Vec3::from_array(*sort_origin),
        (_, RendererMesh::Asset(_)) => origin_of(view),
    }
}

/// Orders the candidates by the sorting bits of a list: bit 2 by render queue; within a queue,
/// bit 1 by sorting layer and order, lower first, a grouped renderer using its outermost group's;
/// then bit 4 back to front or else bit 8 front to back by distance from the camera plus the
/// renderer's sorting fudge; then, with bit 1 again, by the rest of the sorting-group path and the renderer's own layer and order.
/// A list with bit 1 measures every member of a group at the outermost group's object, so the
/// group moves as one. Leaves that share a sorting canvas share its distance key and retain
/// hierarchy order, including stencil producers before children. The world keeps a renderer's
/// sorting layer as its id, so layers are ordered by id. The other bits (state grouping, canvas
/// order and priority) name keys a renderer here does not have. Equal keys keep the culling order.
pub(super) fn sort(candidates: &mut [Candidate], sorting: u32) {
    let by_layer = sorting & SORT_BY_LAYER != 0;
    let by_queue = sorting & 2 != 0;
    let back_to_front = sorting & 4 != 0;
    let front_to_back = sorting & 8 != 0 && !back_to_front;
    candidates.sort_by(|a, b| {
        when(by_queue, || a.queue.cmp(&b.queue))
            .then_with(|| {
                when(by_layer, || {
                    a.sorting.outermost().cmp(&b.sorting.outermost())
                })
            })
            .then_with(|| when(back_to_front, || b.distance.total_cmp(&a.distance)))
            .then_with(|| when(front_to_back, || a.distance.total_cmp(&b.distance)))
            .then_with(|| when(by_layer, || a.sorting.cmp(&b.sorting)))
    });
}

/// The comparison for a sorting bit the list set, and a tie for one it did not.
fn when(set: bool, compare: impl FnOnce() -> Ordering) -> Ordering {
    if set { compare() } else { Ordering::Equal }
}
