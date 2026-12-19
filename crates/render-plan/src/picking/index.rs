//! Bounding-volume hierarchy over placement world bounds, for repeated picks.
use super::{ObjectId, PickHit, Ray, ray_bounds_entry, unit_ray};
use crate::{RenderScene, SceneObject};
use glam::DVec3;
use worldrunner_camera::ScreenRay;

/// Placements per leaf. A leaf's entries are tested one by one, so small leaves keep the
/// per-placement work close to the number of boxes the ray actually crosses.
const LEAF_SIZE: usize = 4;
/// Median splits halve the entry count, so depth stays under 64 for any `usize` count.
const STACK_DEPTH: usize = 64;
/// A subtree is skipped only when its entry distance exceeds the best hit by more than this
/// relative margin. The margin absorbs rounding between a box face and a triangle on it, so an
/// exact distance tie is never pruned and still resolves by `ObjectId`, then triangle.
const PRUNE_MARGIN: f64 = 1e-9;

/// Bounds tests a query performed, counting inner nodes and placements alike.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PickWork {
    pub bounds_tests: usize,
}

/// Bounding-volume hierarchy over a fixed set of placements in one scene.
///
/// The index stores each placement's world AABB, computed by the same function the
/// per-placement query uses. Build it once per placement set and reuse it; any added, moved
/// or removed placement needs a new index. Query it only against the scene it was built from.
pub struct PickIndex {
    nodes: Vec<Node>,
    entries: Vec<Entry>,
}

#[derive(Clone, Copy)]
struct Entry {
    id: ObjectId,
    object: SceneObject,
    minimum: DVec3,
    maximum: DVec3,
}

/// A leaf (`count > 0`) owns `entries[first..first + count]`. An inner node's left child
/// follows it directly and `first` is the right child.
#[derive(Clone, Copy)]
struct Node {
    minimum: DVec3,
    maximum: DVec3,
    first: usize,
    count: usize,
}

impl PickIndex {
    /// Indexes `objects` against `scene`'s mesh tables.
    pub fn new(
        scene: &RenderScene,
        objects: impl IntoIterator<Item = (ObjectId, SceneObject)>,
    ) -> Self {
        let mut entries: Vec<Entry> = objects
            .into_iter()
            .map(|(id, object)| {
                let (minimum, maximum) = scene.world_bounds(object);
                Entry {
                    id,
                    object,
                    minimum,
                    maximum,
                }
            })
            .collect();
        let mut nodes = Vec::with_capacity(entries.len() / 2 + 1);
        if !entries.is_empty() {
            build(&mut nodes, &mut entries, 0);
        }
        Self { nodes, entries }
    }

    /// Number of indexed placements.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Appends the subtree over `entries` (which start at `offset` in the final order) and
/// returns its node index.
fn build(nodes: &mut Vec<Node>, entries: &mut [Entry], offset: usize) -> usize {
    let (minimum, maximum) = entries.iter().fold(
        (DVec3::INFINITY, DVec3::NEG_INFINITY),
        |(low, high), entry| (low.min(entry.minimum), high.max(entry.maximum)),
    );
    let index = nodes.len();
    if entries.len() <= LEAF_SIZE {
        nodes.push(Node {
            minimum,
            maximum,
            first: offset,
            count: entries.len(),
        });
        return index;
    }
    nodes.push(Node {
        minimum,
        maximum,
        first: 0,
        count: 0,
    });
    let spread = maximum - minimum;
    let axis = if spread.x >= spread.y && spread.x >= spread.z {
        0
    } else if spread.y >= spread.z {
        1
    } else {
        2
    };
    let middle = entries.len() / 2;
    entries.select_nth_unstable_by(middle, |a, b| {
        (a.minimum[axis] + a.maximum[axis]).total_cmp(&(b.minimum[axis] + b.maximum[axis]))
    });
    let (left, right) = entries.split_at_mut(middle);
    build(nodes, left, offset);
    nodes[index].first = build(nodes, right, offset + middle);
    index
}

impl RenderScene {
    /// Same result as [`RenderScene::pick`] over the objects `index` was built from, without
    /// visiting placements the ray cannot reach.
    ///
    /// `include` is consulted only for placements whose world bounds the ray enters, so a
    /// complete miss never calls it. Exact ties, sidedness, mirrored transforms and
    /// barycentrics are decided by the same triangle test as `pick`.
    pub fn pick_indexed(
        &self,
        ray: ScreenRay,
        index: &PickIndex,
        include: impl FnMut(ObjectId) -> bool,
    ) -> Option<PickHit> {
        self.pick_indexed_measured(ray, index, include).0
    }

    /// [`RenderScene::pick_indexed`] plus the bounds tests it performed.
    pub fn pick_indexed_measured(
        &self,
        ray: ScreenRay,
        index: &PickIndex,
        mut include: impl FnMut(ObjectId) -> bool,
    ) -> (Option<PickHit>, PickWork) {
        let mut work = PickWork::default();
        let mut nearest = None;
        let Some(ray) = unit_ray(ray) else {
            return (nearest, work);
        };
        let Some(root) = index.nodes.first() else {
            return (nearest, work);
        };
        work.bounds_tests += 1;
        let Some(entry) = ray_bounds_entry(ray, root.minimum, root.maximum) else {
            return (nearest, work);
        };
        let mut stack = [(0_usize, 0.0_f64); STACK_DEPTH];
        stack[0] = (0, entry);
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let (at, near) = stack[depth];
            if beyond(near, nearest) {
                continue;
            }
            let node = index.nodes[at];
            if node.count > 0 {
                let entries = &index.entries[node.first..node.first + node.count];
                self.pick_leaf(ray, entries, &mut include, &mut nearest, &mut work);
            } else {
                depth = push_children(index, ray, at, &mut stack, depth, &mut work);
            }
        }
        (nearest, work)
    }

    fn pick_leaf(
        &self,
        ray: Ray,
        entries: &[Entry],
        include: &mut impl FnMut(ObjectId) -> bool,
        nearest: &mut Option<PickHit>,
        work: &mut PickWork,
    ) {
        for entry in entries {
            work.bounds_tests += 1;
            let near = ray_bounds_entry(ray, entry.minimum, entry.maximum);
            if near.is_some_and(|near| !beyond(near, *nearest)) && include(entry.id) {
                self.pick_triangles(ray, entry.id, entry.object, nearest);
            }
        }
    }
}

/// Pushes the children of node `at` that the ray enters, nearer one last so it is visited
/// first. Returns the new stack depth.
fn push_children(
    index: &PickIndex,
    ray: Ray,
    at: usize,
    stack: &mut [(usize, f64); STACK_DEPTH],
    mut depth: usize,
    work: &mut PickWork,
) -> usize {
    work.bounds_tests += 2;
    let mut children = [at + 1, index.nodes[at].first].map(|child| {
        let bounds = index.nodes[child];
        ray_bounds_entry(ray, bounds.minimum, bounds.maximum).map(|near| (child, near))
    });
    if let [Some(a), Some(b)] = children
        && a.1 < b.1
    {
        children.swap(0, 1);
    }
    for (child, near) in children.into_iter().flatten() {
        stack[depth] = (child, near);
        depth += 1;
    }
    depth
}

fn beyond(near: f64, nearest: Option<PickHit>) -> bool {
    nearest
        .is_some_and(|hit| near > hit.distance_meters + PRUNE_MARGIN * (1.0 + hit.distance_meters))
}
