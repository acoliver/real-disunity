//! Global inputs that can affect a retained list under the draw context that produced it.

use std::collections::BTreeSet;

use crate::layers::{Layers, PropertyLayer};
use crate::properties::same_reading;
use crate::unity::buffers::BufferLayout;

use super::dots::{self, DotsDraw, UniformOverride};
use super::frame::{GlobalState, Instances, ListDraw, OffscreenFrame};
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

    /// Called only when exact global equality failed. The verdict belongs to this list alone.
    pub(super) fn compare(&self, held: &GlobalState, current: &GlobalState) -> ReadChange {
        match self {
            Self::All => ReadChange::Differs,
            Self::Names(names) => names.compare(held, current),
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
    keywords: BTreeSet<String>,
    /// Values a pass reads as render state, which choose its pipeline.
    state_values: BTreeSet<String>,
    /// Values read only by constant blocks.
    values: BTreeSet<String>,
    /// Every name a constant block reads from any layer, whichever layer supplies it now.
    constants: BTreeSet<String>,
    /// Every name a pass reads as render state from any layer.
    state_reads: BTreeSet<String>,
    /// Values whose presence in the globals decides which other names the list reads: a builtin
    /// that beats the member it stands for, and a texel size that a value shadows.
    presence: BTreeSet<String>,
    textures: BTreeSet<String>,
    texel_textures: BTreeSet<String>,
    none_textures: BTreeSet<String>,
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
                Some(UniformOverride::Visibility | UniformOverride::Metadata(_)) => continue,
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

    fn compare(&self, held: &GlobalState, current: &GlobalState) -> ReadChange {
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
        // A value that appears or goes decides which names a plan reads, so a plan made without
        // knowing it is made again.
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

fn texture_id(layer: &PropertyLayer, name: &str) -> Option<crate::ids::TextureId> {
    layer.textures.get(name).map(|input| input.texture)
}

fn remember(names: &mut BTreeSet<String>, name: &str) {
    if !names.contains(name) {
        names.insert(name.to_owned());
    }
}
