//! The sun Play lights its retained scene with, chosen from the lights of the presented frame.
//!
//! The choices here are the engine's own. The main light is the first directional light in the
//! frame's component order: the managed `RenderSettings.sun` and ambient values live only in
//! managed memory, and the host does not read them. The sun shines toward the scene along the
//! light's forward axis. Its irradiance is the light's intensity, at most
//! [`MAXIMUM_SUN_IRRADIANCE_MICRO`]; the scene sun has no colour, so the light's colour is not
//! used. A light that casts shadows gives the fixed [`shadow_settings`]: the light's own bias
//! values are not used, because the engine defines no unit for them.
use glam::Vec3;
use worldrunner_camera::{ViewConvention, ViewHandedness};
use worldrunner_disunity_runtime::PresentationLight;
use worldrunner_render_plan::{
    MAXIMUM_SUN_IRRADIANCE_MICRO, SceneAmbient, SceneAntiAlias, SceneCamera, SceneColor,
    SceneColorGrading, SceneDirection, SceneEffects, SceneEffectsParts, SceneShadowCascades,
    SceneSky, SceneSun,
};
use worldrunner_render_scene::CameraPose;
use worldrunner_render_scene::shadows::{CascadeRefreshPolicy, DirectionalShadowSettings};
use worldrunner_scene_viewer::{
    CameraContinuity, CameraShadowPolicy, RetainedEvent, RetainedUpdate,
};
use worldrunner_world_simulation::presentation::{LightKind, LightSettings, LightShadowMode};

use crate::{PlayError, player_meshes::round_to_i64};

pub(crate) const LEFT_HANDED: ViewConvention = ViewConvention {
    handedness: ViewHandedness::DirectXLeftHanded,
};

/// One in micro-units, the scale of scene directions and irradiance.
const MICRO: f64 = 1_000_000.0;
/// The irradiance of the even ambient light from above, in the units of a light's intensity. The
/// retained scene's ambient and the offscreen draws' default ambient (`add_ambient`) both take it
/// from here, so the two defaults cannot drift apart.
pub(crate) const AMBIENT_SKY_IRRADIANCE: f32 = 0.3;
/// A forward axis shorter than this shines in no direction.
const SHORTEST_AXIS: f64 = 1e-6;

/// The light the scene sun follows: the first directional light the frame shows.
pub(crate) fn main_light(lights: &[PresentationLight]) -> Option<&PresentationLight> {
    main_light_index(lights.iter().map(|light| &light.settings)).map(|index| &lights[index])
}

/// Where the main light is among lights with `settings`, in their order: the first directional
/// one. The retained scene and the offscreen frame both choose with this rule.
pub(crate) fn main_light_index<'a>(
    settings: impl IntoIterator<Item = &'a LightSettings>,
) -> Option<usize> {
    settings
        .into_iter()
        .position(|settings| settings.kind == LightKind::Directional)
}

/// The scene sun `light` gives, or why it gives none: a light whose forward axis has no length
/// shines in no direction.
pub(crate) fn scene_sun(light: &PresentationLight) -> Result<SceneSun, String> {
    let toward = [8, 9, 10].map(|at| -f64::from(light.local_to_world[at]));
    let length = toward.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !length.is_finite() || length < SHORTEST_AXIS {
        return Err("the main light's forward axis has no direction".into());
    }
    let mut micro = [0_i32; 3];
    for (slot, part) in micro.iter_mut().zip(toward) {
        *slot = round_to_i64(part / length * MICRO)
            .and_then(|value| i32::try_from(value).ok())
            .ok_or("the main light's direction is out of range")?;
    }
    let direction = SceneDirection::new(micro)
        .map_err(|error| format!("the main light's direction: {error}"))?;
    let irradiance = round_to_i64(f64::from(light.settings.intensity) * MICRO)
        .and_then(|value| u64::try_from(value).ok())
        .ok_or("the main light's intensity is out of range")?;
    Ok(SceneSun {
        direction,
        irradiance_micro: irradiance.min(MAXIMUM_SUN_IRRADIANCE_MICRO),
    })
}

/// The shadow settings the viewer starts with when `light` casts shadows: a 2048-texel map, a
/// depth bias of 0.0005 and a normal bias of 2 cm, about the scene origin.
pub(crate) fn shadow_settings(light: &PresentationLight) -> Option<DirectionalShadowSettings> {
    (light.settings.shadows != LightShadowMode::None).then(|| DirectionalShadowSettings {
        focus_meters: Vec3::ZERO,
        half_extent_meters: 50.0,
        depth_half_extent_meters: 100.0,
        resolution: 2048,
        depth_bias: 0.0005,
        normal_bias_meters: 0.02,
        refresh_policy: CascadeRefreshPolicy::default(),
    })
}

/// A white sky, so the ambient light has no colour of its own.
const WHITE: SceneColor = SceneColor {
    red: 255,
    green: 255,
    blue: 255,
};

/// The scene effects of a frame lit by `sun`: the sun, an even ambient light of 0.3 from above
/// and 0.15 from below, shadow cascades within the active lens, and no SSAO, post-processing or
/// anti-aliasing. The sky only colours the ambient light: the scene
/// asks for no atmosphere, so the game's clear colour stays the background.
pub(crate) fn lit_effects(sun: SceneSun, camera: SceneCamera) -> Result<SceneEffects, String> {
    let sky_irradiance_micro = round_to_i64(f64::from(AMBIENT_SKY_IRRADIANCE) * MICRO)
        .and_then(|value| u64::try_from(value).ok())
        .ok_or("the ambient sky irradiance is out of range")?;
    let shadows = shadow_cascades(camera)?;
    SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: SceneSky::ProceduralHemisphere {
            zenith: WHITE,
            horizon: WHITE,
        },
        sun,
        ambient: SceneAmbient {
            sky_irradiance_micro,
            ground_irradiance_micro: 150_000,
        },
        shadows,
        ssao: None,
        camera,
        grading: SceneColorGrading {
            exposure_micro: 1_000_000,
            contrast_micro: 1_000_000,
            saturation_micro: 1_000_000,
        },
        post: Vec::new(),
        anti_alias: SceneAntiAlias::Disabled,
    })
    .map_err(|error| format!("the lit scene effects: {error}"))
}

/// Keep the normal splits that fit. If none fit, cover the lens with one cascade.
fn shadow_cascades(camera: SceneCamera) -> Result<SceneShadowCascades, String> {
    let mut splits: Vec<_> = [10_000, 40_000, 150_000]
        .into_iter()
        .filter(|&split| splits_fit(camera, split, split))
        .collect();
    if splits.is_empty() {
        splits.push(u64::from(camera.far_plane_millimeters));
    }
    SceneShadowCascades::camera_splits(splits, 100_000)
        .map_err(|error| format!("the shadow cascades: {error}"))
}

/// For ordered splits it is sufficient to check the first and last.
fn splits_fit(camera: SceneCamera, first: u64, last: u64) -> bool {
    first > u64::from(camera.near_plane_millimeters)
        && last <= u64::from(camera.far_plane_millimeters)
}

enum LightingOffer {
    Sent,
    Refused,
    Retry,
}

/// The last lighting offered, including a refused offer so an unchanged frame can draw.
pub(crate) struct SceneLighting {
    sent: Option<SceneEffects>,
    retained_splits: Option<(u64, u64)>,
    offer: LightingOffer,
    resend_camera: bool,
    /// Whether the viewer started with shadow resources, which it cannot add later.
    shadowed: bool,
    /// The camera shadow policy the viewer last accepted.
    policy: Option<CameraShadowPolicy>,
}

impl SceneLighting {
    /// The lighting of the first frame, and the shadow settings the viewer starts with: some
    /// only when the frame's main light casts shadows.
    pub(crate) fn start(
        lights: &[PresentationLight],
        camera: SceneCamera,
    ) -> Result<(Self, Option<DirectionalShadowSettings>), String> {
        let shadows = main_light(lights).and_then(shadow_settings);
        let mut lighting = Self {
            sent: None,
            retained_splits: None,
            offer: LightingOffer::Sent,
            resend_camera: false,
            shadowed: shadows.is_some(),
            policy: None,
        };
        lighting.update(lights, camera)?;
        Ok((lighting, shadows))
    }

    /// A resize changes the presentation peak. Reconsider a previously refused offer once.
    pub(crate) fn allocation_changed(&mut self) {
        if matches!(self.offer, LightingOffer::Refused) {
            self.offer = LightingOffer::Retry;
        }
    }

    /// Refusal discards the queued settings and later camera edits, leaving these effects live.
    fn settings_refused(&mut self, effects: Option<&SceneEffects>) {
        self.retained_splits = effects.and_then(|effects| {
            let splits = effects.shadows().split_distances_millimeters()?;
            Some((*splits.first()?, *splits.last()?))
        });
        self.offer = LightingOffer::Refused;
        self.resend_camera = true;
        self.policy = None;
    }

    /// The scene effects the viewer was last given, none while no frame has been lit.
    pub(crate) fn effects(&self) -> Option<&SceneEffects> {
        self.sent.as_ref()
    }

    /// Reconsider a refused offer when lighting or presentation size changes.
    /// When the directional light disappears, keep its direction without irradiance
    /// so the ambient light stays.
    pub(crate) fn update(
        &mut self,
        lights: &[PresentationLight],
        camera: SceneCamera,
    ) -> Result<Option<SceneEffects>, String> {
        let sun = match (main_light(lights), &self.sent) {
            (Some(light), _) => scene_sun(light)?,
            (None, Some(sent)) => SceneSun {
                irradiance_micro: 0,
                ..*sent.sun()
            },
            (None, None) => return Ok(None),
        };
        let effects = lit_effects(sun, camera)?;
        if !matches!(self.offer, LightingOffer::Retry) && self.sent.as_ref() == Some(&effects) {
            return Ok(None);
        }
        self.offer = LightingOffer::Sent;
        self.sent = Some(effects.clone());
        Ok(Some(effects))
    }

    /// A refused offer leaves the old splits installed. A camera can still be sent
    /// independently if those splits fit the lens.
    fn accepts_lens(&self, lens: SceneCamera) -> bool {
        !self.shadowed
            || !matches!(self.offer, LightingOffer::Refused)
            || self
                .retained_splits
                .is_none_or(|(first, last)| splits_fit(lens, first, last))
    }

    /// The camera shadow policy to publish for the presented camera's renderShadows, or none when
    /// there is nothing to change: the viewer started without shadows (it cannot add them), the
    /// frame reports no setting (the published policy stays), or the viewer has this policy
    /// already. Call [`Self::published`] once the viewer accepts it.
    pub(crate) fn camera_policy(&self, render_shadows: Option<bool>) -> Option<CameraShadowPolicy> {
        if !self.shadowed {
            return None;
        }
        let wanted = if render_shadows? {
            CameraShadowPolicy::Enabled
        } else {
            CameraShadowPolicy::Disabled
        };
        (self.policy != Some(wanted)).then_some(wanted)
    }

    /// Records that the viewer accepted `policy`.
    pub(crate) fn published(&mut self, policy: CameraShadowPolicy) {
        self.policy = Some(policy);
    }
}

type View = (CameraPose, SceneCamera);

/// An unchanged game camera can still need a retry. An empty frame cannot take it.
#[derive(Clone, Copy)]
pub(crate) enum FrameCamera {
    Retain,
    Follow(Option<View>),
}

/// Play's desired camera and the view last queued, reset to the viewer's retained view on refusal.
/// Both start at the opening view so a policy can travel with it before the game presents a camera.
pub(crate) struct CameraPublication {
    desired: View,
    queued: View,
}

impl CameraPublication {
    pub(crate) const fn new(opening: View) -> Self {
        Self {
            desired: opening,
            queued: opening,
        }
    }

    /// Navigation moves the opening view without replacing its lens.
    pub(crate) const fn lens(&self) -> SceneCamera {
        self.desired.1
    }

    /// The view last queued for the viewer. A viewer without a renderer publishes nothing, so
    /// tests read what Play sent here.
    #[cfg(test)]
    pub(crate) const fn queued_for_test(&self) -> (CameraPose, SceneCamera) {
        self.queued
    }

    #[cfg(test)]
    pub(crate) fn invalidate_lens_for_test(&mut self) {
        self.desired.1.vertical_fov_millidegrees = 0;
    }

    fn requested(&self, camera: FrameCamera) -> Option<View> {
        match camera {
            FrameCamera::Retain => None,
            FrameCamera::Follow(moved) => Some(moved.unwrap_or(self.desired)),
        }
    }

    /// Offer the settings for this frame's lens before the camera so both are in the same
    /// retained frame and rejection discards the dependent camera as well.
    pub(crate) fn offer_frame(
        &mut self,
        lighting: &mut SceneLighting,
        lights: &[PresentationLight],
        camera: FrameCamera,
        render_shadows: Option<bool>,
        mut apply: impl FnMut(RetainedUpdate) -> Result<(), PlayError>,
    ) -> Result<(), PlayError> {
        let requested = self.requested(camera);
        let lens = requested.unwrap_or(self.queued).1;
        if let Some(effects) = lighting.update(lights, lens).map_err(PlayError::Invalid)? {
            apply(RetainedUpdate::Settings(Box::new(effects)))?;
        }
        self.publish(
            lighting,
            requested,
            render_shadows,
            |(pose, lens), policy| {
                apply(RetainedUpdate::camera_with_shadow_policy(
                    pose,
                    lens,
                    LEFT_HANDED,
                    CameraContinuity::Continuous,
                    policy,
                ))
            },
        )
    }

    pub(crate) fn observe<'a>(
        &mut self,
        lighting: &mut SceneLighting,
        event: &RetainedEvent,
        retained: impl FnOnce() -> (CameraPose, SceneCamera, Option<&'a SceneEffects>),
    ) -> Option<String> {
        let RetainedEvent::SettingsRefused {
            generation,
            required,
            available,
        } = event
        else {
            return None;
        };
        // Draws can use the old view while edits are still queued. Read the viewer after rollback.
        let (pose, lens, effects) = retained();
        self.queued = (pose, lens);
        lighting.settings_refused(effects);
        Some(format!(
            "viewer refused settings generation {generation}: requires {required} bytes, {available} bytes were free"
        ))
    }

    /// Keep an incompatible desired view for the next lighting offer. While unable to send it,
    /// any shadow policy alone travels with the retained view.
    fn publish<E>(
        &mut self,
        lighting: &mut SceneLighting,
        requested: Option<View>,
        render_shadows: Option<bool>,
        apply: impl FnOnce(View, Option<CameraShadowPolicy>) -> Result<(), E>,
    ) -> Result<(), E> {
        let compatible = requested.filter(|(_, lens)| lighting.accepts_lens(*lens));
        let view = compatible.unwrap_or(self.queued);
        let policy = lighting.camera_policy(render_shadows);
        if view != self.queued
            || policy.is_some()
            || (compatible.is_some() && lighting.resend_camera)
        {
            apply(view, policy)?;
            self.queued = view;
            if let Some(policy) = policy {
                lighting.published(policy);
            }
        }
        if let Some(desired) = requested {
            lighting.resend_camera = false;
            self.desired = desired;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "scene_light_tests.rs"]
mod tests;
