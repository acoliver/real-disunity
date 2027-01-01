//! The render textures the UI reads, as the viewer or a capture is given them.

use std::collections::BTreeSet;
use worldrunner_disunity_runtime::DisunityHost;
use worldrunner_render_scene::simulation::UiTarget;
use worldrunner_world_simulation::graphics::{RenderTextureId, WorldSampler};
use worldrunner_world_simulation::ui::presentation::UiPresentation;

use super::PlayerGpu;
use crate::{offscreen::sampler_of_world_plan, player_ui::target_textures};

/// What the host holds of a render texture a UI draw reads.
#[derive(Clone, Debug)]
pub(crate) enum UiOffer {
    /// A frame the host built wrote the texture.
    Written(UiTarget),
    /// The texture exists in the world and no frame has drawn it yet, or the host holds no storage
    /// for it: the overlay shows transparent black.
    Unwritten(UiTarget),
    /// The draw is left out, for this reason: the world no longer holds the render texture
    /// (`destroyed`), the overlay cannot sample what the host holds (the name of the
    /// `UiTargetRefusal`), or the run has no GPU work (`no-gpu`).
    Unavailable(&'static str),
}

impl PlayerGpu {
    /// Answers for each render texture the draws of `plan` read and each of `gone`, whose draws
    /// were left out of `plan`, with the sampler `host`'s world holds for it.
    pub(crate) fn ui_offers(
        &self,
        host: &DisunityHost,
        plan: &UiPresentation,
        gone: &BTreeSet<RenderTextureId>,
    ) -> Vec<(RenderTextureId, UiOffer)> {
        let mut ids: BTreeSet<_> = target_textures(plan).collect();
        ids.extend(gone);
        self.ui_textures(ids, |id| {
            host.render_texture(id.to_bits())
                .ok()
                .map(|held| WorldSampler {
                    wrap_u: held.wrap_u,
                    wrap_v: held.wrap_v,
                    wrap_w: held.wrap_w,
                    filter: held.filter,
                    aniso_level: held.aniso_level,
                    mip_bias: held.mip_bias,
                })
        })
    }

    /// Answers for each render texture of `ids`. `describe` gives the sampler the world holds for
    /// a render texture, or `None` when the world holds none by that id, which is a texture the
    /// managed side destroyed.
    pub(crate) fn ui_textures(
        &self,
        ids: impl IntoIterator<Item = RenderTextureId>,
        mut describe: impl FnMut(RenderTextureId) -> Option<WorldSampler>,
    ) -> Vec<(RenderTextureId, UiOffer)> {
        ids.into_iter()
            .map(|id| {
                let offer = match describe(id) {
                    None => UiOffer::Unavailable("destroyed"),
                    Some(sampler) => {
                        let read = self.host().render_texture_for_ui(id);
                        match UiTarget::new(id, read.texture, sampler_of_world_plan(&sampler)) {
                            Ok(target) if read.written => UiOffer::Written(target),
                            Ok(target) => UiOffer::Unwritten(target),
                            Err(refusal) => UiOffer::Unavailable(refusal.reason()),
                        }
                    }
                };
                (id, offer)
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "ui_offer_tests.rs"]
mod tests;
