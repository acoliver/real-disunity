//! Retained UI replacements only when the available draws, image generations or viewport change.
#[cfg(test)]
#[path = "player_ui_order_tests.rs"]
mod tests;

use crate::{
    PlayError, gpu_player::UiOffer, offscreen::UiFrame, player_textures::PlayerTextures,
    player_ui_materials::GameMaterials,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use worldrunner_render_plan::simulation::SpriteTextures;
use worldrunner_render_scene::simulation::{CoverageCache, UiOverlay, UiTarget};
use worldrunner_scene_viewer::RetainedUpdate;
use worldrunner_world_simulation::graphics::RenderTextureId;
use worldrunner_world_simulation::ui::{
    UiTexture,
    presentation::{UiDraw, UiDrawKind, UiLayers, UiPresentation},
};

/// The textures the UI's graphics draw, by identity.
pub(crate) fn graphic_textures(plan: &UiPresentation) -> impl Iterator<Item = u64> + '_ {
    plan.draws.iter().filter_map(|draw| match draw.texture {
        Some(UiTexture::Image(id)) => Some(id),
        _ => None,
    })
}

/// The render textures that draws with a material read.
fn material_targets(plan: &UiPresentation) -> impl Iterator<Item = RenderTextureId> + '_ {
    plan.draws
        .iter()
        .filter_map(|draw| match (draw.material, draw.texture) {
            (Some(_), Some(UiTexture::Target(id))) => Some(id),
            _ => None,
        })
}

/// The screen the UI is drawn over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Screen {
    /// The size of the screen in pixels.
    pub size: [u32; 2],
    /// The largest side a texture of the device may have, which the layer atlas grows up to.
    pub max_texture: u32,
}

impl Screen {
    pub(crate) fn layers(self, plan: &UiPresentation) -> UiLayers {
        plan.layers(self.size, self.max_texture)
    }
}

#[derive(Default)]
pub(crate) struct PlayerUi {
    plan: Option<UiPresentation>,
    generations: BTreeMap<u64, u64>,
    screen: Screen,
    reported: BTreeSet<(UiTexture, &'static str)>,
    materials: GameMaterials,
    /// The plan the UI frame was built from, and the frame.
    prepared: Option<(UiPresentation, Screen)>,
    layers: UiLayers,
    /// The expanded glyph atlases of the last overlay, shared with the next one while unchanged.
    coverage: CoverageCache,
    frame: Option<UiFrame>,
    /// The render textures the last offer could not give, whose draws the next preparation leaves
    /// out at once so the frame's runs match the overlay's.
    gone: BTreeSet<RenderTextureId>,
    /// The render textures the last offer held no written pixels of, with the reason. The
    /// preparation leaves out their draws with a material until an offer holds some.
    blank: BTreeMap<RenderTextureId, &'static str>,
    #[cfg(test)]
    pub(crate) updates: u64,
    /// The times the layers were packed and the UI frame built.
    #[cfg(test)]
    pub(crate) frames: u64,
}

impl PlayerUi {
    /// The viewer discarded queued overlays. Keep the prepared frame, but resend its overlay.
    pub(crate) fn invalidate_overlay(&mut self) {
        self.plan = None;
    }

    /// Leaves out of `plan` the draws that cannot be drawn now and builds the UI frame of the
    /// runs of those that a game's shader draws, before the player records its frame so that the
    /// frame can carry the UI frame's work. [`Self::update`] builds the overlay from the plan
    /// after the render textures were offered, and builds the frame again only when that plan
    /// or screen differs from the preparation.
    pub(crate) fn prepare(
        &mut self,
        plan: &mut UiPresentation,
        screen: Screen,
        textures: &SpriteTextures,
        player: &PlayerTextures,
        mut report: impl FnMut(String),
    ) -> Result<(), String> {
        let wanted: BTreeSet<_> = material_targets(plan).collect();
        self.blank.retain(|id, _| wanted.contains(id));
        plan.draws.retain(|draw| match draw.texture {
            Some(UiTexture::Target(id)) => !self.gone.contains(&id),
            _ => true,
        });
        clip_camera_draws(plan, screen);
        self.materials.admit(plan);
        self.materials.withhold(plan, &self.blank, &mut report);
        check_camera_images(plan, textures, player)?;
        self.available(plan, textures, player, &mut report);
        self.stage_frame(plan, screen, report);
        Ok(())
    }

    /// The overlay for `plan`, when the draws that can be drawn, their images or the viewport
    /// changed since the last one. The draws of a game's shader are planned into runs for the UI
    /// frame ([`Self::frame`]), which draws them every frame, and the overlay shows the runs.
    pub(crate) fn update(
        &mut self,
        mut plan: UiPresentation,
        screen: Screen,
        textures: &SpriteTextures,
        player: &PlayerTextures,
        mut report: impl FnMut(String),
    ) -> Result<Option<RetainedUpdate>, PlayError> {
        clip_camera_draws(&mut plan, screen);
        self.materials.admit(&mut plan);
        self.available(&mut plan, textures, player, &mut report);
        self.stage_frame(&plan, screen, report);
        let generations = graphic_textures(&plan)
            .map(|id| (id, player.generation(id)))
            .collect();
        if self.plan.as_ref() == Some(&plan)
            && self.generations == generations
            && self.screen == screen
        {
            return Ok(None);
        }
        let overlay = UiOverlay::from_presentation_cached(
            &plan,
            &textures.textures,
            &self.layers,
            &mut self.coverage,
        )
        .map_err(|error| PlayError::Invalid(format!("the player UI cannot be drawn: {error}")))?;
        self.plan = Some(plan);
        self.generations = generations;
        self.screen = screen;
        #[cfg(test)]
        {
            self.updates += 1;
        }
        Ok(Some(RetainedUpdate::Ui(Arc::new(overlay))))
    }

    /// The work that draws the runs of the last prepared plan, which the player records every
    /// frame because a shader may read the time.
    pub(crate) fn frame(&self) -> Option<&UiFrame> {
        self.frame.as_ref()
    }

    /// The draws with a game material in the last frame, by shader.
    pub(crate) fn game_material_draws(&self) -> &BTreeMap<String, usize> {
        self.materials.by_shader()
    }

    fn stage_frame(&mut self, plan: &UiPresentation, screen: Screen, report: impl FnMut(String)) {
        if self
            .prepared
            .as_ref()
            .is_some_and(|(held, viewport)| *viewport == screen && same_preparation(held, plan))
        {
            return;
        }
        self.layers = screen.layers(plan);
        self.materials.name_too_large(plan, &self.layers, report);
        self.frame = UiFrame::new(plan, &self.layers, screen.size);
        self.prepared = Some((plan.clone(), screen));
        #[cfg(test)]
        {
            self.frames += 1;
        }
    }

    /// The render textures to ask for although no draw of the prepared plan reads them.
    pub(crate) fn withheld_targets(&self) -> impl Iterator<Item = RenderTextureId> + '_ {
        self.blank.keys().copied()
    }

    /// Leaves out the draws with a material whose render texture has no written pixels, and
    /// remembers those textures for the next preparation.
    fn withhold_blank_targets(
        &mut self,
        plan: &mut UiPresentation,
        offers: &[(RenderTextureId, UiOffer)],
        report: &mut impl FnMut(String),
    ) {
        let blank: BTreeMap<_, _> = offers
            .iter()
            .filter_map(|(id, offer)| offer.blank_reason().map(|reason| (*id, reason)))
            .collect();
        let still = material_targets(plan)
            .chain(self.withheld_targets())
            .filter_map(|id| blank.get(&id).map(|reason| (id, *reason)))
            .collect();
        self.materials.withhold(plan, &blank, report);
        self.blank = still;
    }

    /// Keeps the draws of the render textures `offers` answer for, leaves out the others and
    /// names each of those once, and returns the textures the remaining draws read for the viewer
    /// to bind. A texture no frame has written yet stays in: the viewer draws it as transparent
    /// until one does. A draw with a material is instead left out while its texture holds no
    /// written pixels, and its material named once.
    pub(crate) fn offer_targets(
        &mut self,
        plan: &mut UiPresentation,
        offers: Vec<(RenderTextureId, UiOffer)>,
        mut report: impl FnMut(String),
    ) -> Vec<UiTarget> {
        self.materials.admit(plan);
        self.withhold_blank_targets(plan, &offers, &mut report);
        let read: BTreeSet<_> = plan
            .draws
            .iter()
            .filter_map(|draw| match draw.texture {
                Some(UiTexture::Target(id)) => Some(id),
                _ => None,
            })
            .collect();
        let mut shown = Vec::new();
        let mut gone = BTreeMap::new();
        for (id, offer) in offers.into_iter().filter(|(id, _)| read.contains(id)) {
            match offer {
                UiOffer::Written(target) => shown.push(target),
                UiOffer::Unwritten(target) => {
                    if self.reported.insert((UiTexture::Target(id), "unwritten")) {
                        report(format!(
                            "UI render texture {id:?} shows nothing until a frame draws it"
                        ));
                    }
                    shown.push(target);
                }
                UiOffer::Unavailable(reason) => {
                    gone.insert(id, reason);
                }
            }
        }
        plan.draws.retain(|draw| {
            let Some(UiTexture::Target(id)) = draw.texture else {
                return true;
            };
            let Some(reason) = gone.get(&id) else {
                return true;
            };
            if self.reported.insert((UiTexture::Target(id), reason)) {
                report(format!("UI render texture {id:?} is left out: {reason}"));
            }
            false
        });
        self.gone = gone.into_keys().collect();
        shown
    }

    /// Leaves out the draws that cannot be drawn now. A graphic the engine draws needs its image in
    /// `textures`. An authored overlay draw uses the program's textures and is left out only if
    /// the managed host never stored its image. Camera material draws with unavailable images
    /// have already refused in preparation. Each image left out is named once.
    fn available(
        &mut self,
        plan: &mut UiPresentation,
        textures: &SpriteTextures,
        player: &PlayerTextures,
        report: &mut impl FnMut(String),
    ) {
        plan.draws.retain(|draw| {
            if draw.kind != UiDrawKind::Graphic {
                return true;
            }
            let Some(UiTexture::Image(id)) = draw.texture else {
                return true;
            };
            if textures.textures.contains_key(&id)
                || (draw.material.is_some() && !player.never_stored(id))
            {
                return true;
            }
            let reason = player.unavailable_reason(id);
            let reason = if draw.material.is_some() {
                format!("graphic has a game material; {reason}")
            } else {
                reason
            };
            if self.reported.insert((UiTexture::Image(id), "left out")) {
                report(format!("UI image {id} is left out: {reason}"));
            }
            false
        });
    }
}

/// Whether the frame prepared from `held` also draws `plan`: the same draws with every float
/// equal bit for bit, so a sign of zero counts, and the same streams and shader names. Glyph
/// coverage stays out because the frame never bakes its bytes. `update` still compares it, so a
/// coverage change refreshes the overlay without repacking layers or rebuilding the frame.
fn same_preparation(held: &UiPresentation, plan: &UiPresentation) -> bool {
    held.draws.len() == plan.draws.len()
        && held
            .draws
            .iter()
            .zip(&plan.draws)
            .all(|(old, new)| old == new && float_bits(old).eq(float_bits(new)))
        && held.streams == plan.streams
        && held.shaders == plan.shaders
}

/// The bit patterns of every float of `draw`.
fn float_bits(draw: &UiDraw) -> impl Iterator<Item = u32> + '_ {
    let blur = match draw.kind {
        UiDrawKind::BackBuffer(blur) => Some([blur.radius_px, blur.scale.x, blur.scale.y]),
        _ => None,
    };
    let distance = draw.distance_field.map(|style| {
        let [r, g, b, a] = style.effect_color;
        [style.spread_px, style.radius_px, r, g, b, a]
    });
    draw.corners
        .iter()
        .flatten()
        .chain(&draw.uv_rect)
        .chain(&draw.color)
        .chain([&draw.desaturation, &draw.gamma])
        .chain(
            draw.extra_uv
                .iter()
                .flat_map(|extra| extra.uv0_zw.iter().chain(&extra.uv1)),
        )
        .chain(draw.triangle_uv.iter().flatten().flatten())
        .chain(draw.corner_colors.iter().flatten().flatten())
        .chain(
            draw.canvas_camera
                .iter()
                .map(|owner| &owner.world_per_pixel),
        )
        .copied()
        .chain(blur.into_iter().flatten())
        .chain(distance.into_iter().flatten())
        .map(f32::to_bits)
}

fn clip_camera_draws(plan: &mut UiPresentation, screen: Screen) {
    plan.draws.retain(|draw| {
        draw.canvas_camera.is_none()
            || draw.material.is_none()
            || draw.has_visible_bounds(screen.size)
    });
}

fn check_camera_images(
    plan: &UiPresentation,
    textures: &SpriteTextures,
    player: &PlayerTextures,
) -> Result<(), String> {
    for draw in &plan.draws {
        if let (Some(owner), Some(material), Some(UiTexture::Image(id))) =
            (draw.canvas_camera, draw.material, draw.texture)
            && draw.kind == UiDrawKind::Graphic
            && !textures.textures.contains_key(&id)
            && !player.has_offscreen_image(id)
        {
            return Err(format!(
                "missing UI image {id} for camera {:?}, canvas layer {}, material {:?}: {}",
                owner.camera,
                owner.layer,
                material.id,
                player.unavailable_reason(id)
            ));
        }
    }
    Ok(())
}
