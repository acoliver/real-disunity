//! The global names one build's lists need to know about, computed once per pair of global
//! states.
//!
//! A build compares each retained list against the globals it was built under. Exact equality
//! usually fails, since every update's globals are a new state with a few values changed, and
//! about seventy lists each walk every name they read to find whether that name is among the
//! changed ones. The two global states of a build are the same pair for every list, so the walk
//! happens once here instead: the names whose keyword membership, value bits, value presence,
//! texture or stand-in, texel texture id, none texture membership or buffer differ between the
//! pair, kept in separate small sets by kind. A list then tests its own names against those sets.

use std::collections::BTreeSet;

use crate::ids::TextureId;
use crate::layers::PropertyLayer;
use crate::properties::same_reading;

use super::frame::GlobalState;

/// The names whose globals differ between one pair of global states, by kind.
#[derive(Default)]
pub(super) struct GlobalDiff {
    /// Names whose keyword membership differs.
    pub(super) keywords: BTreeSet<String>,
    /// Names whose value bits differ, or that are absent in one state.
    pub(super) values: BTreeSet<String>,
    /// Names present as a value in one state and absent in the other.
    pub(super) presence: BTreeSet<String>,
    /// Names whose texture input or stand-in differs.
    pub(super) textures: BTreeSet<String>,
    /// Names whose texture id differs.
    pub(super) texel_textures: BTreeSet<String>,
    /// Names whose none-texture membership differs.
    pub(super) none_textures: BTreeSet<String>,
    /// Names whose buffer differs.
    pub(super) buffers: BTreeSet<String>,
}

impl GlobalDiff {
    /// Whether the two states hold the same globals. Names every set, so a new kind must be added.
    pub(super) fn is_empty(&self) -> bool {
        let Self {
            keywords,
            values,
            presence,
            textures,
            texel_textures,
            none_textures,
            buffers,
        } = self;
        [
            keywords,
            values,
            presence,
            textures,
            texel_textures,
            none_textures,
            buffers,
        ]
        .into_iter()
        .all(BTreeSet::is_empty)
    }

    /// Records `name` as differing in `kind`.
    fn record(&mut self, name: &str, kind: Kind) {
        match kind {
            Kind::Keyword => self.keywords.insert(name.to_owned()),
            Kind::Value => self.values.insert(name.to_owned()),
            Kind::Presence => self.presence.insert(name.to_owned()),
            Kind::Texture => self.textures.insert(name.to_owned()),
            Kind::Texel => self.texel_textures.insert(name.to_owned()),
            Kind::None => self.none_textures.insert(name.to_owned()),
            Kind::Buffer => self.buffers.insert(name.to_owned()),
        };
    }
}

/// The kinds of global inputs a list can read, one set per kind in [`GlobalDiff`].
#[derive(Clone, Copy)]
enum Kind {
    Keyword,
    Value,
    Presence,
    Texture,
    Texel,
    None,
    Buffer,
}

fn texture_id(layer: &PropertyLayer, name: &str) -> Option<TextureId> {
    layer.textures.get(name).map(|input| input.texture)
}

/// Every name either state's `values` holds, in name order.
fn value_names<'a>(held: &'a GlobalState, current: &'a GlobalState) -> Vec<&'a str> {
    let names: BTreeSet<&str> = held
        .values
        .values
        .iter()
        .map(|(name, _)| name)
        .chain(current.values.values.iter().map(|(name, _)| name))
        .collect();
    names.into_iter().collect()
}

/// Every name either state names a keyword for, in name order.
fn keyword_names<'a>(held: &'a GlobalState, current: &'a GlobalState) -> Vec<&'a str> {
    let names: BTreeSet<&str> = held
        .keywords
        .iter()
        .map(String::as_str)
        .chain(current.keywords.iter().map(String::as_str))
        .collect();
    names.into_iter().collect()
}

/// Every name either layer holds a reading of, in name order.
fn layer_names<'a>(held: &'a PropertyLayer, current: &'a PropertyLayer) -> Vec<&'a str> {
    let mut names = BTreeSet::new();
    for layer in [held, current] {
        add_layer_names(layer, &mut names);
    }
    names.into_iter().collect()
}

/// Adds every name `layer` holds a reading of.
fn add_layer_names<'a>(layer: &'a PropertyLayer, names: &mut BTreeSet<&'a str>) {
    names.extend(layer.values.iter().map(|(name, _)| name));
    names.extend(layer.textures.keys().map(String::as_str));
    names.extend(layer.none_textures.iter().map(String::as_str));
    names.extend(layer.buffers.keys().map(String::as_str));
    names.extend(layer.stand_ins.keys().map(String::as_str));
}

/// The binding kinds and the readings that decide each, over a pair of layers.
const BINDINGS: [(Kind, Reading); 4] = [
    (Kind::Texture, Reading::TextureStandIn),
    (Kind::Texel, Reading::TextureId),
    (Kind::None, Reading::NoneMembership),
    (Kind::Buffer, Reading::Buffer),
];

/// One reading of a layer's bindings, compared between the two states.
#[derive(Clone, Copy)]
enum Reading {
    TextureStandIn,
    TextureId,
    NoneMembership,
    Buffer,
}

/// Whether `same` holds for one name of the two layers.
fn reading_same(reading: Reading, a: &PropertyLayer, b: &PropertyLayer, name: &str) -> bool {
    match reading {
        Reading::TextureStandIn => {
            a.textures.get(name) == b.textures.get(name)
                && a.stand_ins.get(name) == b.stand_ins.get(name)
        }
        Reading::TextureId => texture_id(a, name) == texture_id(b, name),
        Reading::NoneMembership => a.none_textures.contains(name) == b.none_textures.contains(name),
        Reading::Buffer => a.buffers.get(name) == b.buffers.get(name),
    }
}

/// Records the binding-kind differences of the pair's layers.
fn binding_diff(a: &PropertyLayer, b: &PropertyLayer, diff: &mut GlobalDiff) {
    for name in layer_names(a, b) {
        for (kind, reading) in BINDINGS {
            if !reading_same(reading, a, b, name) {
                diff.record(name, kind);
            }
        }
    }
}

/// The names `held` and `current` global states differ in, by kind.
pub(super) fn of(held: &GlobalState, current: &GlobalState) -> GlobalDiff {
    let mut diff = GlobalDiff::default();
    for name in keyword_names(held, current) {
        let (a, b) = (
            held.keywords.iter().any(|own| own == name),
            current.keywords.iter().any(|own| own == name),
        );
        if a != b {
            diff.record(name, Kind::Keyword);
        }
    }
    for name in value_names(held, current) {
        let (a, b) = (
            held.values.values.get(name),
            current.values.values.get(name),
        );
        if a.is_some() != b.is_some() {
            diff.record(name, Kind::Presence);
        }
        if !same_reading(a, b) {
            diff.record(name, Kind::Value);
        }
    }
    binding_diff(&held.values, &current.values, &mut diff);
    diff
}
