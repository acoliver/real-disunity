//! The values by which a retained list's inputs differ from the ones it was planned with.
//!
//! A draw's constants read values from its layers: the per-draw values, the renderer's property
//! blocks, the material and the list's view. A list whose layers differ from the held ones only in
//! the values of names that its constant blocks read keeps its operation and packs those blocks
//! again. Anything else that differs, such as a texture, a buffer, a name that appears or goes, a
//! keyword or a value that picks render state, is a change of what the list draws.

use std::collections::BTreeSet;

use crate::layers::PropertyLayer;
use crate::properties::{PropertySet, PropertyValue};

use super::frame::Material;

/// The names whose values differ, by their bits, between the held layers and the frame's.
#[derive(Default)]
pub(super) struct Changed(BTreeSet<String>);

#[cfg(test)]
thread_local! {
    static LAYER_COMPARES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static MATERIAL_COMPARES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many `Changed::layer` calls this thread made since the last call.
#[cfg(test)]
pub(super) fn take_layer_compares() -> usize {
    LAYER_COMPARES.with(|count| count.replace(0))
}

/// How many `Changed::material` calls this thread made since the last call.
#[cfg(test)]
pub(super) fn take_material_compares() -> usize {
    MATERIAL_COMPARES.with(|count| count.replace(0))
}

impl Changed {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    /// Whether `now` is `held` but for the values of names set in both, which are noted.
    pub(super) fn layer(&mut self, held: &PropertyLayer, now: &PropertyLayer) -> bool {
        #[cfg(test)]
        LAYER_COMPARES.with(|count| count.set(count.get() + 1));
        held.same_bits(now)
            || (held.textures == now.textures
                && held.none_textures == now.none_textures
                && held.buffers == now.buffers
                && held.stand_ins == now.stand_ins
                && self.values(&held.values, &now.values))
    }

    /// Whether `now` is `held` but for the values its layers hold.
    pub(super) fn material(&mut self, held: &Material, now: &Material) -> bool {
        #[cfg(test)]
        MATERIAL_COMPARES.with(|count| count.set(count.get() + 1));
        held.shader == now.shader
            && held.keywords == now.keywords
            && held.render_queue == now.render_queue
            && self.layer(&held.properties, &now.properties)
            && self.layer(&held.fallback, &now.fallback)
            && self.layer(&held.below_globals, &now.below_globals)
    }

    fn values(&mut self, held: &PropertySet, now: &PropertySet) -> bool {
        let mut held_values = held.iter();
        for (name, value) in now.iter() {
            let Some((held_name, held_value)) = held_values.next() else {
                return false;
            };
            if held_name != name {
                return false;
            }
            if !held_value.same_bits(value) {
                if is_resource(held_value) || is_resource(value) {
                    return false;
                }
                self.0.insert(name.to_owned());
            }
        }
        held_values.next().is_none()
    }
}

/// A resource is bound, not packed, so a change of one is a change of what the draw binds.
fn is_resource(value: &PropertyValue) -> bool {
    matches!(value, PropertyValue::Resource(_))
}
