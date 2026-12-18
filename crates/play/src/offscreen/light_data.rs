//! `unity_LightData`: the factor of the main light that a draw sends to its shaders.
//!
//! Old World's shaders (`Mohawk/Terrain/TerrainShader` and `Mohawk/StandardShader`) compute the
//! main light as `_MainLightColor.rgb * (shadowAtten * unity_LightData.z * saturate(dot(N,
//! _MainLightPosition.xyz)))`, and every stage of theirs that reads `unity_LightData` reads only
//! `.z`. A draw gets `(0, 0, z, 0)` with `z` 1 when the main light affects its renderer and 0
//! when it does not.
//!
//! The main light of a view is the first directional light, in component order, whose culling
//! mask shares a layer with the view's culling mask. It affects the renderers on the layers of
//! its own culling mask. A frame with no directional light has no main light and the draws leave
//! the name to the layers below (a `--global` value, or zero). A frame that has one gives every
//! draw a value, so a view that picks no main light, or one that misses the renderer's layer,
//! draws it with `z` 0.
//!
//! Where the view comes from depends on the draw:
//!
//! * A drawing list's item takes the culling mask of the culling result the list draws from, so
//!   one renderer is lit by the main light each of its culling results picks.
//! * A renderer a camera render draws is shared by every camera of the frame that sees its layer,
//!   so it has one value: the one the cameras agree on, and 0 when they pick different results.
//!   A camera a script sets up after the frame's renderers were made does not count.
//! * Mesh, procedural and batch draws use the frame light: `z` is 1 when the frame has a main light.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_world_simulation::graphics::WorldLight;

use super::builtins::{draw_layer, instanced_draw_layer};
use super::frame::Mapper;
use crate::scene_light::main_light_index;

pub const LIGHT_DATA: &str = "unity_LightData";

/// Whether bit `layer` of a layer mask is set.
pub(super) fn has_layer(mask: u32, layer: u32) -> bool {
    mask.checked_shr(layer).is_some_and(|bits| bits & 1 == 1)
}

/// The main light a view with a culling mask picks, as far as a draw can tell.
#[derive(Clone, Copy, Debug)]
pub(super) struct MainLight {
    /// The frame has a directional light, so every draw gets a value.
    exists: bool,
    /// The masks of the directional light the view picks, if it picks one.
    picked: Option<LightMasks>,
}

#[derive(Clone, Copy, Debug)]
struct LightMasks {
    culling: u32,
    rendering: u32,
}

impl MainLight {
    /// What the view with culling mask `mask` picks among `lights`.
    pub(super) fn picked_by(lights: &[WorldLight], mask: u32) -> Self {
        let all = lights.iter().map(|light| &light.settings);
        let mut sharing = all
            .clone()
            .filter(|settings| settings.culling_mask & mask != 0);
        let picked = main_light_index(sharing.clone())
            .and_then(|index| sharing.nth(index))
            .map(|settings| LightMasks {
                culling: settings.culling_mask,
                rendering: settings.rendering_layer_mask,
            });
        Self {
            exists: main_light_index(all).is_some(),
            picked,
        }
    }

    /// Whether the main light affects a renderer on `layer`, or `None` with no main light in the
    /// frame.
    pub(super) fn affects(&self, layer: u32) -> Option<bool> {
        self.exists.then(|| {
            self.picked
                .is_some_and(|light| has_layer(light.culling, layer))
        })
    }

    /// Whether the picked main light affects the renderer's ordinary and rendering layers.
    pub(super) fn affects_rendering_layer(&self, layer: u32, rendering_mask: u32) -> Option<bool> {
        self.exists.then(|| {
            self.picked.is_some_and(|light| {
                has_layer(light.culling, layer) && light.rendering & rendering_mask != 0
            })
        })
    }
}

/// Adds `unity_LightData` to `layer` as `(0, 0, 1, 0)` when `lit` says the main light affects the
/// draw and `(0, 0, 0, 0)` when it does not. `None` adds nothing.
pub(super) fn add_light_data(layer: &mut PropertyLayer, lit: Option<bool>) {
    if let Some(lit) = lit {
        let factor = if lit { 1.0 } else { 0.0 };
        layer
            .values
            .set_static(LIGHT_DATA, PropertyValue::Vector([0.0, 0.0, factor, 0.0]));
    }
}

/// The per-draw values of a renderer at `local_to_world` that the cameras agreed to light as `lit`
/// says.
pub(super) fn lit_draw_layer(local_to_world: &[f32; 16], lit: Option<bool>) -> PropertyLayer {
    let mut per_draw = draw_layer(local_to_world);
    add_light_data(&mut per_draw, lit);
    per_draw
}

/// Whether the main light `main` affects a list item for the renderer on `layer`, which is all
/// that the values the item carries above its renderer's own depend on.
pub(super) fn item_lit(main: &MainLight, layer: u32, rendering_mask: Option<u32>) -> Option<bool> {
    rendering_mask.map_or_else(
        || main.affects(layer),
        |mask| main.affects_rendering_layer(layer, mask),
    )
}

/// The values a list item carries above its renderer's own when the main light affects it as
/// `lit` says. Only three layers exist, so a storage keeps them and items share them.
pub(super) fn item_layer(
    held: &mut [Option<Arc<PropertyLayer>>; 3],
    lit: Option<bool>,
) -> Arc<PropertyLayer> {
    let slot = match lit {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    Arc::clone(held[slot].get_or_insert_with(|| {
        let mut values = PropertyLayer::default();
        add_light_data(&mut values, lit);
        Arc::new(values)
    }))
}

/// What one mapping pass has worked out about the main light, so thousands of renderers do not
/// each repeat it. The picks depend only on the lights, which a pass does not change. The
/// agreement of the cameras also depends on the frame's cameras, so whoever adds a camera must
/// call [`Self::cameras_changed`].
#[derive(Debug, Default)]
pub(super) struct LightMemo {
    /// The main light each camera culling mask picks.
    picks: RefCell<HashMap<u32, MainLight>>,
    /// What the cameras agree on for a (layer, rendering layer mask).
    agreements: RefCell<HashMap<(u32, u32), Option<bool>>>,
    /// Set by tests to compare against the plain computation.
    bypassed: bool,
    counts: std::cell::Cell<[usize; 3]>,
}

impl LightMemo {
    /// A memo that recomputes every answer.
    #[cfg(test)]
    pub(super) fn bypassed() -> Self {
        Self {
            bypassed: true,
            ..Self::default()
        }
    }

    /// The frame's cameras changed, so the agreements no longer hold.
    pub(super) fn cameras_changed(&self) {
        self.agreements.borrow_mut().clear();
    }

    /// What the view with culling mask `mask` picks among `lights`.
    pub(super) fn main_light(&self, lights: &[WorldLight], mask: u32) -> MainLight {
        if self.memoizes()
            && let Some(known) = self.picks.borrow().get(&mask)
        {
            return *known;
        }
        self.count(0);
        let picked = MainLight::picked_by(lights, mask);
        if self.memoizes() {
            self.picks.borrow_mut().insert(mask, picked);
        }
        picked
    }

    /// The agreement of the frame's cameras on `layer` and `rendering_mask`, from `compute` when
    /// the pass has not worked it out since the cameras last changed.
    fn agreement(&self, key: (u32, u32), compute: impl FnOnce() -> Option<bool>) -> Option<bool> {
        if self.memoizes()
            && let Some(known) = self.agreements.borrow().get(&key)
        {
            return *known;
        }
        self.count(1);
        let agreed = compute();
        if self.memoizes() {
            self.agreements.borrow_mut().insert(key, agreed);
        }
        agreed
    }

    const fn memoizes(&self) -> bool {
        !self.bypassed
    }

    fn count(&self, which: usize) {
        let mut counts = self.counts.get();
        counts[which] += 1;
        self.counts.set(counts);
    }

    /// How many main-light picks, agreement computations and renderer per-draw layers the pass
    /// made.
    pub(super) fn counts(&self) -> [usize; 3] {
        self.counts.get()
    }
}

impl Mapper<'_> {
    /// The per-draw values of the renderer on `layer` at `local_to_world`. The renderer is shared
    /// by the frame's cameras, so its light factor is the one they agree on.
    pub(super) fn renderer_draw(
        &self,
        local_to_world: &[f32; 16],
        layer: u32,
        rendering_mask: u32,
    ) -> PropertyLayer {
        #[cfg(test)]
        self.count_renderer_draw();
        lit_draw_layer(local_to_world, self.cameras_agree_on(layer, rendering_mask))
    }

    /// Counts a renderer's per-draw layer built, for the tests that check one is not built again.
    pub(super) fn count_renderer_draw(&self) {
        self.light_memo.count(2);
    }

    /// The per-draw values of a draw with no layer at `local_to_world`.
    pub(super) fn layerless_draw(&self, local_to_world: &[f32; 16]) -> PropertyLayer {
        Self::layerless_draw_lit(local_to_world, self.layerless_light())
    }

    /// Whether the frame has a main light for a draw with no layer, the only input of the light
    /// factor of its per-draw values.
    pub(super) fn layerless_light(&self) -> bool {
        self.light_memo
            .main_light(&self.snapshot.lights, u32::MAX)
            .exists
    }

    /// The per-draw values of a draw with no layer at `local_to_world` under light answer `lit`.
    pub(super) fn layerless_draw_lit(local_to_world: &[f32; 16], lit: bool) -> PropertyLayer {
        let mut per_draw = draw_layer(local_to_world);
        add_light_data(&mut per_draw, lit.then_some(true));
        per_draw
    }

    /// The per-draw values of a batch draw under light answer `lit`.
    pub(super) fn layerless_batch_lit(lit: bool) -> PropertyLayer {
        let mut per_draw = instanced_draw_layer();
        add_light_data(&mut per_draw, lit.then_some(true));
        per_draw
    }

    /// What the cameras of the frame that see `layer` say of the main light: their common answer,
    /// 0 when they differ, and nothing when no camera sees the layer.
    pub(super) fn cameras_agree_on(&self, layer: u32, rendering_mask: u32) -> Option<bool> {
        self.light_memo.agreement((layer, rendering_mask), || {
            self.compute_agreement(layer, rendering_mask)
        })
    }

    fn compute_agreement(&self, layer: u32, rendering_mask: u32) -> Option<bool> {
        let says: Vec<Option<bool>> = self
            .frame
            .cameras
            .values()
            .filter(|camera| has_layer(camera.culling_mask, layer))
            .map(|camera| {
                self.light_memo
                    .main_light(&self.snapshot.lights, camera.culling_mask)
                    .affects_rendering_layer(layer, rendering_mask)
            })
            .collect();
        let first = says.first().copied()?;
        if says.iter().all(|other| *other == first) {
            first
        } else {
            Some(false)
        }
    }
}
