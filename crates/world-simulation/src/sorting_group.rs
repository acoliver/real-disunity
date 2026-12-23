//! The sorting group of an object: its renderers and its descendants' renderers sort together
//! as one unit under the group's layer and order. A renderer list that sorts by distance places
//! equal orders by the distance of the outermost group's object. What still ties uses stable
//! component order: ungrouped renderers precede groups, and groups use component-handle order.

use std::cmp::Ordering;
use std::sync::Arc;

use crate::presentation::dirty_owners::owner_components;
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, World, WorldError};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct GroupLevel {
    layer: i32,
    order: i32,
    group: Option<ComponentHandle>,
}

/// A renderer's effective group path and own painter order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawSortKey {
    groups: Option<Arc<[GroupLevel]>>,
    own: GroupLevel,
}

impl DrawSortKey {
    pub fn ungrouped(layer: i32, order: i32) -> Self {
        Self::new(Vec::new(), layer, order)
    }

    fn new(groups: Vec<GroupLevel>, layer: i32, order: i32) -> Self {
        Self {
            groups: (!groups.is_empty()).then(|| Arc::from(groups)),
            own: GroupLevel {
                layer,
                order,
                group: None,
            },
        }
    }

    /// The layer and order that place the renderer among those outside its groups: those of its
    /// outermost group, or its own when it has none.
    #[must_use]
    pub fn outermost(&self) -> (i32, i32) {
        let outer = self.groups.as_deref().and_then(<[GroupLevel]>::first);
        let level = outer.unwrap_or(&self.own);
        (level.layer, level.order)
    }
}

impl Ord for DrawSortKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.groups
            .as_deref()
            .unwrap_or_default()
            .iter()
            .chain(std::iter::once(&self.own))
            .cmp(
                other
                    .groups
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .chain(std::iter::once(&other.own)),
            )
    }
}

impl PartialOrd for DrawSortKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl World {
    pub(crate) fn draw_sort_key(
        &self,
        object: ObjectHandle,
        layer: i32,
        order: i32,
    ) -> Result<DrawSortKey, WorldError> {
        self.grouped_sort_key(object, layer, order)
            .map(|(key, _)| key)
    }

    /// The sort key, and the object holding the outermost effective group when there is one.
    pub(crate) fn grouped_sort_key(
        &self,
        object: ObjectHandle,
        layer: i32,
        order: i32,
    ) -> Result<(DrawSortKey, Option<ObjectHandle>), WorldError> {
        let mut groups = Vec::new();
        let mut outermost = None;
        let mut current = Some(object);
        while let Some(handle) = current {
            let candidate =
                owner_components(self, handle).find_map(|component| match component.desc {
                    ComponentDesc::SortingGroup(group)
                        if group.enabled
                            && !self.lifetime.components.contains(&component.handle) =>
                    {
                        Some((component.handle, group))
                    }
                    _ => None,
                });
            if let Some((group_handle, group)) = candidate
                && self.active_in_hierarchy(handle)?
            {
                groups.push(GroupLevel {
                    layer: group.sorting_layer,
                    order: group.sorting_order,
                    group: Some(group_handle),
                });
                outermost = Some(handle);
                if group.sort_at_root {
                    break;
                }
            }
            current = self.parent(handle)?;
        }
        groups.reverse();
        Ok((DrawSortKey::new(groups, layer, order), outermost))
    }
}

/// The settings of a sorting group. Sorting layer 0 is the only layer the engine registers.
/// The order is stored as given, like a renderer's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortingGroup {
    pub enabled: bool,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    /// Sorts the group against the other groups at the root of the hierarchy instead of its
    /// parent group.
    pub sort_at_root: bool,
}

impl Default for SortingGroup {
    fn default() -> Self {
        Self {
            enabled: true,
            sorting_layer: 0,
            sorting_order: 0,
            sort_at_root: false,
        }
    }
}
