//! Scene textures a native world's sprites draw with.
pub mod mesh_instances;
use crate::SceneTexture;
use std::{collections::BTreeMap, sync::Arc};

/// Content identity to scene texture table. A sprite names its texture by this identity, and the
/// bytes follow the ordinary scene texture contract. Entries are shared, so a consumer that holds
/// an entry across updates can tell an unchanged texture from a replaced one by its allocation.
#[derive(Clone, Debug, Default)]
pub struct SpriteTextures {
    pub textures: BTreeMap<u64, Arc<SceneTexture>>,
}
