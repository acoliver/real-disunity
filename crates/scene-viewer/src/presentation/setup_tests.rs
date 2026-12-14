use crate::{FrameProfile, PresentationCapture, PresentationPlanning, ViewerOptions};
use worldrunner_render_plan::{SceneContourStyle, SceneContours, SceneEffects};
use worldrunner_render_scene::Viewport;

const SIZE: [u32; 2] = [64, 64];

fn effects(contours: SceneContours) -> SceneEffects {
    SceneEffects::new(crate::tests::effects_parts(false))
        .unwrap()
        .with_contours(contours)
        .unwrap()
}

fn one_style() -> SceneContours {
    let mut styles = vec![None; 256];
    styles[1] = Some(SceneContourStyle::default());
    SceneContours::new([1920, 1080], styles).unwrap()
}

fn hdr(samples: u32) -> FrameProfile {
    FrameProfile::Hdr {
        samples,
        tone_map: crate::ToneMap::Clamp,
    }
}

fn scaled() -> FrameProfile {
    FrameProfile::HdrUpscaled {
        samples: 1,
        tone_map: crate::ToneMap::Clamp,
        scale: worldrunner_render_plan::post::RenderScale::new(500_000).unwrap(),
        upscale: worldrunner_render_plan::post::UpscaleSettings {
            mode: worldrunner_render_plan::post::UpscaleMode::Easu,
            sharpness: None,
        },
    }
}

fn reserves(profile: FrameProfile, effects: Option<&SceneEffects>) -> bool {
    let size = Viewport {
        width: SIZE[0],
        height: SIZE[1],
    };
    let (settings, _) = super::setup::configuration(
        wgpu::Features::empty(),
        super::COLOR,
        size,
        profile,
        effects,
    )
    .unwrap();
    settings.contour_ids
}

fn planned_bytes(profile: FrameProfile, effects: &SceneEffects) -> u64 {
    let limits = wgpu::Limits::default();
    let options = ViewerOptions {
        frame_profile: profile,
        ..crate::tests::options()
    };
    crate::plan_presentation(
        SIZE,
        &options,
        Some(effects),
        &limits,
        wgpu::Features::empty(),
        PresentationPlanning {
            capture: PresentationCapture::Ordinary,
            retained_effect_history: false,
        },
    )
    .unwrap()
    .validate(&limits)
    .unwrap()
}

#[test]
fn hdr_configuration_reserves_contour_ids_when_effects_define_styles() {
    let empty = effects(SceneContours::default());
    let styled = effects(one_style());
    for profile in [hdr(1), hdr(4), scaled()] {
        assert!(!reserves(profile, None));
        assert!(!reserves(profile, Some(&empty)));
        assert!(reserves(profile, Some(&styled)));
        let extra = planned_bytes(profile, &styled) - planned_bytes(profile, &empty);
        if let FrameProfile::Hdr { samples, .. } = profile {
            let ids = u64::from(SIZE[0] * SIZE[1] * samples) * 3;
            let composite = (u64::from(SIZE[0] * SIZE[1]) * 16 + 96 * 256 + 32 + 32 + 16) * 3;
            assert_eq!(extra, ids + composite, "{samples} samples");
        } else {
            assert!(extra > 0);
        }
    }
}
