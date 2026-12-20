//! The render state values a retained selection read, and whether a draw still reads them.
//!
//! A draw's layers are stamped with ids that are equal only when the state values selection reads
//! in them are equal. A held state read therefore needs to look a name up only in the layers whose
//! id changed since the selection was last matched: an unchanged layer above the one the value
//! came from still does not set it, and an unchanged source still gives the same value.

use std::cell::Cell;

use crate::layers::PropertyLayer;
use crate::properties::{PropertyValue, same_reading};

/// The most layers a draw's stamp covers.
pub(super) const STAMPED_LAYERS: usize = 9;

/// One render state value a selection read, and where it came from.
pub(super) struct StateRead {
    name: String,
    value: Option<PropertyValue>,
    /// The layer the value came from when the selection was last matched, highest first.
    from: Cell<Option<usize>>,
    /// Whether the name was among the state names the layers were stamped with, so an unchanged
    /// layer id says its value is unchanged.
    stamped: bool,
}

/// The layer ids of the stamp the selection was last matched with, and of this draw's.
#[derive(Clone, Copy)]
pub(super) struct StampedLayers<'a> {
    pub(super) held: &'a [u64; STAMPED_LAYERS],
    pub(super) now: &'a [u64; STAMPED_LAYERS],
}

impl StateRead {
    /// The value of `name` in `layers`, as selection read it.
    pub(super) fn read<'a>(
        name: &str,
        layers: &[&'a PropertyLayer],
        stamped: bool,
    ) -> (Self, Option<&'a PropertyValue>) {
        let found = layers
            .iter()
            .enumerate()
            .find_map(|(index, layer)| layer.values.get(name).map(|value| (index, value)));
        let read = Self {
            name: name.to_owned(),
            value: found.map(|(_, value)| value.clone()),
            from: Cell::new(found.map(|(index, _)| index)),
            stamped,
        };
        (read, found.map(|(_, value)| value))
    }

    /// Whether `layers` give the value this read held. `stamps` are the layer ids, when they say
    /// which layers are unchanged; without them every layer is looked at. On a match the source
    /// layer is updated, so the next match starts from this draw's layers.
    pub(super) fn matches(
        &self,
        layers: &[&PropertyLayer],
        stamps: Option<StampedLayers<'_>>,
        lookups: &mut usize,
    ) -> bool {
        let stamps = stamps.filter(|_| self.stamped);
        for (index, layer) in layers.iter().enumerate() {
            if self.unchanged(index, stamps) {
                if self.from.get() == Some(index) {
                    return true;
                }
                continue;
            }
            *lookups += 1;
            if let Some(value) = layer.values.get(&self.name) {
                self.from.set(Some(index));
                return same_reading(Some(value), self.value.as_ref());
            }
        }
        self.from.set(None);
        self.value.is_none()
    }

    /// Whether layer `index` is known to give this read what it gave last time.
    fn unchanged(&self, index: usize, stamps: Option<StampedLayers<'_>>) -> bool {
        let Some(StampedLayers { held, now }) = stamps else {
            return false;
        };
        // A stamp keeps the bits of float and integer values only; any other value of the source
        // is compared where it lies.
        let exact = matches!(
            self.value,
            None | Some(PropertyValue::Float(_) | PropertyValue::Int(_))
        );
        index < STAMPED_LAYERS
            && held[index] == now[index]
            && (exact || self.from.get() != Some(index))
    }
}

#[cfg(test)]
#[path = "selection_reads_test.rs"]
mod tests;
