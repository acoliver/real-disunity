//! Stored meshes and textures for offscreen draw fixtures.

use std::collections::BTreeMap;

use worldrunner_disunity_runtime::{MeshChannels, PlayerTexture, TextureSampler};

use crate::offscreen::assets::{AssetError, Assets};

/// The assets the host stores, by identity.
pub(super) struct Meshes {
    pub(super) meshes: BTreeMap<u64, MeshChannels>,
    pub(super) textures: BTreeMap<u64, PlayerTexture>,
}

impl Assets for Meshes {
    fn mesh(&self, identity: u64, known: u64) -> Result<Option<MeshChannels>, AssetError> {
        Ok(self
            .meshes
            .get(&identity)
            .filter(|mesh| mesh.generation != known)
            .cloned())
    }

    fn texture(&self, identity: u64, known: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Ok(self
            .textures
            .get(&identity)
            .filter(|texture| texture.generation != known)
            .cloned())
    }

    fn sampler(&self, _: u64) -> Result<Option<TextureSampler>, AssetError> {
        Ok(None)
    }
}

pub(super) fn stored(meshes: impl IntoIterator<Item = (u64, MeshChannels)>) -> Meshes {
    Meshes {
        meshes: meshes.into_iter().collect(),
        textures: BTreeMap::new(),
    }
}
