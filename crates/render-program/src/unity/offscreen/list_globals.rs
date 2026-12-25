//! Global inputs that can affect a retained list under the draw context that produced it.

use std::collections::BTreeSet;

use crate::layers::{Layers, PropertyLayer};
#[cfg(test)]
use crate::properties::same_reading;
use crate::unity::buffers::BufferLayout;

use super::dots::{self, DotsDraw, UniformOverride};
use super::frame::{GlobalState, Instances, ListDraw, OffscreenFrame};
use super::global_diff::GlobalDiff;
use super::list_stamp::material_of;
use super::list_values::Changed;
use super::packed_blocks::member_names;
use super::plan::{BindingAction, ProgramEntry, Services};
use super::steps::{CameraDraw, DrawLayers};
use super::texel_size;

pub(super) enum GlobalReads {
    /// Without proof for every item, one that left no row can still depend on any global.
    All,
    Names(Box<ReadNames>),
}

impl GlobalReads {
    pub(super) fn capture(enabled: bool) -> Self {
        if enabled {
            Self::Names(Box::default())
        } else {
            Self::All
        }
    }

    pub(super) fn add_item(
        &mut self,
        svc: &Services<'_>,
        frame: &OffscreenFrame,
        item: &ListDraw,
        (view, globals): (&PropertyLayer, &PropertyLayer),
        rows: &[CameraDraw],
    ) {
        if let Self::Names(names) = self
            && names
                .add_item(svc, frame, item, (view, globals), rows)
                .is_none()
        {
            *self = Self::All;
        }
    }

    /// Called when the revisions do not show the two states equal. The verdict belongs to this
    /// list alone. A list with unknown reads needs every global to be as it was.
    /// The build's `memo` holds the pair's global diff, computed once for every list.
    pub(super) fn compare(
        &self,
        memo: &mut super::list_stamp::Interned,
        held: &GlobalState,
        current: &GlobalState,
    ) -> ReadChange {
        match self {
            Self::All if memo.diff(held, current).is_empty() => ReadChange::Same,
            Self::All => ReadChange::Differs,
            Self::Names(names) => names.compare(&memo.diff(held, current)),
        }
    }

    /// Whether the reads are known, so that a change confined to constant values can be repacked.
    pub(super) fn is_named(&self) -> bool {
        matches!(self, Self::Names(_))
    }

    /// Whether a change of the values of `changed` in the layers of the list's draws can only
    /// change the bytes of its constant blocks.
    pub(super) fn reads_only_as_constants(&self, changed: &Changed) -> bool {
        match self {
            Self::All => false,
            Self::Names(names) => changed
                .names()
                .all(|name| names.constants.contains(name) && !names.state_reads.contains(name)),
        }
    }
}

/// How the globals a list reads differ from those it was planned under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadChange {
    /// Every global the list reads is as it was.
    Same,
    /// Only values that the list's constants read differ. Its keywords, textures, buffers and
    /// render state are as they were, so only those constants can come out differently.
    Constants,
    Differs,
}

#[derive(Default)]
pub(super) struct ReadNames {
    #[cfg(test)]
    pub(super) keywords: BTreeSet<String>,
    #[cfg(not(test))]
    keywords: BTreeSet<String>,
    /// Values a pass reads as render state, which choose its pipeline.
    #[cfg(test)]
    pub(super) state_values: BTreeSet<String>,
    #[cfg(not(test))]
    state_values: BTreeSet<String>,
    /// Values read only by constant blocks.
    #[cfg(test)]
    pub(super) values: BTreeSet<String>,
    #[cfg(not(test))]
    values: BTreeSet<String>,
    /// Every name a constant block reads from any layer, whichever layer supplies it now.
    #[cfg(test)]
    pub(super) constants: BTreeSet<String>,
    #[cfg(not(test))]
    constants: BTreeSet<String>,
    /// Every name a pass reads as render state from any layer.
    #[cfg(test)]
    pub(super) state_reads: BTreeSet<String>,
    #[cfg(not(test))]
    state_reads: BTreeSet<String>,
    /// Values whose presence in the globals decides which other names the list reads: a builtin
    /// that beats the member it stands for, and a texel size that a value shadows.
    #[cfg(test)]
    pub(super) presence: BTreeSet<String>,
    #[cfg(not(test))]
    presence: BTreeSet<String>,
    #[cfg(test)]
    pub(super) textures: BTreeSet<String>,
    #[cfg(not(test))]
    textures: BTreeSet<String>,
    #[cfg(test)]
    pub(super) texel_textures: BTreeSet<String>,
    #[cfg(not(test))]
    texel_textures: BTreeSet<String>,
    #[cfg(test)]
    pub(super) none_textures: BTreeSet<String>,
    #[cfg(not(test))]
    none_textures: BTreeSet<String>,
    #[cfg(test)]
    pub(super) buffers: BTreeSet<String>,
    #[cfg(not(test))]
    buffers: BTreeSet<String>,
}

impl ReadNames {
    fn add_item(
        &mut self,
        svc: &Services<'_>,
        frame: &OffscreenFrame,
        item: &ListDraw,
        (view, globals): (&PropertyLayer, &PropertyLayer),
        rows: &[CameraDraw],
    ) -> Option<()> {
        let renderer = frame.renderers.get(&item.renderer)?;
        let (_, material) = material_of(frame, renderer, item)?;
        let layers = DrawLayers::new(
            renderer,
            material,
            item.slot,
            (Some(&item.per_draw), view),
            globals,
        );
        let dots = match &item.instances {
            Instances::Count(_) | Instances::Indirect(_) => None,
            Instances::Dots(batch) => Some(DotsDraw { batch, from: 0 }),
        };
        let mut builtin = String::new();
        let mut previous = None;
        for row in rows {
            let entry = &svc.draws.plan(row.plan).entry;
            // Rows with the same program read the same names within this item. Visibility
            // changes between its chunks, but its source is always the batch.
            if previous == Some(entry.key) {
                continue;
            }
            previous = Some(entry.key);
            let shader = svc.shaders.get(&row.shader)?;
            shader.visit_pass_keywords(entry.pass, |name| {
                let supplied = (dots.is_some() && name == dots::KEYWORD)
                    || material.keywords.iter().any(|keyword| keyword == name);
                if !supplied {
                    remember(&mut self.keywords, name);
                }
            })?;
            shader.visit_pass_state_properties(entry.pass, |name| {
                remember(&mut self.state_reads, name);
                if layers.above_globals().value(name).is_none() {
                    remember(&mut self.state_values, name);
                }
            });
            self.add_bindings(svc, entry, &layers, dots, &mut builtin)?;
        }
        Some(())
    }

    fn add_bindings(
        &mut self,
        svc: &Services<'_>,
        entry: &ProgramEntry,
        layers: &DrawLayers<'_>,
        dots: Option<DotsDraw<'_>>,
        builtin: &mut String,
    ) -> Option<()> {
        let slots = entry.program.layout().slots();
        let higher = layers.above_globals();
        for action in &entry.binding_actions {
            match *action {
                BindingAction::Uniform { constant, .. } => {
                    self.add_uniform(
                        svc,
                        &entry.constants[constant?].buffer,
                        layers,
                        dots,
                        builtin,
                    )?;
                }
                BindingAction::Texture { slot } => {
                    let name = entry.texture_name(&slots[slot]).ok()??;
                    if higher.texture(name).is_none() {
                        // The global explanation can label a lower stand-in or the default.
                        remember(&mut self.textures, name);
                    }
                }
            }
        }
        self.add_storage(entry, higher, dots)
    }

    fn add_storage(
        &mut self,
        entry: &ProgramEntry,
        higher: Layers<'_>,
        dots: Option<DotsDraw<'_>>,
    ) -> Option<()> {
        for slot in entry.program.layout().slots() {
            if matches!(
                slot.ty,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { .. },
                    ..
                }
            ) {
                let name = entry.buffer_name(slot).ok()??;
                if dots.is_none_or(|draw| draw.buffer(name).is_none())
                    && higher.buffer(name).is_none()
                {
                    remember(&mut self.buffers, name);
                }
            }
        }
        Some(())
    }

    fn add_presence(&mut self, layers: &DrawLayers<'_>, name: &str) {
        if layers.above_globals().value(name).is_none() {
            remember(&mut self.presence, name);
        }
    }

    fn add_value(&mut self, layers: &DrawLayers<'_>, name: &str) {
        if layers.above_globals().value(name).is_none() {
            remember(&mut self.values, name);
        }
    }

    fn add_uniform(
        &mut self,
        svc: &Services<'_>,
        layout: &BufferLayout,
        layers: &DrawLayers<'_>,
        dots: Option<DotsDraw<'_>>,
        builtin: &mut String,
    ) -> Option<()> {
        let overrides = dots
            .map(|draw| draw.uniform_overrides(layout))
            .transpose()
            .ok()?;
        for name in member_names(layout) {
            let name = name?;
            match overrides.and_then(|overrides| overrides.member(layout, name)) {
                Some(UniformOverride::Visibility) => {
                    remember(&mut self.constants, "unity_LightData");
                    self.add_value(layers, "unity_LightData");
                    continue;
                }
                Some(UniformOverride::Metadata(_)) => continue,
                Some(UniformOverride::Builtin(suffix)) => {
                    let alias = dots::builtin_name(builtin, suffix);
                    remember(&mut self.constants, alias);
                    // The alias beats even a higher layer's direct value when supplied.
                    self.add_value(layers, alias);
                    self.add_presence(layers, alias);
                    if layers.all().value(alias).is_some()
                        || self.add_implicit_texel(svc, layout, layers, alias)
                    {
                        continue;
                    }
                }
                None => {}
            }
            remember(&mut self.constants, name);
            self.add_value(layers, name);
            self.add_implicit_texel(svc, layout, layers, name);
        }
        Some(())
    }

    /// Records an unshadowed implicit texel input and reports whether it supplies a value now.
    fn add_implicit_texel(
        &mut self,
        svc: &Services<'_>,
        layout: &BufferLayout,
        layers: &DrawLayers<'_>,
        name: &str,
    ) -> bool {
        let Some(texture) = texel_size::texture_name(name) else {
            return false;
        };
        let all = layers.all();
        self.add_presence(layers, name);
        if all.value(name).is_some()
            || !texel_size::inputs(layout).any(|(member, _)| member == name)
        {
            return false;
        }
        self.add_texel_texture(layers, texture);
        texel_size::source_texture(all, svc.undeclared_textures, texture)
            .is_some_and(|id| svc.textures.get(id).is_ok())
    }

    fn add_texel_texture(&mut self, layers: &DrawLayers<'_>, name: &str) {
        if layers.above_globals().texture(name).is_none() {
            remember(&mut self.texel_textures, name);
            // `none` matters only without a texture. Removing one from globals would
            // already change the texture ID; removing one from another layer fails Draws or List.
            if layers.all().texture(name).is_none() {
                remember(&mut self.none_textures, name);
            }
        }
    }

    /// Checks this list's names against the names the pair of states differ in.
    fn compare(&self, diff: &GlobalDiff) -> ReadChange {
        let any = |names: &BTreeSet<String>, set: &BTreeSet<String>| {
            names.iter().any(|name| set.contains(name))
        };
        let fixed = !any(&self.keywords, &diff.keywords)
            && !any(&self.state_values, &diff.values)
            && !any(&self.textures, &diff.textures)
            && !any(&self.texel_textures, &diff.texel_textures)
            && !any(&self.none_textures, &diff.none_textures)
            && !any(&self.buffers, &diff.buffers);
        // A value that appears or goes decides which names a plan reads, so a plan made without
        // knowing it is made again.
        let present = any(&self.presence, &diff.presence);
        match (fixed && !present, any(&self.values, &diff.values)) {
            (false, _) => ReadChange::Differs,
            (true, false) => ReadChange::Same,
            (true, true) => ReadChange::Constants,
        }
    }

    /// The name walk this list's compare replaces, kept as the oracle for the equivalence test.
    #[cfg(test)]
    fn compare_by_walk(&self, held: &GlobalState, current: &GlobalState) -> ReadChange {
        let (a, b) = (&held.values, &current.values);
        let same_values = |names: &BTreeSet<String>| {
            names
                .iter()
                .all(|name| same_reading(a.values.get(name), b.values.get(name)))
        };
        let fixed = self
            .keywords
            .iter()
            .all(|name| held.keywords.contains(name) == current.keywords.contains(name))
            && same_values(&self.state_values)
            && self.textures.iter().all(|name| {
                a.textures.get(name) == b.textures.get(name)
                    && a.stand_ins.get(name) == b.stand_ins.get(name)
            })
            && self
                .texel_textures
                .iter()
                .all(|name| texture_id(a, name) == texture_id(b, name))
            && self
                .none_textures
                .iter()
                .all(|name| a.none_textures.contains(name) == b.none_textures.contains(name))
            && self
                .buffers
                .iter()
                .all(|name| a.buffers.get(name) == b.buffers.get(name));
        let present = |names: &BTreeSet<String>| {
            names
                .iter()
                .all(|name| a.values.get(name).is_some() == b.values.get(name).is_some())
        };
        match (fixed && present(&self.presence), same_values(&self.values)) {
            (false, _) => ReadChange::Differs,
            (true, true) => ReadChange::Same,
            (true, false) => ReadChange::Constants,
        }
    }
}

#[cfg(test)]
fn texture_id(layer: &PropertyLayer, name: &str) -> Option<crate::ids::TextureId> {
    layer.textures.get(name).map(|input| input.texture)
}

fn remember(names: &mut BTreeSet<String>, name: &str) {
    if !names.contains(name) {
        names.insert(name.to_owned());
    }
}

#[cfg(test)]
mod diff_tests {
    use std::collections::BTreeSet;

    use crate::properties::PropertyValue;

    use super::super::frame::GlobalState;
    use super::super::list_stamp::Interned;
    use super::{GlobalReads, ReadChange, ReadNames};

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn reads() -> ReadNames {
        ReadNames {
            keywords: names(&["_FOG"]),
            state_values: names(&["_Cull"]),
            values: names(&["_Time"]),
            presence: names(&["_Builtin"]),
            none_textures: names(&["_Mask"]),
            ..Default::default()
        }
    }

    fn base() -> GlobalState {
        let mut state = GlobalState::default();
        for (name, value) in [
            ("_Cull", 2.0),
            ("_Time", 1.0),
            ("_Builtin", 1.0),
            ("_Other", 3.0),
        ] {
            state.values.values.set(name, PropertyValue::Float(value));
        }
        state.keywords.push("_FOG".to_owned());
        state
    }

    /// One change to the current state for each kind of global, and one the list does not read.
    /// A named change to the current global state.
    type Edit = (&'static str, fn(&mut GlobalState));

    fn edits() -> Vec<Edit> {
        vec![
            ("nothing", |_| {}),
            ("keyword", |s| s.keywords.clear()),
            ("other keyword", |s| s.keywords.push("_RAIN".to_owned())),
            ("state value", |s| {
                s.values.values.set("_Cull", PropertyValue::Float(1.0));
            }),
            ("constant value", |s| {
                s.values.values.set("_Time", PropertyValue::Float(2.0));
            }),
            ("unread value", |s| {
                s.values.values.set("_Other", PropertyValue::Float(4.0));
            }),
            ("presence", |s| {
                s.values.values = crate::properties::PropertySet::default();
                for (name, value) in [("_Cull", 2.0), ("_Time", 1.0), ("_Other", 3.0)] {
                    s.values.values.set(name, PropertyValue::Float(value));
                }
            }),
            ("none texture", |s| {
                s.values.none_textures.insert("_Mask".to_owned());
            }),
            ("unread none texture", |s| {
                s.values.none_textures.insert("_Else".to_owned());
            }),
        ]
    }

    #[test]
    fn the_diff_compare_agrees_with_the_name_walk_for_every_kind_of_change() {
        let held = base();
        let reads = reads();
        let edits = edits();
        for (name, edit) in &edits {
            for (other, second) in &edits {
                let mut current = base();
                edit(&mut current);
                second(&mut current);
                let mut memo = Interned::default();
                let diff = memo.diff(&held, &current);
                assert_eq!(
                    reads.compare(&diff),
                    reads.compare_by_walk(&held, &current),
                    "{name} then {other}"
                );
            }
        }
    }

    #[test]
    fn a_constant_value_change_is_constants_and_an_unread_change_is_same() {
        let held = base();
        let reads = reads();
        let mut memo = Interned::default();
        let mut current = base();
        current
            .values
            .values
            .set("_Time", PropertyValue::Float(2.0));
        assert_eq!(
            reads.compare(&memo.diff(&held, &current)),
            ReadChange::Constants
        );
        let mut unread = base();
        unread
            .values
            .values
            .set("_Other", PropertyValue::Float(9.0));
        assert_eq!(reads.compare(&memo.diff(&held, &unread)), ReadChange::Same);
    }

    #[test]
    fn a_build_computes_the_diff_of_one_pair_once_for_every_list() {
        let held = base();
        let mut current = base();
        current
            .values
            .values
            .set("_Time", PropertyValue::Float(2.0));
        let lists: Vec<GlobalReads> = (0..70)
            .map(|_| GlobalReads::Names(Box::new(reads())))
            .collect();
        let mut memo = Interned::default();
        for list in &lists {
            assert_eq!(
                list.compare(&mut memo, &held, &current),
                ReadChange::Constants
            );
        }
        assert_eq!(memo.diff_computes, 1);
    }
}
