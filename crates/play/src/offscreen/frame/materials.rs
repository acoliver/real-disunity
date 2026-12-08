//! Maps material-owned layers once per dependency revision. Draw-owned values remain per frame.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::sync::Arc;

use worldrunner_render_program::ids::MaterialId;
use worldrunner_render_program::runtime::BufferHandle;
use worldrunner_render_program::unity::offscreen::frame::Material;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId as WorldMaterialId, RenderTextureId, ShaderId, TextureRef,
    WorldMaterial,
};

use super::{Available, Mapper, ShaderInfo, Skip};
use crate::offscreen::defaults::DefaultTexture;
use crate::offscreen::ids;
use crate::offscreen::properties::{
    TextureNotes, Textures, Undeclared, bind_buffers, fallback_layer, layer_with_defaults,
    split_below_globals,
};
use crate::offscreen::stand_ins::StandInReason;
use crate::offscreen::supplied::host_filled;

#[derive(Default)]
pub(in crate::offscreen) struct MaterialCache {
    pub(super) entries: BTreeMap<WorldMaterialId, Mapped>,
    defaults: BTreeSet<DefaultTexture>,
}

impl MaterialCache {
    pub(super) fn begin_frame(
        &mut self,
        snapshot: &GraphicsSnapshot,
        defaults: &BTreeSet<DefaultTexture>,
    ) {
        if self.defaults == *defaults {
            self.entries
                .retain(|id, _| snapshot.materials.contains_key(id));
        } else {
            self.defaults.clone_from(defaults);
            self.entries.clear();
        }
    }
}

pub(super) struct Mapped {
    generation: u64,
    shader: ShaderId,
    shader_revision: u64,
    textures: Vec<TextureRevision>,
    buffers: Vec<Option<BufferHandle>>,
    pub(super) material: Arc<Material>,
    notes: TextureNotes,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextureRevision {
    Render(RenderTextureId, Option<u64>),
    Stored {
        id: u64,
        revisions: Option<(u64, u64)>,
        usable: bool,
        refusal: Option<StandInReason>,
    },
    Other,
}

struct Source<'a> {
    material: &'a WorldMaterial,
    info: &'a ShaderInfo,
    available: &'a Available,
    snapshot: &'a GraphicsSnapshot,
}

impl Source<'_> {
    fn shader_revision(&self) -> u64 {
        self.available
            .shader_revisions
            .get(&self.material.shader)
            .copied()
            .unwrap_or_default()
    }

    fn texture_revisions(&self) -> impl Iterator<Item = TextureRevision> + '_ {
        self.material
            .properties
            .textures
            .iter()
            .map(|(_, slot)| match slot.texture {
                TextureRef::Render(id) => TextureRevision::Render(
                    id,
                    self.snapshot
                        .render_textures
                        .get(&id)
                        .map(|texture| texture.generation),
                ),
                TextureRef::Asset(id) => TextureRevision::Stored {
                    id,
                    revisions: self.available.texture_revisions.get(&id).copied(),
                    usable: self.available.textures.contains(&id),
                    refusal: self.available.refused_textures.get(&id).copied(),
                },
                _ => TextureRevision::Other,
            })
    }

    fn buffers(&self) -> impl Iterator<Item = Option<BufferHandle>> + '_ {
        self.material
            .buffers
            .iter()
            .map(|(_, id)| self.available.buffers.get(id).copied())
    }

    fn own_queue(&self) -> i32 {
        if self.material.render_queue >= 0 {
            self.material.render_queue
        } else {
            self.info.queue
        }
    }

    fn build(&self, textures: &mut Textures<'_>, host_names: &[&str]) -> Material {
        let defaults: Vec<_> = self
            .info
            .texture_defaults
            .iter()
            .filter(|(_, texture)| self.available.default_textures.contains(texture))
            .map(|(name, texture)| (name.clone(), texture.id()))
            .collect();
        let undeclared = self
            .available
            .default_textures
            .contains(&DefaultTexture::Grey)
            .then(|| Undeclared {
                texture: DefaultTexture::Grey.id(),
                declared: &self.info.fill.declared_textures,
            });
        let mut properties =
            layer_with_defaults(&self.material.properties, textures, &defaults, undeclared);
        bind_buffers(
            &mut properties,
            &self.material.buffers,
            &self.available.buffers,
        );
        let declared = fallback_layer(&self.material.properties, &self.info.fill, textures);
        let (fallback, below_globals) = split_below_globals(declared, host_names);
        Material {
            shader: Some(ids::shader(self.material.shader)),
            keywords: self.material.keywords.clone(),
            properties,
            fallback,
            below_globals,
            render_queue: self.own_queue(),
        }
    }
}

impl Mapped {
    fn matches(&self, source: &Source<'_>) -> bool {
        self.generation == source.material.generation
            && self.shader == source.material.shader
            && self.shader_revision == source.shader_revision()
            && source.texture_revisions().eq(self.textures.iter().copied())
            && source.buffers().eq(self.buffers.iter().copied())
    }

    fn new(source: &Source<'_>, textures: &Textures<'_>, host_names: &[&str]) -> Self {
        let mut local = textures.without_notes();
        let material = source.build(&mut local, host_names);
        Self {
            generation: source.material.generation,
            shader: source.material.shader,
            shader_revision: source.shader_revision(),
            textures: source.texture_revisions().collect(),
            buffers: source.buffers().collect(),
            material: Arc::new(material),
            notes: local.into_notes(),
        }
    }
}

impl Mapper<'_> {
    /// The frame's material and the number of passes in its shader.
    pub(in crate::offscreen) fn material_and_passes(
        &mut self,
        id: WorldMaterialId,
    ) -> Result<(MaterialId, usize), Skip> {
        let material = self
            .snapshot
            .materials
            .get(&id)
            .ok_or(Skip::StaleMaterial)?;
        let info = self
            .available
            .shaders
            .get(&material.shader)
            .ok_or(Skip::ShaderUnavailable)?;
        Ok((self.material(id, None)?, info.passes))
    }

    /// Queue overrides only change the copy inserted under the frame-local variant id.
    pub(in crate::offscreen) fn material(
        &mut self,
        id: WorldMaterialId,
        queue: Option<i32>,
    ) -> Result<MaterialId, Skip> {
        let material = self
            .snapshot
            .materials
            .get(&id)
            .ok_or(Skip::StaleMaterial)?;
        let info = self
            .available
            .shaders
            .get(&material.shader)
            .ok_or(Skip::ShaderUnavailable)?;
        let named = match queue {
            Some(queue) => {
                let next = u32::try_from(self.queued.len()).unwrap_or(u32::MAX);
                *self
                    .queued
                    .entry((id, queue))
                    .or_insert_with(|| ids::queued_material(next))
            }
            None => ids::material(id),
        };
        // Reused frame storage still holds last pass's entries; only this pass's writes count.
        if !self.storage.materials_written.insert(named) {
            return Ok(named);
        }
        let source = Source {
            material,
            info,
            available: self.available,
            snapshot: self.snapshot,
        };
        let (mapped, cached) = self.map_material(id, &source);
        if !cached || !self.frame.materials.contains_key(&named) {
            let mut value = mapped.as_ref().clone();
            if let Some(queue) = queue {
                value.render_queue = queue;
            }
            self.frame.materials.insert(named, value);
        }
        Ok(named)
    }

    fn map_material(&mut self, id: WorldMaterialId, source: &Source<'_>) -> (Arc<Material>, bool) {
        let Some(cache) = &mut self.materials else {
            #[cfg(test)]
            {
                self.report.material_rebuilds += 1;
            }
            let material = source.build(&mut self.textures, &host_filled(&self.settings.supplied));
            return (Arc::new(material), false);
        };
        let entry = cache.entries.entry(id);
        let (held, cached) = match entry {
            Entry::Occupied(entry) if entry.get().matches(source) => (entry.into_mut(), true),
            entry => {
                #[cfg(test)]
                {
                    self.report.material_rebuilds += 1;
                }
                (
                    entry
                        .insert_entry(Mapped::new(
                            source,
                            &self.textures,
                            &host_filled(&self.settings.supplied),
                        ))
                        .into_mut(),
                    false,
                )
            }
        };
        self.textures.apply_notes(&held.notes);
        (Arc::clone(&held.material), cached)
    }
}
