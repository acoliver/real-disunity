//! Render texture declarations visible to one offscreen frame.

use std::collections::BTreeMap;

use worldrunner_world_simulation::graphics::{RenderTextureId, WorldRenderTexture};

use super::UiFrame;

/// The world snapshot's textures and the two private UI targets, without merging their storage.
#[derive(Clone, Copy)]
pub(super) struct RenderTextures<'a> {
    world: &'a BTreeMap<RenderTextureId, WorldRenderTexture>,
    ui: Option<&'a UiFrame>,
}

impl<'a> RenderTextures<'a> {
    pub(super) fn new(
        world: &'a BTreeMap<RenderTextureId, WorldRenderTexture>,
        ui: Option<&'a UiFrame>,
    ) -> Self {
        Self { world, ui }
    }

    pub(super) fn get(self, id: RenderTextureId) -> Option<&'a WorldRenderTexture> {
        self.world.get(&id).or_else(|| self.ui?.render_texture(id))
    }

    pub(super) fn ids(self) -> impl Iterator<Item = RenderTextureId> + 'a {
        self.world.keys().copied().chain(
            self.ui
                .into_iter()
                .flat_map(|_| UiFrame::render_texture_ids()),
        )
    }
}
