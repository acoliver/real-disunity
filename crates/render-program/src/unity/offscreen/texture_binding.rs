//! How a draw's texture slots are bound: the texture each slot reads, the stand-in for a slot no
//! layer explains, the partially written mip chains that are noted, and the sampler of each slot.
use std::collections::HashMap;

use worldrunner_render_post::contracts::{
    CheckedView, ResourceUse, SamplerBinding, Semantic, TextureBinding, TextureBindingKind,
    TextureRange, UseKind,
};

use crate::layers::TextureInput;
use crate::layout::Slot;
use crate::sampler::SamplerState;
use crate::unity::shader::PassSelector;

use super::error::OffscreenError;
use super::plan::{DrawPlan, DrawSpec, ProgramEntry, Services};
use super::sampling::{self, Sampled};
use super::selection::TextureRevision;
use super::slot_dimension;
use super::tracker::Imported;

/// The reason a draw reads the frame's grey for a slot no layer sets and the shader does not
/// declare, when no layer says why the slot has no texture.
const UNDECLARED_REASON: &str = "undeclared";

/// The reason a draw samples a render texture that no draw, copy or blit has written, so that it
/// holds the zeros it was made with.
const UNWRITTEN_REASON: &str = "unwritten-render-texture";

/// Tracker-independent choice of a sampled texture. Unwritten status is checked at apply time.
pub(super) struct ChosenTexture {
    pub(super) slot: usize,
    name: String,
    input: TextureInput,
    revision: Option<TextureRevision>,
    stand_in: Option<String>,
    from_layer: bool,
    allow_default: bool,
    read: Option<SampleDescription>,
}

/// The full sampled range and binding metadata. Earlier writes can shorten or split the range
/// when this recipe is registered against the current tracker.
struct SampleDescription {
    range: TextureRange,
    dimension: wgpu::TextureViewDimension,
    sample_type: wgpu::TextureSampleType,
    sampler: Sampled,
}

impl ChosenTexture {
    pub(super) fn matches(&self, svc: &Services<'_>, spec: &DrawSpec<'_>, slot: &Slot) -> bool {
        texture_source(svc, spec, &self.name, slot, self.allow_default).is_some_and(
            |(input, reason, from_layer)| {
                input == self.input
                    && reason == self.stand_in.as_deref()
                    && from_layer == self.from_layer
                    && TextureRevision::read(svc.textures, input.texture) == self.revision
            },
        )
    }
}

fn texture_source<'a>(
    svc: &Services<'_>,
    spec: &DrawSpec<'a>,
    name: &str,
    slot: &Slot,
    allow_default: bool,
) -> Option<(TextureInput, Option<&'a str>, bool)> {
    if let Some(input) = spec.layers.texture(name) {
        return Some((*input, spec.layers.stand_in(name), true));
    }
    if let wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { .. },
        view_dimension,
        multisampled: false,
    } = slot.ty
        && allow_default
    {
        let texture = svc.undeclared_textures.for_view(view_dimension)?;
        let input = TextureInput {
            texture,
            sampler: None,
        };
        let reason = spec.layers.explanation(name).unwrap_or(UNDECLARED_REASON);
        return Some((input, Some(reason), false));
    }
    None
}

impl Services<'_> {
    /// Resolve named texture slots before binding anything. An unnamed slot is still refused
    /// in slot order during apply, after the missing-input preflight.
    pub(super) fn select_textures(
        &self,
        spec: &DrawSpec<'_>,
        entry: &ProgramEntry,
    ) -> Result<Vec<ChosenTexture>, OffscreenError> {
        let mut textures = Vec::new();
        for (index, slot) in entry.program.layout().slots().iter().enumerate() {
            if !matches!(slot.ty, wgpu::BindingType::Texture { .. }) {
                continue;
            }
            let Some(target) = entry
                .textures
                .iter()
                .find(|t| (t.set, t.binding) == (slot.set, slot.binding))
            else {
                continue;
            };
            let name = target.name.resolve(&[])?;
            let allow_default = !self
                .shaders
                .get(&spec.shader)
                .is_some_and(|s| s.declares_texture(name));
            let (input, reason, from_layer) = texture_source(self, spec, name, slot, allow_default)
                .ok_or_else(|| OffscreenError::MissingTexture {
                    name: name.to_owned(),
                })?;
            textures.push(ChosenTexture {
                slot: index,
                name: name.to_owned(),
                input,
                revision: TextureRevision::read(self.textures, input.texture),
                stand_in: reason.map(str::to_owned),
                from_layer,
                allow_default,
                read: None,
            });
        }
        Ok(textures)
    }

    /// Apply the choice against this frame's resource state, including current mip versions.
    pub(super) fn bind_texture(
        &mut self,
        spec: &DrawSpec<'_>,
        entry: &ProgramEntry,
        slot: &Slot,
        plan: &mut DrawPlan,
        chosen: &mut ChosenTexture,
    ) -> Result<Sampled, OffscreenError> {
        let name = &chosen.name;
        let input = chosen.input;
        self.counts.note_texture_lookup(name);
        let reason = chosen.stand_in.as_deref().or_else(|| {
            (chosen.from_layer
                && self.textures.never_written(input.texture)
                && self.tracker.is_unwritten(input.texture))
            .then_some(UNWRITTEN_REASON)
        });
        if let Some(reason) = reason {
            plan.stand_ins.push((name.clone(), reason.to_owned()));
        }
        if let Some(facts) = plan.facts.as_mut() {
            facts.textures.push((name.clone(), input.texture));
        }
        let (imported, own) = self.import(input.texture)?;
        let read = match &mut chosen.read {
            Some(read) => read,
            empty => empty.insert(self.describe_read(slot, name, input, imported, own)?),
        };
        let versions = self.tracker.sampled_levels(input.texture, imported)?;
        let mut range = read.range.clone();
        if let Some(versions) = &versions {
            let mips = u32::try_from(versions.len()).unwrap_or(u32::MAX);
            range.mips.end = mips;
            if mips < imported.mips {
                self.counts.partial_mips += 1;
                self.note_partial_read(spec, entry, (name, mips, imported.mips));
            }
        }
        let version = versions.as_ref().map_or(0, |versions| versions[0]);
        let view =
            self.tracker
                .shared_view(imported.primary, range, version, Some(read.dimension))?;
        self.register_sampled_uses(plan, read, imported, versions.as_deref(), &view)?;
        plan.textures.push((
            slot.set,
            TextureBinding {
                binding: slot.binding,
                visibility: slot.visibility,
                view,
                samples: 1,
                semantic: Semantic::Unspecified,
                kind: TextureBindingKind::Sampled(read.sample_type),
            },
        ));
        Ok(read.sampler)
    }

    fn describe_read(
        &self,
        slot: &Slot,
        name: &str,
        input: TextureInput,
        imported: Imported,
        own: Option<SamplerState>,
    ) -> Result<SampleDescription, OffscreenError> {
        let wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            ..
        } = slot.ty
        else {
            unreachable!("only sampled texture slots are bound here");
        };
        let stored = self.textures.get(input.texture)?.dimension;
        slot_dimension::refuse(name, input.texture, stored, view_dimension)?;
        require_sampled_depth(slot, sample_type, imported.format)?;
        let (sample_type, state) = sampling::read_unfilterable(
            sample_type,
            imported.format,
            self.runtime.device().features(),
            input.sampler.or(own),
        );
        Ok(SampleDescription {
            range: TextureRange {
                mips: 0..imported.mips,
                layers: 0..imported.layers,
                aspect: sampling::sampled_aspect(imported.format),
            },
            dimension: view_dimension,
            sample_type,
            sampler: Sampled {
                state,
                unfiltered: sample_type == wgpu::TextureSampleType::Float { filterable: false },
            },
        })
    }

    fn register_sampled_uses(
        &self,
        plan: &mut DrawPlan,
        read: &SampleDescription,
        imported: Imported,
        versions: Option<&[u32]>,
        view: &CheckedView,
    ) -> Result<(), OffscreenError> {
        let Some(versions) = versions else {
            plan.texture_uses
                .push(ResourceUse::read(view.clone(), UseKind::Sampled));
            return Ok(());
        };
        // One read per run of levels written at the same point; a single run is the view itself.
        let mut start = 0;
        while start < versions.len() {
            let end = versions[start..]
                .iter()
                .position(|&version| version != versions[start])
                .map_or(versions.len(), |offset| start + offset);
            let used = if start == 0 && end == versions.len() {
                view.clone()
            } else {
                let mut range = read.range.clone();
                range.mips = u32::try_from(start).unwrap_or(u32::MAX)
                    ..u32::try_from(end).unwrap_or(u32::MAX);
                self.tracker.shared_view(
                    imported.primary,
                    range,
                    versions[start],
                    Some(read.dimension),
                )?
            };
            plan.texture_uses
                .push(ResourceUse::read(used, UseKind::Sampled));
            start = end;
        }
        Ok(())
    }

    /// Counts a read of `texture` (property, levels bound, levels it has) by the pass that made it.
    fn note_partial_read(
        &mut self,
        spec: &DrawSpec<'_>,
        entry: &ProgramEntry,
        (texture, written, total): (&str, u32, u32),
    ) {
        let (key, tag) = match &spec.selector {
            PassSelector::Index(index) => ("index".to_owned(), Some(index.to_string())),
            PassSelector::Tag { key, .. } | PassSelector::TagWithUntagged { key, .. } => (
                key.clone(),
                self.shaders
                    .get(&spec.shader)
                    .and_then(|shader| shader.pass_tag(entry.pass, key)),
            ),
        };
        let found = self.counts.partial_reads.iter_mut().find(|read| {
            read.texture == texture
                && (read.written, read.total) == (written, total)
                && read.key == key
                && read.tag == tag
        });
        if let Some(read) = found {
            read.reads += 1;
        } else {
            self.counts.partial_reads.push(super::PartialMipReads {
                texture: texture.to_owned(),
                written,
                total,
                key,
                tag,
                reads: 1,
            });
        }
    }

    pub(super) fn bind_sampler(
        &mut self,
        entry: &ProgramEntry,
        slot: &Slot,
        kind: wgpu::SamplerBindingType,
        (states, any_unfiltered): (&HashMap<(u32, u32), Sampled>, bool),
        plan: &mut DrawPlan,
    ) {
        let at = (slot.set, slot.binding);
        let name = entry.sampler_names.get(&at).map(String::as_str);
        let paired = states.get(&at);
        if kind == wgpu::SamplerBindingType::Comparison {
            // The runtime cannot create a comparison sampler for a program, so the draw lends
            // one: the shadow-map read of the texture the sampler is paired with.
            let state = sampling::comparison_state(name, paired);
            plan.samplers.push((
                slot.set,
                SamplerBinding {
                    binding: slot.binding,
                    visibility: slot.visibility,
                    sampler: self.samplers.comparison(state, sampling::SHADOW_COMPARE),
                },
            ));
            return;
        }
        let state = sampling::sampler_state(kind, name, paired, any_unfiltered);
        plan.samplers.push((
            slot.set,
            SamplerBinding {
                binding: slot.binding,
                visibility: slot.visibility,
                sampler: self.samplers.get(state),
            },
        ));
    }
}

fn require_sampled_depth(
    slot: &Slot,
    sample_type: wgpu::TextureSampleType,
    format: wgpu::TextureFormat,
) -> Result<(), OffscreenError> {
    if sample_type == wgpu::TextureSampleType::Depth && !format.has_depth_aspect() {
        return Err(OffscreenError::UnsupportedBinding {
            set: slot.set,
            binding: slot.binding,
            what: "a depth texture slot over a texture with no sampled depth aspect",
        });
    }
    Ok(())
}
