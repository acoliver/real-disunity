//! Maps material-owned layers once per dependency revision. Draw-owned values remain per frame.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::hash::{Hash, Hasher};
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
use crate::offscreen::residency::{TextureLookup, TextureStatus};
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum TextureRevision {
    Render(RenderTextureId, Option<u64>),
    Stored(u64, TextureStatus),
    Other,
}

impl TextureRevision {
    pub(super) fn of(
        texture: &TextureRef,
        snapshot: &GraphicsSnapshot,
        stored: TextureLookup<'_>,
    ) -> Self {
        match *texture {
            TextureRef::Render(id) => Self::Render(
                id,
                snapshot
                    .render_textures
                    .get(&id)
                    .map(|texture| texture.generation),
            ),
            TextureRef::Asset(id) => Self::Stored(id, stored.status(id)),
            _ => Self::Other,
        }
    }
}

struct Source<'a> {
    material: &'a WorldMaterial,
    info: &'a ShaderInfo,
    available: &'a Available,
    stored: TextureLookup<'a>,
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

    fn revision(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.material.generation.hash(&mut hasher);
        self.material.shader.hash(&mut hasher);
        self.shader_revision().hash(&mut hasher);
        self.texture_revisions()
            .collect::<Vec<_>>()
            .hash(&mut hasher);
        self.buffers().collect::<Vec<_>>().hash(&mut hasher);
        self.own_queue().hash(&mut hasher);
        hasher.finish().max(1)
    }

    fn texture_revisions(&self) -> impl Iterator<Item = TextureRevision> + '_ {
        self.material
            .properties
            .textures
            .iter()
            .map(|(_, slot)| TextureRevision::of(&slot.texture, self.snapshot, self.stored))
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
            revision: 0,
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
        let mut material = source.build(&mut local, host_names);
        material.revision = source.revision();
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

/// One queue variant of a material; pass selection uses the same shader for every consumer.
#[derive(Clone, Copy)]
pub(in crate::offscreen) struct Binding<'a> {
    pub(in crate::offscreen) named: MaterialId,
    pub(in crate::offscreen) info: &'a ShaderInfo,
    pub(in crate::offscreen) queue: i32,
}

impl<'a> Mapper<'a> {
    /// The frame's material and the number of passes in its shader.
    pub(in crate::offscreen) fn material_and_passes(
        &mut self,
        id: WorldMaterialId,
    ) -> Result<(MaterialId, usize), Skip> {
        let binding = self.material_binding(id, None)?;
        Ok((binding.named, binding.info.passes))
    }

    pub(in crate::offscreen) fn material(
        &mut self,
        id: WorldMaterialId,
        queue: Option<i32>,
    ) -> Result<MaterialId, Skip> {
        Ok(self.material_binding(id, queue)?.named)
    }

    pub(in crate::offscreen) fn material_binding(
        &mut self,
        id: WorldMaterialId,
        queue: Option<i32>,
    ) -> Result<Binding<'a>, Skip> {
        let cache = self.storage.cache_drain();
        let key = (id, queue);
        if cache && let Some(&known) = self.drain.materials.get(&key) {
            return known;
        }
        let binding = self.bind_material(id, queue);
        if cache {
            self.drain.materials.insert(key, binding);
        }
        binding
    }

    fn bind_material(
        &mut self,
        id: WorldMaterialId,
        queue: Option<i32>,
    ) -> Result<Binding<'a>, Skip> {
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
        let source = Source {
            material,
            info,
            available: self.available,
            stored: self.textures.stored,
            snapshot: self.snapshot,
        };
        let binding = Binding {
            named,
            info,
            queue: queue.unwrap_or_else(|| source.own_queue()),
        };
        if self.storage.materials_written.insert(named) {
            let mapped = self.map_material(id, &source);
            self.write_material(binding, &mapped);
        }
        Ok(binding)
    }

    fn write_material(&mut self, binding: Binding<'_>, mapped: &Arc<Material>) {
        // A recycled variant number can name a different source or queue in the next drain.
        // Every variant must check the source allocation, even if another variant just rebuilt it.
        let origin = Arc::downgrade(mapped);
        let known = self.storage.material_sources.get(&binding.named);
        if known.is_some_and(|old| old.ptr_eq(&origin))
            && self
                .frame
                .materials
                .get(&binding.named)
                .is_some_and(|old| old.render_queue == binding.queue)
        {
            return;
        }
        let mut value = mapped.as_ref().clone();
        value.render_queue = binding.queue;
        self.frame.materials.insert(binding.named, value);
        self.storage.material_sources.insert(binding.named, origin);
    }

    fn map_material(&mut self, id: WorldMaterialId, source: &Source<'_>) -> Arc<Material> {
        let Some(cache) = &mut self.materials else {
            #[cfg(test)]
            {
                self.report.material_rebuilds += 1;
            }
            let material = source.build(&mut self.textures, &host_filled(&self.settings.supplied));
            return Arc::new(material);
        };
        let entry = cache.entries.entry(id);
        let held = match entry {
            Entry::Occupied(entry) if entry.get().matches(source) => entry.into_mut(),
            entry => {
                #[cfg(test)]
                {
                    self.report.material_rebuilds += 1;
                }
                entry
                    .insert_entry(Mapped::new(
                        source,
                        &self.textures,
                        &host_filled(&self.settings.supplied),
                    ))
                    .into_mut()
            }
        };
        self.textures.apply_notes(&held.notes);
        Arc::clone(&held.material)
    }
}
