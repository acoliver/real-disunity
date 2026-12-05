//! The asset reads a flush handler shares with [`crate::DisunityHost`]: mesh channels, player
//! textures and their samplers. The world is borrowed by the managed call a flush runs inside, so
//! a handler that meets a mesh or texture for the first time during a flush reads it here.
use crate::{GpuFlush, HostError, MeshChannels, PlayerTexture, StoredAssetReader, TextureSampler};

impl StoredAssetReader for GpuFlush<'_> {
    fn mesh_channels_since(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<MeshChannels>, HostError> {
        crate::mesh_channels::read_channels(
            self.world,
            self.calls.mesh_channels,
            identity,
            known_generation,
            |result| self.check(result),
        )
    }

    fn player_texture(
        &self,
        identity: u64,
        known_generation: u64,
    ) -> Result<Option<PlayerTexture>, HostError> {
        crate::textures::read_texture(
            self.world,
            self.calls.texture,
            identity,
            known_generation,
            |result| self.check(result),
        )
    }

    fn texture_sampler(&self, identity: u64) -> Result<Option<TextureSampler>, HostError> {
        crate::textures::read_sampler(self.world, self.calls.sampler, identity, |result| {
            self.check(result)
        })
    }
}
