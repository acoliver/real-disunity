//! Exact selection-layer generations, shared by every draw reading the same immutable layer.

use rustc_hash::{FxHashMap, FxHasher};
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

use crate::ids::TextureId;
use crate::layers::{PropertyLayer, TextureInput};
use crate::properties::PropertyValue;
use crate::resources::BufferHandle;

use super::error::OffscreenError;
use super::frame::UndeclaredTextures;
use super::selection::TextureRevision;
use super::textures::TextureTable;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct InputStamp {
    layers: [u64; 9],
    state_names: usize,
    defaults: u64,
    dots: Option<u64>,
}

/// The previous and current build's projections. IDs are never recycled, so a retained draw
/// from an unfinished build cannot mistake a new projection for an older one.
#[derive(Default)]
pub(super) struct SelectionInputs {
    state_names: BTreeSet<String>,
    active_names: Vec<String>,
    previous: Projections,
    current: Projections,
    prepared: FxHashMap<usize, u64>,
    last_id: u64,
    defaults: [Option<(TextureId, Option<TextureRevision>)>; 3],
    default_revision: u64,
    /// How many owned projection keys were built.
    #[cfg(test)]
    keys_built: usize,
}

/// The projections a build has given ids, by the hash of their content.
type Projections = FxHashMap<u64, Vec<(Projection, u64)>>;

#[derive(Default, Hash, PartialEq, Eq)]
struct Projection {
    values: Vec<(usize, StateValue)>,
    textures: Vec<(String, TextureInput, Option<TextureRevision>)>,
    buffers: Vec<(String, BufferHandle)>,
    stand_ins: Vec<(String, String)>,
}

impl InputStamp {
    /// The ids of the draw's layers, highest first, and 0 past the last.
    pub(super) fn layer_ids(&self) -> &[u64; 9] {
        &self.layers
    }

    /// How many state names the layers were projected with.
    pub(super) fn state_names(&self) -> usize {
        self.state_names
    }
}

impl SelectionInputs {
    pub(super) fn begin(
        &mut self,
        textures: &TextureTable,
        defaults: UndeclaredTextures,
    ) -> Result<(), OffscreenError> {
        self.prepared.clear();
        std::mem::swap(&mut self.previous, &mut self.current);
        self.current.clear();
        if self.active_names.len() != self.state_names.len() {
            self.active_names = self.state_names.iter().cloned().collect();
            // The projection's numeric names belong to this schema only.
            self.previous.clear();
        }
        let revised = [defaults.d2, defaults.cube, defaults.d3]
            .map(|id| id.map(|id| (id, TextureRevision::read(textures, id))));
        if revised != self.defaults {
            self.default_revision = advance(self.default_revision)?;
            self.defaults = revised;
        }
        Ok(())
    }

    /// The names of the render state any shader reads, which only grow.
    pub(super) fn state_names(&self) -> &BTreeSet<String> {
        &self.state_names
    }

    pub(super) fn observe_state_name(&mut self, name: &str) {
        if !self.state_names.contains(name) {
            self.state_names.insert(name.to_owned());
        }
    }

    pub(super) fn stamp(
        &mut self,
        layers: &[&PropertyLayer],
        transient_first: bool,
        dots: Option<u64>,
        textures: &TextureTable,
    ) -> Result<InputStamp, OffscreenError> {
        let mut ids = [0; 9];
        assert!(
            layers.len() <= ids.len(),
            "draw layer stack exceeds the stamp"
        );
        for (index, (id, layer)) in ids.iter_mut().zip(layers).enumerate() {
            // Blits build a short-lived source overlay at the same address for many records.
            *id = if index == 0 && transient_first {
                self.project(layer, textures)?
            } else {
                let key = std::ptr::from_ref(*layer).addr();
                if let Some(&id) = self.prepared.get(&key) {
                    id
                } else {
                    let id = self.project(layer, textures)?;
                    self.prepared.insert(key, id);
                    id
                }
            };
        }
        Ok(InputStamp {
            layers: ids,
            state_names: self.active_names.len(),
            defaults: self.default_revision,
            dots,
        })
    }

    /// The id of what selection reads in `layer`. The layer's content is hashed and compared
    /// where it lies; an owned key is built only for content neither build has seen.
    fn project(
        &mut self,
        layer: &PropertyLayer,
        textures: &TextureTable,
    ) -> Result<u64, OffscreenError> {
        let view = LayerView {
            layer,
            names: &self.active_names,
            textures,
        };
        if view.is_empty() {
            return Ok(0);
        }
        let hash = view.hash();
        if let Some(id) = find(&self.current, hash, &view) {
            return Ok(id);
        }
        let projection = if let Some(held) = take(&mut self.previous, hash, &view) {
            held
        } else {
            let id = advance(self.last_id)?;
            #[cfg(test)]
            {
                self.keys_built += 1;
            }
            let owned = view.owned();
            self.last_id = id;
            (owned, id)
        };
        let id = projection.1;
        self.current.entry(hash).or_default().push(projection);
        Ok(id)
    }
}

/// The id of the projection of `view` among `projections`, if it is there.
fn find(projections: &Projections, hash: u64, view: &LayerView<'_>) -> Option<u64> {
    projections
        .get(&hash)?
        .iter()
        .find(|(projection, _)| view.is(projection))
        .map(|(_, id)| *id)
}

/// Takes the projection of `view` and its id out of `projections`, if it is there.
fn take(
    projections: &mut Projections,
    hash: u64,
    view: &LayerView<'_>,
) -> Option<(Projection, u64)> {
    let candidates = projections.get_mut(&hash)?;
    let index = candidates
        .iter()
        .position(|(projection, _)| view.is(projection))?;
    Some(candidates.swap_remove(index))
}

/// What selection reads of a layer, read where the layer lies.
struct LayerView<'a> {
    layer: &'a PropertyLayer,
    names: &'a [String],
    textures: &'a TextureTable,
}

impl LayerView<'_> {
    /// The values of the state names the layer sets, by the name's index.
    fn values(&self) -> impl Iterator<Item = (usize, StateValue)> + '_ {
        let values = &self.layer.values;
        let names = if values.is_empty() {
            &[][..]
        } else {
            self.names
        };
        names.iter().enumerate().filter_map(|(index, name)| {
            values
                .get(name)
                .map(|value| (index, StateValue::from(value)))
        })
    }

    fn textures(
        &self,
    ) -> impl Iterator<Item = (&String, &TextureInput, Option<TextureRevision>)> + '_ {
        self.layer.textures.iter().map(|(name, input)| {
            (
                name,
                input,
                TextureRevision::read(self.textures, input.texture),
            )
        })
    }

    fn is_empty(&self) -> bool {
        self.layer.textures.is_empty()
            && self.layer.buffers.is_empty()
            && self.layer.stand_ins.is_empty()
            && self.values().next().is_none()
    }

    fn hash(&self) -> u64 {
        let mut hasher = FxHasher::default();
        self.values().for_each(|value| value.hash(&mut hasher));
        self.textures()
            .for_each(|texture| texture.hash(&mut hasher));
        self.layer.buffers.hash(&mut hasher);
        self.layer.stand_ins.hash(&mut hasher);
        hasher.finish()
    }

    /// Whether `projection` is this layer's.
    fn is(&self, projection: &Projection) -> bool {
        self.values().eq(projection
            .values
            .iter()
            .map(|(index, value)| (*index, *value)))
            && self.textures().eq(projection
                .textures
                .iter()
                .map(|(name, input, revision)| (name, input, *revision)))
            && self.layer.buffers.iter().eq(projection
                .buffers
                .iter()
                .map(|(name, buffer)| (name, buffer)))
            && self.layer.stand_ins.iter().eq(projection
                .stand_ins
                .iter()
                .map(|(name, value)| (name, value)))
    }

    fn owned(&self) -> Projection {
        Projection {
            values: self.values().collect(),
            textures: self
                .textures()
                .map(|(name, input, revision)| (name.clone(), *input, revision))
                .collect(),
            buffers: self
                .layer
                .buffers
                .iter()
                .map(|(name, &buffer)| (name.clone(), buffer))
                .collect(),
            stand_ins: self
                .layer
                .stand_ins
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
        }
    }
}

/// State resolution accepts floats and small signed integers. Every other type is rejected.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum StateValue {
    Float(u32),
    Int(i32),
    Invalid,
}

impl From<&PropertyValue> for StateValue {
    fn from(value: &PropertyValue) -> Self {
        match value {
            PropertyValue::Float(value) => Self::Float(value.to_bits()),
            PropertyValue::Int(value) => Self::Int(*value),
            _ => Self::Invalid,
        }
    }
}

fn advance(revision: u64) -> Result<u64, OffscreenError> {
    revision
        .checked_add(1)
        .ok_or_else(|| OffscreenError::Refused("selection generation exhausted".into()))
}

#[cfg(test)]
#[path = "selection_inputs_test.rs"]
mod tests;
