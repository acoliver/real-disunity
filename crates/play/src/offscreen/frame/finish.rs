//! Collects the renderers and texture specifications used by the adapted frame.

use std::collections::BTreeSet;
use std::sync::Arc;

use worldrunner_render_program::ids::{MaterialId, RendererId, TextureId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::frame::{RenderTextureSpec, Renderer};
use worldrunner_world_simulation::graphics::{RendererView, WorldRenderTexture};

use super::super::{
    ids,
    properties::{layer, slot_layers},
};
use super::drain::Slots;
use super::skip::texture_kind;
use super::{Adapted, Mapper, RendererSkip, render_dimension, textures_of};

pub(in crate::offscreen) fn texture_spec(
    id: TextureId,
    desc: &WorldRenderTexture,
) -> RenderTextureSpec {
    RenderTextureSpec {
        id,
        size: [desc.width, desc.height],
        dimension: render_dimension(desc),
        graphics_format: desc.format,
        depth_bits: u8::try_from(desc.depth_bits).unwrap_or(u8::MAX),
        depth_stencil_format: desc.depth_stencil_format,
        mips: desc.mip_count,
        srgb: desc.srgb,
        generation: desc.generation,
    }
}

impl<'a> Mapper<'a> {
    /// The renderers some camera of the frame can see.
    pub(super) fn renderers(&mut self) {
        let mask = self
            .frame
            .cameras
            .values()
            .fold(0_u32, |mask, camera| mask | camera.culling_mask);
        for (index, view) in self.snapshot.renderers.iter().enumerate() {
            if self.script.renderers.contains_key(&index) {
                continue;
            }
            if mask
                .checked_shr(view.layer)
                .is_none_or(|bits| bits & 1 == 0)
            {
                continue;
            }
            match self.renderer(view) {
                Ok(renderer) => {
                    self.insert_renderer(self.renderer_id(index), renderer);
                }
                Err(skip) => *self.report.renderers_skipped.entry(skip).or_default() += 1,
            }
        }
    }

    pub(in crate::offscreen) fn renderer(
        &mut self,
        view: &'a RendererView,
    ) -> Result<Renderer, RendererSkip> {
        let mesh = self
            .renderer_mesh(view)
            .ok_or(RendererSkip::MeshUnavailable)?;
        let slots = self.renderer_slots(Slots {
            mesh,
            materials: &view.materials,
            queue: view.render_queue,
        })?;
        let block = view
            .property_block
            .as_ref()
            .map_or_else(PropertyLayer::default, |block| {
                layer(block, &mut self.textures)
            });
        let slot_blocks = slot_layers(&view.slot_blocks, slots.len(), &mut self.textures);
        Ok(Renderer {
            mesh,
            materials: slots,
            layer: view.layer,
            block,
            slot_blocks,
            per_draw: self.renderer_draw(
                &view.local_to_world,
                view.layer,
                view.rendering_layer_mask,
            ),
        })
    }

    fn renderer_slots(&mut self, key: Slots<'a>) -> Result<Arc<Vec<MaterialId>>, RendererSkip> {
        let cache = self.storage.cache_drain();
        if cache && let Some(known) = self.drain.slots.get(&key) {
            return known.clone();
        }
        #[cfg(test)]
        {
            self.report.renderer_mappings += 1;
        }
        let mapped = self.map_slots(key).map(Arc::new);
        if cache {
            self.drain.slots.insert(key, mapped.clone());
        }
        mapped
    }

    fn map_slots(&mut self, key: Slots<'_>) -> Result<Vec<MaterialId>, RendererSkip> {
        // A slot with no material draws nothing, but the frame's slots are positional: a gap
        // before a drawn slot cannot be said, so that renderer is left out. Slots after the last
        // drawn one are simply not listed.
        let mut slots = self.storage.slots.pop().unwrap_or_default();
        let mut gap = false;
        let mut cause = None;
        for slot in key.materials {
            match slot.map(|id| self.material(id, key.queue)) {
                Some(Ok(_)) if gap => {
                    slots.clear();
                    self.storage.slots.push(slots);
                    return Err(RendererSkip::EmptySlot);
                }
                Some(Ok(named)) => slots.push(named),
                Some(Err(skip)) => {
                    cause.get_or_insert(RendererSkip::of_material(skip));
                    gap = true;
                }
                None => gap = true,
            }
        }
        if slots.is_empty() {
            self.storage.slots.push(slots);
            return Err(cause.unwrap_or(RendererSkip::NoMaterial));
        }
        Ok(slots)
    }

    /// The frame id of renderer `index` of the snapshot's table.
    pub(in crate::offscreen) fn renderer_id(&self, index: usize) -> RendererId {
        self.storage.renderer_ids.of(index)
    }

    pub(in crate::offscreen) fn insert_renderer(&mut self, id: RendererId, renderer: Renderer) {
        self.storage.renderers_written.insert(id);
        self.frame.renderers.insert(id, renderer);
    }

    /// Notes that the frame holds a render texture of `code`.
    fn note_format(&mut self, code: u32) {
        self.report.formats.insert(code);
        *self
            .report
            .census
            .entry(format!("frame render texture of format {code}"))
            .or_default() += 1;
    }

    pub(super) fn finish(mut self) -> Adapted {
        let mut used = self.textures.used().clone();
        used.extend(
            self.frame
                .records
                .iter()
                .flat_map(textures_of)
                .filter_map(ids::render_texture_of),
        );
        let temporaries: BTreeSet<_> = self
            .frame
            .records
            .iter()
            .flat_map(textures_of)
            .filter(|id| ids::is_temporary(*id) || ids::is_screen(*id))
            .collect();
        for spec in self.held_specs(&temporaries) {
            self.note_format(spec.graphics_format);
            self.frame.render_textures.push(spec);
        }
        for id in used {
            let texture = self.textures.render.get(id).expect("mapped render texture");
            self.note_format(texture.format);
            self.frame
                .render_textures
                .push(texture_spec(ids::render_texture(id), texture));
        }
        self.add_probe_copies();
        self.report.unresolved_textures = self.textures.unresolved().clone();
        for (rule, count) in self.textures.filled() {
            *self
                .report
                .census
                .entry(format!("constants filled by {rule}"))
                .or_default() += count;
        }
        if let Some(global) = self.snapshot.global.as_ref() {
            for (name, slot) in &global.properties.textures {
                self.report.global_reads.set.insert(name.clone());
                let kind = texture_kind(&slot.texture);
                *self
                    .report
                    .global_textures
                    .entry(format!("{name}: {kind}"))
                    .or_default() += 1;
            }
        }
        self.storage.discard_unwritten(&mut self.frame);
        if self.storage.log_counts {
            self.log_drain_counts();
        }
        Adapted {
            frame: self.frame,
            report: self.report,
            placements: self.placements,
            authored_producer: self.authored_producer,
            record_ordinals: None,
            ui_error: None,
        }
    }
    fn add_probe_copies(&mut self) {
        // A scratch copy is made like the render texture it copies.
        let copies: Vec<_> = self
            .frame
            .render_textures
            .iter()
            .filter(|spec| {
                ids::render_texture_of(spec.id).is_some_and(|id| self.scratch.contains(&id))
            })
            .flat_map(|spec| {
                let variants = (0..)
                    .take(self.variants)
                    .map(|number| ids::probe_variant(spec.id, number));
                std::iter::once(ids::probe_scratch(spec.id))
                    .chain(variants)
                    .map(|id| RenderTextureSpec { id, ..spec.clone() })
                    .collect::<Vec<_>>()
            })
            .collect();
        self.frame.render_textures.extend(copies);
        let variants = self.variants;
        self.frame.probe.test_targets = self
            .scratch
            .iter()
            .flat_map(|id| {
                let base = ids::render_texture(*id);
                std::iter::once(ids::probe_scratch(base)).chain(
                    (0..)
                        .take(variants)
                        .map(move |number| ids::probe_variant(base, number)),
                )
            })
            .collect();
    }
}
