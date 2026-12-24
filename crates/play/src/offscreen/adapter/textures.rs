//! Registering the stored textures a snapshot names: reading what the engine stored a new
//! generation of, uploading it, and keeping the adapter's record of it in step with what the
//! state holds.

use std::collections::BTreeSet;

use worldrunner_disunity_runtime::PlayerTexture;
use worldrunner_disunity_runtime::TextureSampler;
use worldrunner_render_program::ids::TextureId;

use super::super::assets::Assets;
use super::super::assets::sampler_of_stored;
use super::super::assets::texture_of;
use super::super::frame::Report;
use super::super::ids;
use super::super::stand_ins::StandInReason;
use super::Gpu;
use super::OffscreenAdapter;
use super::Settling;
use super::Stored;
use super::isolation::is_over_budget;
use crate::textures::PlayerTextureError;

/// What uploading a texture the engine stored came to.
#[derive(Clone, Copy)]
enum TextureUpload {
    /// It is in the state.
    Held,
    /// It cannot be uploaded for a reason that is its own or the device's, which stays so until
    /// the engine stores a new generation of it. The reason is what a draw that stands in for it
    /// says.
    Unusable(StandInReason),
    /// The storage budget refused it, which a later snapshot may find otherwise.
    OverBudget,
}

#[derive(Clone, Copy)]
struct StoredTexture<'a> {
    texture: &'a PlayerTexture,
    sampler: Option<&'a TextureSampler>,
}

#[derive(Clone, Copy)]
struct TextureGenerations {
    texture: u64,
    sampler: u64,
}

impl OffscreenAdapter {
    /// Reads, uploads and records each texture of `identities` the engine has a new generation
    /// of, or a new sampler for.
    pub(super) fn register_textures(
        &mut self,
        identities: &BTreeSet<u64>,
        assets: &dyn Assets,
        gpu: &mut Gpu<'_>,
        notes: &mut Report,
        settling: Settling,
    ) {
        for &identity in identities {
            let Some(id) = ids::stored_texture(identity) else {
                notes.count("texture:IdentityTooLarge");
                continue;
            };
            let held = self.residency.textures.get(&identity).copied();
            let stored_sampler = assets.sampler(identity).unwrap_or_else(|_| {
                notes.count("texture:SamplerRead");
                None
            });
            // A sampler that changed alone replaces the texture, whose bytes are read again.
            let sampler_changed = stored_sampler.as_ref().is_some_and(|found| {
                held.is_none_or(|held| held.sampler_generation != found.generation)
            });
            let known = held
                .filter(|_| !sampler_changed)
                .map_or(0, |held| held.generation);
            let stored = match assets.texture(identity, known) {
                Ok(Some(stored)) => stored,
                // None is a texture the engine does not hold, or one it holds unchanged.
                Ok(None) => {
                    if held.is_none() {
                        notes.count("texture:NotStored");
                    }
                    continue;
                }
                Err(_) => {
                    notes.count("texture:Read");
                    continue;
                }
            };
            let upload = self.upload_texture(
                id,
                StoredTexture {
                    texture: &stored,
                    sampler: stored_sampler.as_ref(),
                },
                gpu,
                notes,
                settling,
            );
            if matches!(upload, TextureUpload::Held)
                && let Some(bytes) = self.residency.evicted_textures.take(identity)
            {
                notes.reclaimed.reuploaded_textures += 1;
                notes.reclaimed.reuploaded_bytes += bytes;
            }
            let generations = TextureGenerations {
                texture: stored.generation,
                sampler: stored_sampler.map_or(0, |found| found.generation),
            };
            self.note_texture(identity, id, generations, upload, gpu);
        }
    }

    /// Uploads a texture the engine stored a new generation of, in place of the one held.
    fn upload_texture(
        &mut self,
        id: TextureId,
        stored: StoredTexture<'_>,
        gpu: &mut Gpu<'_>,
        notes: &mut Report,
        settling: Settling,
    ) -> TextureUpload {
        let StoredTexture {
            texture: stored,
            sampler,
        } = stored;
        let blocks = self.block_sources
            && gpu
                .runtime
                .device()
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let texture = match texture_of(id, stored, sampler.map(sampler_of_stored), blocks) {
            Ok(texture) => texture,
            Err(error) => {
                notes.fail("texture", None, &error);
                notes.count(&format!(
                    "textureformat:{} {}x{}, {} bytes",
                    crate::textures::stored_format_name(stored),
                    stored.width,
                    stored.height,
                    stored.bytes.len()
                ));
                return TextureUpload::Unusable(match error {
                    PlayerTextureError::Unsupported { .. } => StandInReason::UnsupportedFormat,
                    _ => StandInReason::ExistsNotLoaded,
                });
            }
        };
        let uploaded = self.with_room(gpu.state, gpu.runtime, notes, settling, |state, runtime| {
            state.set_texture(runtime, &texture)
        });
        match uploaded {
            Ok(()) => {
                let census = format!(
                    "stored texture {} ({}) uploaded as GraphicsFormat {}",
                    crate::textures::stored_format_name(stored),
                    if stored.linear { "linear" } else { "sRGB" },
                    texture.graphics_format
                );
                *notes.census.entry(census).or_default() += 1;
                TextureUpload::Held
            }
            Err(error) => {
                notes.fail("texture", None, &error);
                // Only a refusal for room is known to pass. Any other is read as before this
                // distinction was made: once for each generation.
                if is_over_budget(&error) {
                    TextureUpload::OverBudget
                } else {
                    TextureUpload::Unusable(StandInReason::ExistsNotLoaded)
                }
            }
        }
    }

    /// Keeps what an upload came to. The state holds the texture exactly when the adapter's entry
    /// is usable: any other outcome gives back the storage of the texture that was held, so a
    /// replacement that failed leaves no old texels behind.
    fn note_texture(
        &mut self,
        identity: u64,
        id: TextureId,
        generations: TextureGenerations,
        upload: TextureUpload,
        gpu: &mut Gpu<'_>,
    ) {
        self.residency.refused.remove(&identity);
        let usable = match upload {
            TextureUpload::Held => true,
            TextureUpload::Unusable(reason) => {
                gpu.state.release_source_texture(gpu.runtime, id);
                self.residency.refused.insert(identity, reason);
                false
            }
            TextureUpload::OverBudget => {
                // Without the generation, the engine gives the whole texture again next time.
                gpu.state.release_source_texture(gpu.runtime, id);
                self.residency.textures.remove(&identity);
                return;
            }
        };
        self.residency.textures.insert(
            identity,
            Stored {
                generation: generations.texture,
                sampler_generation: generations.sampler,
                usable,
                empty: false,
                last_named: self.epoch,
            },
        );
    }
}
