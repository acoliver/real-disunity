//! Exact selection-layer generations, shared by every draw reading the same immutable layer.

use rustc_hash::FxHashMap;
use std::collections::BTreeSet;

use crate::ids::TextureId;
use crate::layers::{PropertyLayer, TextureInput};
use crate::properties::PropertyValue;
use crate::resources::BufferHandle;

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
    previous: FxHashMap<Projection, u64>,
    current: FxHashMap<Projection, u64>,
    prepared: FxHashMap<usize, u64>,
    last_id: u64,
    defaults: [Option<(TextureId, Option<TextureRevision>)>; 3],
    default_revision: u64,
}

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
    pub(super) fn begin(&mut self, textures: &TextureTable, defaults: UndeclaredTextures) {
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
            self.defaults = revised;
            self.default_revision = advance(self.default_revision);
        }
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
    ) -> InputStamp {
        let mut ids = [0; 9];
        assert!(
            layers.len() <= ids.len(),
            "draw layer stack exceeds the stamp"
        );
        for (index, (id, layer)) in ids.iter_mut().zip(layers).enumerate() {
            // Blits build a short-lived source overlay at the same address for many records.
            *id = if index == 0 && transient_first {
                self.project(layer, textures)
            } else {
                let key = std::ptr::from_ref(*layer).addr();
                if let Some(&id) = self.prepared.get(&key) {
                    id
                } else {
                    let id = self.project(layer, textures);
                    self.prepared.insert(key, id);
                    id
                }
            };
        }
        InputStamp {
            layers: ids,
            state_names: self.active_names.len(),
            defaults: self.default_revision,
            dots,
        }
    }

    fn project(&mut self, layer: &PropertyLayer, textures: &TextureTable) -> u64 {
        let values = if layer.values.is_empty() {
            Vec::new()
        } else {
            self.active_names
                .iter()
                .enumerate()
                .filter_map(|(index, name)| {
                    layer
                        .values
                        .get(name)
                        .map(|value| (index, StateValue::from(value)))
                })
                .collect()
        };
        if values.is_empty()
            && layer.textures.is_empty()
            && layer.buffers.is_empty()
            && layer.stand_ins.is_empty()
        {
            return 0;
        }
        let projection = Projection {
            values,
            textures: layer
                .textures
                .iter()
                .map(|(name, input)| {
                    (
                        name.clone(),
                        *input,
                        TextureRevision::read(textures, input.texture),
                    )
                })
                .collect(),
            buffers: layer
                .buffers
                .iter()
                .map(|(name, &value)| (name.clone(), value))
                .collect(),
            stand_ins: layer
                .stand_ins
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
        };
        if let Some(&id) = self.current.get(&projection) {
            return id;
        }
        let id = self.previous.get(&projection).copied().unwrap_or_else(|| {
            self.last_id = advance(self.last_id);
            self.last_id
        });
        self.current.insert(projection, id);
        id
    }
}

/// State resolution accepts floats and small signed integers. Every other type is rejected.
#[derive(Hash, PartialEq, Eq)]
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

fn advance(revision: u64) -> u64 {
    revision
        .checked_add(1)
        .expect("selection generation exhausted")
}
