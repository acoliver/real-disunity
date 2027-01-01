//! The stock surfaces a game feature draws with its own passes.
use crate::water::Water;

/// The parts of the stock scene that a game feature draws itself. A factory declares it with
/// [`GameFeatureFactory::replaces_stock`](super::GameFeatureFactory::replaces_stock), and a
/// renderer whose inventory has any such factory takes the declared parts out of its stock
/// frames from the moment it is built.
///
/// Terrain stays resident and keeps its stock shadow casters. Water settings, authored inputs,
/// and the environment remain available to game features. Stock water resources exist only while
/// the stock water passes draw the bodies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StockReplacement {
    /// The feature draws the scene's terrain surface. Every stock camera pass skips the terrain:
    /// the opaque colour pass, the depth prepass, the metadata prefixes and the capture terms.
    /// The stock shadow casters keep drawing it into the cascades, so the terrain's shadows stay
    /// in the lit frame.
    pub terrain_surface: bool,
    /// The feature draws the scene's water. The frame plans no stock water pass and no water
    /// receivers, and the screen-space reflections get no water inputs. Settings, normal-map
    /// handles, authored surface inputs, and the water environment remain available to game passes.
    /// Stock body geometry, programs, samplers, uniforms and staging are not allocated.
    pub water: bool,
    /// The feature draws the scene's reflections. The frame plans no stock screen-space
    /// reflection pass and creates none of its resources.
    pub reflections: bool,
}

impl StockReplacement {
    /// Nothing: the stock passes draw the terrain, the water and the reflections.
    pub const NONE: Self = Self {
        terrain_surface: false,
        water: false,
        reflections: false,
    };
    /// The feature draws the scene's terrain surface.
    pub const TERRAIN_SURFACE: Self = Self {
        terrain_surface: true,
        water: false,
        reflections: false,
    };
    /// The feature draws the scene's water.
    pub const WATER: Self = Self {
        terrain_surface: false,
        water: true,
        reflections: false,
    };
    /// The feature draws the scene's reflections.
    pub const REFLECTIONS: Self = Self {
        terrain_surface: false,
        water: false,
        reflections: true,
    };

    /// Everything either declares.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self {
            terrain_surface: self.terrain_surface || other.terrain_surface,
            water: self.water || other.water,
            reflections: self.reflections || other.reflections,
        }
    }

    /// The water the stock passes draw: `water` itself unless a feature draws it. Every stock
    /// consumer of the water reads it through this one rule.
    pub(crate) fn stock_water(self, water: Option<&Water>) -> Option<&Water> {
        water.filter(|_| !self.water)
    }
}
