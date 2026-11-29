//! The HDR renderer an offscreen capture draws its scene through.
//!
//! Captures draw into the renderer's own `Rgba16Float` scene targets and tone-map them into the
//! caller's [`OffscreenTarget::COLOR_FORMAT`] colour target. The tone stage owns the frame's
//! exposure, so the renderer is built for one exposure and replaced when a frame brings another.

use worldrunner_render_plan::{
    SceneAmbient, SceneAntiAlias, SceneCamera, SceneColor, SceneColorGrading, SceneDirection,
    SceneEffects, SceneEffectsParts, SceneShadowCascades, SceneSky, SceneSun,
};
use worldrunner_render_post::{AttachmentView, FrameError, ResourceRef, ToneMap};

use super::{OffscreenError, OffscreenTarget};
use crate::compositor::FrameRenderer;
use crate::device::GpuContext;
use crate::view::Viewport;

const MICRO: f64 = 1_000_000.0;
/// Upper bound of `SceneColorGrading::exposure_micro`.
const MAX_EXPOSURE_MICRO: f64 = 4.0 * MICRO;

/// What a cached capture renderer was built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SchedulerKey {
    size: [u32; 2],
    samples: u32,
    exposure_micro: u32,
}

impl SchedulerKey {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the rounded value is checked to lie within 0..=4_000_000 before the cast"
    )]
    pub(super) fn new(
        viewport: Viewport,
        samples: u32,
        exposure: f32,
    ) -> Result<Self, OffscreenError> {
        let micro = (f64::from(exposure) * MICRO).round();
        if !(0.0..=MAX_EXPOSURE_MICRO).contains(&micro) {
            return Err(OffscreenError::Exposure(exposure));
        }
        Ok(Self {
            size: [viewport.width, viewport.height],
            samples,
            exposure_micro: micro as u32,
        })
    }
}

/// A capture renderer and the settings it was built for.
#[derive(Debug)]
pub(super) struct CaptureScheduler {
    key: SchedulerKey,
    renderer: FrameRenderer,
}

impl CaptureScheduler {
    pub(super) fn new(
        context: &GpuContext,
        key: SchedulerKey,
        clear_color: wgpu::Color,
    ) -> Result<Self, OffscreenError> {
        let mut renderer = renderer(context, key)?;
        renderer.set_clear_color(clear_color)?;
        Ok(Self { key, renderer })
    }

    pub(super) fn matches(&self, key: SchedulerKey) -> bool {
        self.key == key
    }

    pub(super) fn renderer(&mut self) -> &mut FrameRenderer {
        &mut self.renderer
    }
}

/// An HDR renderer whose tone stage applies `key`'s exposure, with no post effect: only the
/// grading exposure of the effects it is built from is set.
fn renderer(context: &GpuContext, key: SchedulerKey) -> Result<FrameRenderer, OffscreenError> {
    let effects = exposure_effects(key.exposure_micro)?;
    Ok(FrameRenderer::hdr(
        context,
        key.size,
        OffscreenTarget::COLOR_FORMAT,
        key.samples,
        ToneMap::Clamp,
        Some(&effects),
    )?)
}

/// A renderer for a scene whose own effects carry `exposure_micro` as grading exposure.
pub(crate) fn renderer_for_exposure(
    context: &GpuContext,
    viewport: Viewport,
    exposure_micro: u32,
) -> Result<FrameRenderer, OffscreenError> {
    renderer(
        context,
        SchedulerKey {
            size: [viewport.width, viewport.height],
            samples: 1,
            exposure_micro,
        },
    )
}

fn exposure_effects(exposure_micro: u32) -> Result<SceneEffects, OffscreenError> {
    let white = SceneColor {
        red: 255,
        green: 255,
        blue: 255,
    };
    Ok(SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: SceneSky::ProceduralHemisphere {
            zenith: white,
            horizon: white,
        },
        sun: SceneSun {
            direction: SceneDirection::new([0, 0, 1_000_000])?,
            irradiance_micro: 0,
        },
        ambient: SceneAmbient {
            sky_irradiance_micro: 0,
            ground_irradiance_micro: 0,
        },
        shadows: SceneShadowCascades::new(vec![10_000, 40_000], 50_000)?,
        ssao: None,
        camera: SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 1_000_000,
        },
        grading: SceneColorGrading {
            exposure_micro,
            contrast_micro: 1_000_000,
            saturation_micro: 1_000_000,
        },
        post: Vec::new(),
        anti_alias: SceneAntiAlias::Disabled,
    })?)
}

/// The renderer's own scene colour and depth, which a capture draws into.
pub(crate) fn scene_attachments(
    renderer: &FrameRenderer,
) -> Result<(AttachmentView, AttachmentView), FrameError> {
    let targets = renderer.targets();
    Ok((
        AttachmentView::new(ResourceRef::new("scene color"), targets.scene().texture())?,
        AttachmentView::new(ResourceRef::new("scene depth"), targets.depth().texture())?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: Viewport = Viewport {
        width: 8,
        height: 4,
    };

    #[test]
    fn exposure_on_the_micro_grid_round_trips_into_the_key() {
        for (exposure, micro) in [
            (0.0_f32, 0_u32),
            (0.5, 500_000),
            (1.0, 1_000_000),
            (2.5, 2_500_000),
            (4.0, 4_000_000),
        ] {
            let key = SchedulerKey::new(VIEWPORT, 1, exposure).unwrap();
            assert_eq!(key.exposure_micro, micro);
            exposure_effects(micro).unwrap();
        }
    }

    #[test]
    fn exposure_outside_the_grading_range_is_refused() {
        for exposure in [-0.5_f32, 4.5, f32::NAN, f32::INFINITY] {
            assert!(matches!(
                SchedulerKey::new(VIEWPORT, 1, exposure),
                Err(OffscreenError::Exposure(_))
            ));
        }
    }

    #[test]
    fn size_samples_and_exposure_each_distinguish_a_key() {
        let key = SchedulerKey::new(VIEWPORT, 1, 1.0).unwrap();
        assert_eq!(key, SchedulerKey::new(VIEWPORT, 1, 1.0).unwrap());
        assert_ne!(key, SchedulerKey::new(VIEWPORT, 4, 1.0).unwrap());
        assert_ne!(key, SchedulerKey::new(VIEWPORT, 1, 2.0).unwrap());
        let wider = Viewport {
            width: 9,
            ..VIEWPORT
        };
        assert_ne!(key, SchedulerKey::new(wider, 1, 1.0).unwrap());
    }
}
