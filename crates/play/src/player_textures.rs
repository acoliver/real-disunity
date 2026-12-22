//! Brings the textures a player's managed code stored into the scene textures a frame draws with.
#[cfg(test)]
#[path = "player_textures_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "player_ui_tests.rs"]
mod ui_tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use worldrunner_disunity_runtime::{
    DisunityHost, PlayerTexture, StoredAssetReader, TextureSampler,
};
use worldrunner_render_plan::simulation::SpriteTextures;

use crate::{
    PlayError,
    offscreen::{sampler_of_stored_plan, stored_texture, texture_of},
    textures::{BlockPath, player_scene_texture},
};

/// Player textures take renderer identities from here up; the managed engine allocates them.
pub const FIRST_PLAYER_TEXTURE: u64 = 1 << 40;

/// Which generation of each player texture the scene textures hold.
#[derive(Debug, Default)]
pub struct PlayerTextures {
    generations: BTreeMap<u64, u64>,
    /// The sampler generation of each player texture the scene textures hold. The sampler has its
    /// own generation, so a sampler-only change is visible even when the texture is unchanged.
    sampler_generations: BTreeMap<u64, u64>,
    reported: BTreeSet<u64>,
    failures: BTreeMap<u64, String>,
    /// Stored images the offscreen source builder accepts without a sprite texture.
    offscreen_images: BTreeSet<u64>,
    /// The textures converted again since [`PlayerTextures::take_changed`] last ran.
    changed: BTreeSet<u64>,
    /// Whether the device the textures go to samples block-compressed textures.
    blocks: bool,
}

impl PlayerTextures {
    /// Converts for a device with `features`: stored DXT1, DXT5 and BC4 textures stay
    /// block-compressed when the device samples blocks and are decoded to RGBA8 otherwise.
    #[must_use]
    pub fn for_features(features: wgpu::Features) -> Self {
        Self {
            blocks: features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            ..Self::default()
        }
    }

    fn block_path(&self) -> BlockPath {
        if self.blocks {
            BlockPath::Dds
        } else {
            BlockPath::Rgba8
        }
    }

    pub(crate) fn generation(&self, identity: u64) -> u64 {
        self.generations.get(&identity).copied().unwrap_or(0)
    }

    /// Whether the managed host stored texture `identity` and its conversion failed.
    pub(crate) fn conversion_failed(&self, identity: u64) -> bool {
        self.failures.contains_key(&identity)
    }

    /// Whether `identity` names a player texture the managed host never stored, which no draw
    /// path can read.
    pub(crate) fn never_stored(&self, identity: u64) -> bool {
        identity >= FIRST_PLAYER_TEXTURE && !self.failures.contains_key(&identity)
    }

    /// Whether an authored camera draw can source this image without a converted sprite.
    pub(crate) fn has_offscreen_image(&self, identity: u64) -> bool {
        identity < FIRST_PLAYER_TEXTURE || self.offscreen_images.contains(&identity)
    }

    pub(crate) fn unavailable_reason(&self, identity: u64) -> String {
        if identity < FIRST_PLAYER_TEXTURE {
            return "scene texture identity is absent from the sprite textures".into();
        }
        if let Some(error) = self.failures.get(&identity) {
            return format!("texture conversion failed: {error}");
        }
        "no texture was stored by the managed host".into()
    }

    /// The textures converted new or again since the last call.
    pub fn take_changed(&mut self) -> BTreeSet<u64> {
        std::mem::take(&mut self.changed)
    }

    /// Converts each player texture among the `shown` identities that is new or changed since the last
    /// call into `textures`. A texture that cannot be converted is named once on stderr and left
    /// out, so its quads stay unresolved.
    pub fn refresh(
        &mut self,
        host: &DisunityHost,
        shown: impl IntoIterator<Item = u64>,
        textures: &mut SpriteTextures,
    ) -> Result<(), PlayError> {
        let shown: BTreeSet<u64> = shown
            .into_iter()
            .filter(|identity| *identity >= FIRST_PLAYER_TEXTURE)
            .collect();
        for identity in shown {
            let sampler = host.texture_sampler(identity)?;
            let known = self.generations.get(&identity).copied().unwrap_or(0);
            let stored = host.player_texture(identity, known)?;
            self.refresh_one(identity, stored, sampler, textures);
        }
        Ok(())
    }

    pub(crate) fn refresh_one(
        &mut self,
        identity: u64,
        stored: Option<PlayerTexture>,
        sampler: Option<TextureSampler>,
        textures: &mut SpriteTextures,
    ) {
        let Some(stored) = stored else {
            if let Some(found) = sampler
                && self.sampler_generation(identity) != found.generation
            {
                self.rewrap_sampler(identity, &found, textures);
            }
            return;
        };
        self.convert(identity, &stored, sampler.as_ref(), textures);
    }

    fn sampler_generation(&self, identity: u64) -> u64 {
        self.sampler_generations
            .get(&identity)
            .copied()
            .unwrap_or(0)
    }

    /// Replaces the sampler of the held scene texture with the one the host stored, keeping the
    /// held texels, and marks the texture changed.
    fn rewrap_sampler(
        &mut self,
        identity: u64,
        sampler: &TextureSampler,
        textures: &mut SpriteTextures,
    ) {
        let Some(held) = textures.textures.get(&identity) else {
            return;
        };
        let new_sampler = sampler_of_stored_plan(sampler);
        if held.sampler() == new_sampler {
            self.sampler_generations
                .insert(identity, sampler.generation);
            return;
        }
        let held = textures.textures.remove(&identity).expect("checked above");
        let rewrapped = Arc::unwrap_or_clone(held).with_sampler(new_sampler);
        textures.textures.insert(identity, Arc::new(rewrapped));
        self.sampler_generations
            .insert(identity, sampler.generation);
        self.changed.insert(identity);
    }

    /// Drops the converted player textures that are not in `drawn`, and forgets their
    /// generations so a later refresh converts them again.
    pub fn release_unless_drawn(&mut self, drawn: &BTreeSet<u64>, textures: &mut SpriteTextures) {
        let held: Vec<u64> = textures
            .textures
            .keys()
            .copied()
            .filter(|identity| *identity >= FIRST_PLAYER_TEXTURE && !drawn.contains(identity))
            .collect();
        for identity in held {
            textures.textures.remove(&identity);
            self.generations.remove(&identity);
            self.sampler_generations.remove(&identity);
            self.changed.remove(&identity);
        }
    }

    pub(crate) fn convert(
        &mut self,
        identity: u64,
        stored: &worldrunner_disunity_runtime::PlayerTexture,
        sampler: Option<&TextureSampler>,
        textures: &mut SpriteTextures,
    ) {
        self.generations.insert(identity, stored.generation);
        self.offscreen_images.remove(&identity);
        if let Some(found) = sampler {
            self.sampler_generations.insert(identity, found.generation);
        }
        match player_scene_texture(stored, self.block_path()) {
            Ok(scene) => {
                let scene = match sampler {
                    Some(found) => scene.with_sampler(sampler_of_stored_plan(found)),
                    None => scene,
                };
                self.failures.remove(&identity);
                textures.textures.insert(identity, Arc::new(scene));
                self.changed.insert(identity);
            }
            Err(error) => {
                // Check source conversion once per generation. GPU binding is checked at the draw.
                if let Some(id) = stored_texture(identity)
                    && texture_of(id, stored, None, true).is_ok()
                {
                    self.offscreen_images.insert(identity);
                }
                self.failures.insert(identity, error.to_string());
                textures.textures.remove(&identity);
                if self.reported.insert(identity) {
                    eprintln!("texture {identity}: {error}; its sprites are left out");
                }
            }
        }
    }
}
