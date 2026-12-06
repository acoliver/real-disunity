use rustc_hash::{FxHashMap, FxHashSet};

use crate::{ObjectHandle, World, WorldError};

/// Rank just the ancestry of the selected renderers. A depth-first traversal of this
/// pruned hierarchy has the same relative order as walking the full world: roots are
/// in arena slot order and children in handle order. Detached unpublished roots, like
/// roots missing from the published-object walk, do not get ranks.
pub(super) fn renderer_hierarchy_order(
    world: &World,
    owners: impl Iterator<Item = ObjectHandle>,
) -> Result<FxHashMap<ObjectHandle, usize>, WorldError> {
    let mut edges = FxHashMap::<Option<ObjectHandle>, Vec<ObjectHandle>>::default();
    let mut linked = FxHashSet::default();
    for owner in owners {
        let mut current = Some(owner);
        while let Some(node) = current.filter(|&node| linked.insert(node)) {
            let parent = world.parent(node)?;
            if parent.is_some() || !world.is_unpublished(node) {
                edges.entry(parent).or_default().push(node);
            }
            current = parent;
        }
    }
    let mut order = FxHashMap::default();
    let mut pending = Vec::new();
    push_reversed(&mut pending, edges.remove(&None));
    while let Some(node) = pending.pop() {
        order.insert(node, order.len());
        push_reversed(&mut pending, edges.remove(&Some(node)));
    }
    Ok(order)
}

fn push_reversed(pending: &mut Vec<ObjectHandle>, children: Option<Vec<ObjectHandle>>) {
    if let Some(mut children) = children {
        children.sort_unstable();
        pending.extend(children.into_iter().rev());
    }
}
