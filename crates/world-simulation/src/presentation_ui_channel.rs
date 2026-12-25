//! Which world feed rows are UI-only, so a presentation consumer can rebuild just its UI.
use super::{ChangeKind, PresentationKind};
#[cfg(feature = "ui")]
use crate::ComponentDesc;
use crate::{ObjectHandle, World};

/// `Some(ChangeKind::Ui)` for a drawing change (text, colour, alpha) on an object under a
/// canvas that draws no world renderer itself. Rect, transform, activity and hierarchy changes
/// keep their channels: they can move or hide world renderers further down the hierarchy.
#[cfg(feature = "ui")]
pub(super) fn label(
    world: &World,
    object: ObjectHandle,
    kind: PresentationKind,
) -> Option<ChangeKind> {
    (kind == PresentationKind::Render && under_canvas(world, object) && !draws_world(world, object))
        .then_some(ChangeKind::Ui)
}

#[cfg(not(feature = "ui"))]
pub(super) fn label(_: &World, _: ObjectHandle, _: PresentationKind) -> Option<ChangeKind> {
    None
}

/// A canvas on the object or any ancestor, which is how UI extraction decides membership.
#[cfg(feature = "ui")]
fn under_canvas(world: &World, object: ObjectHandle) -> bool {
    let mut current = Some(object);
    while let Some(node) = current {
        if has_component(world, node, |desc| matches!(desc, ComponentDesc::Canvas(_))) {
            return true;
        }
        current = world.parent(node).ok().flatten();
    }
    false
}

/// Whether the object itself draws through a world renderer.
#[cfg(feature = "ui")]
fn draws_world(world: &World, object: ObjectHandle) -> bool {
    has_component(world, object, |desc| {
        matches!(
            desc,
            ComponentDesc::Sprite(_)
                | ComponentDesc::MeshRenderer(_)
                | ComponentDesc::Renderer { .. }
                | ComponentDesc::SortingGroup(_)
                | ComponentDesc::Tilemap(_)
        )
    })
}

#[cfg(feature = "ui")]
fn has_component(
    world: &World,
    object: ObjectHandle,
    matches: impl Fn(&ComponentDesc) -> bool,
) -> bool {
    world.live_object(object).is_ok_and(|node| {
        node.components.iter().any(|handle| {
            world
                .component_store()
                .get(handle.0)
                .is_some_and(|component| matches(&component.desc))
        })
    })
}
