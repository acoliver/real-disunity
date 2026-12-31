use crate::{FrameProfile, WindowSizeUnit};

#[test]
fn window_units_preserve_requested_backing_size() {
    for (scale, multiplier) in [(1.0, 1), (2.0, 2)] {
        let physical = WindowSizeUnit::Physical
            .creation_size([800, 600])
            .to_physical::<u32>(scale);
        let logical = WindowSizeUnit::Logical
            .creation_size([800, 600])
            .to_physical::<u32>(scale);
        assert_eq!([physical.width, physical.height], [800, 600]);
        assert_eq!(
            [logical.width, logical.height],
            [800 * multiplier, 600 * multiplier]
        );
    }
    assert_eq!(WindowSizeUnit::default(), WindowSizeUnit::Logical);
}

#[test]
fn descriptor_plans_cover_profiles_scales_and_recipe_reservation() {
    let limits = wgpu::Limits::default();
    for profile in profiles() {
        let options = crate::ViewerOptions {
            frame_profile: profile,
            ..crate::tests::options()
        };
        for capture in [
            crate::PresentationCapture::Ordinary,
            crate::PresentationCapture::Retained,
        ] {
            let mut previous = 0;
            for size in [[800, 600], [1600, 1200]] {
                let set = crate::plan_presentation(
                    size,
                    &options,
                    None,
                    &limits,
                    wgpu::Features::empty(),
                    crate::PresentationPlanning {
                        capture,
                        retained_effect_history: false,
                    },
                )
                .unwrap();
                let required = set.validate(&limits).unwrap();
                assert!(required > previous);
                previous = required;
                let _ = &set;
            }
        }
    }
}

fn profiles() -> [FrameProfile; 5] {
    [
        crate::tests::CLAMP,
        FrameProfile::Hdr {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
        },
        FrameProfile::Hdr {
            samples: 4,
            tone_map: crate::ToneMap::Reinhard,
        },
        FrameProfile::HdrUpscaled {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
            scale: worldrunner_render_plan::post::RenderScale::new(500_000).unwrap(),
            upscale: worldrunner_render_plan::post::UpscaleSettings {
                mode: worldrunner_render_plan::post::UpscaleMode::Easu,
                sharpness: None,
            },
        },
        FrameProfile::HdrNativeRcas {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
            rcas: crate::NativeRcasSettings {
                stops: 0.5,
                domain: crate::RcasDomain::EncodedOutput,
            },
        },
    ]
}
