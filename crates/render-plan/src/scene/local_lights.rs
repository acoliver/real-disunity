use std::sync::Arc;

use super::{RenderScene, SceneDirection, SceneTint, SceneValidationError, effects::require_range};

pub const MAXIMUM_LOCAL_LIGHTS: usize = 256;
pub const MAXIMUM_LOCAL_LIGHT_RANGE_MM: u32 = 1_000_000;
pub const MAXIMUM_LOCAL_LIGHT_INTENSITY_MICRO: u32 = 1_000_000_000;
pub const MAXIMUM_LOCAL_LIGHT_DECAY_MICRO: u32 = 4_000_000;
pub const MAXIMUM_LOCAL_LIGHT_SPECULAR_MICRO: u32 = 16_000_000;
pub const MAXIMUM_LOCAL_LIGHT_ANGULAR_MICRO: u32 = 16_000_000;
/// Eight kilometres per axis keeps absolute `f32` light coordinates spaced below 0.5 mm.
pub const MAXIMUM_LOCAL_LIGHT_POSITION_MM: u64 = 8_000_000;
const MAXIMUM_OUTER_ANGLE: u32 = 90_000;

/// Spot emission direction (away from the lamp) and cone half-angles in millidegrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneSpotCone {
    direction: SceneDirection,
    inner_millidegrees: u32,
    outer_millidegrees: u32,
    exponent_micro: u32,
}

impl SceneSpotCone {
    /// Requires `0 <= inner < outer <= 90_000` and a positive angular exponent.
    pub fn new(
        direction: SceneDirection,
        inner_millidegrees: u32,
        outer_millidegrees: u32,
        exponent_micro: u32,
    ) -> Result<Self, SceneValidationError> {
        range(
            "spot outer half-angle",
            outer_millidegrees,
            1,
            MAXIMUM_OUTER_ANGLE,
        )?;
        range(
            "spot inner half-angle",
            inner_millidegrees,
            0,
            outer_millidegrees - 1,
        )?;
        range(
            "spot angular exponent",
            exponent_micro,
            1,
            MAXIMUM_LOCAL_LIGHT_ANGULAR_MICRO,
        )?;
        Ok(Self {
            direction,
            inner_millidegrees,
            outer_millidegrees,
            exponent_micro,
        })
    }

    pub const fn direction(self) -> SceneDirection {
        self.direction
    }
    pub const fn half_angles_millidegrees(self) -> [u32; 2] {
        [self.inner_millidegrees, self.outer_millidegrees]
    }
    pub const fn exponent_micro(self) -> u32 {
        self.exponent_micro
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneLocalLightKind {
    Point,
    Spot(SceneSpotCone),
}

/// Authored local light in right-handed, Z-up scene coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneLocalLightParts {
    pub kind: SceneLocalLightKind,
    pub position_millimeters: [i64; 3],
    /// Linear RGB, independent of intensity.
    pub color: SceneTint,
    pub intensity_micro: u32,
    pub range_millimeters: u32,
    pub decay_micro: u32,
    pub specular_scale_micro: u32,
    /// The light reaches an object when their masks share at least one bit.
    pub layer_mask: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneLocalLight(SceneLocalLightParts);

impl SceneLocalLight {
    pub fn new(parts: SceneLocalLightParts) -> Result<Self, SceneValidationError> {
        for component in parts.position_millimeters {
            require_range(
                "local light position magnitude",
                component.unsigned_abs(),
                0,
                MAXIMUM_LOCAL_LIGHT_POSITION_MM,
            )?;
        }
        range(
            "local light range",
            parts.range_millimeters,
            1,
            MAXIMUM_LOCAL_LIGHT_RANGE_MM,
        )?;
        range(
            "local light intensity",
            parts.intensity_micro,
            0,
            MAXIMUM_LOCAL_LIGHT_INTENSITY_MICRO,
        )?;
        range(
            "local light decay",
            parts.decay_micro,
            0,
            MAXIMUM_LOCAL_LIGHT_DECAY_MICRO,
        )?;
        range(
            "local light specular scale",
            parts.specular_scale_micro,
            0,
            MAXIMUM_LOCAL_LIGHT_SPECULAR_MICRO,
        )?;
        Ok(Self(parts))
    }

    pub const fn parts(self) -> SceneLocalLightParts {
        self.0
    }

    /// `max(1 - (d / range)^4, 0)^2 * max(d, 0.0001)^(-decay)`.
    /// Distances and range are in metres. The caller supplies a finite nonnegative distance.
    pub fn distance_attenuation(self, distance_meters: f64) -> f64 {
        assert!(distance_meters.is_finite() && distance_meters >= 0.0);
        let range = f64::from(self.0.range_millimeters) / 1000.0;
        let decay = f64::from(self.0.decay_micro) / 1_000_000.0;
        (1.0 - (distance_meters / range).powi(4)).max(0.0).powi(2)
            * distance_meters.max(0.0001).powf(-decay)
    }
}

fn range(part: &'static str, value: u32, min: u32, max: u32) -> Result<(), SceneValidationError> {
    require_range(part, u64::from(value), u64::from(min), u64::from(max))
}

/// Bounded ordered light set, cheaply cloned for retained publication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneLocalLights(Arc<[SceneLocalLight]>);

impl SceneLocalLights {
    pub fn new(lights: Vec<SceneLocalLight>) -> Result<Self, SceneValidationError> {
        require_range(
            "local light count",
            lights.len() as u64,
            0,
            MAXIMUM_LOCAL_LIGHTS as u64,
        )?;
        Ok(Self(lights.into()))
    }

    #[must_use]
    pub fn empty() -> Self {
        Self(Arc::from([]))
    }

    pub fn as_slice(&self) -> &[SceneLocalLight] {
        &self.0
    }
}

impl RenderScene {
    /// Returns the scene's ordered local lights independently of global lighting and post effects.
    pub const fn local_lights(&self) -> &SceneLocalLights {
        &self.local_lights
    }

    /// Installs the light set without revalidating or copying the scene's resource tables.
    /// A nonempty set requires the scene to select lit rendering with `SceneEffects`.
    pub fn with_local_lights(
        mut self,
        lights: SceneLocalLights,
    ) -> Result<Self, SceneValidationError> {
        self.set_local_lights(lights)?;
        Ok(self)
    }

    /// Replaces only the light set, leaving all scene tables and placements untouched.
    pub fn set_local_lights(
        &mut self,
        lights: SceneLocalLights,
    ) -> Result<(), SceneValidationError> {
        Self::validate_local_lights(&lights, self.effects().is_some())?;
        self.local_lights = lights;
        Ok(())
    }

    pub(super) fn validate_local_lights(
        lights: &SceneLocalLights,
        lit: bool,
    ) -> Result<(), SceneValidationError> {
        if !lit && !lights.as_slice().is_empty() {
            return Err(SceneValidationError::UnsupportedInput {
                part: "local lights require scene effects",
            });
        }
        Ok(())
    }
}
