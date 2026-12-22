use crate::{
    AntiAliasing, FxaaSettings, HdrPostSettings, MsaaSamples, PostError, PostResolve,
    ProjectionJitter, SmaaPreset, TaaSettings,
};

const REJECTED: Result<(), PostError> = Err(PostError::UnsupportedProfile("TAA settings"));

#[test]
fn history_weight_is_finite_and_within_zero_to_ninety_nine_percent() {
    for weight in [0.0, 0.5, 0.9, 0.99] {
        assert_eq!(TaaSettings::new(weight).validate(), Ok(()));
    }
    for weight in [
        -0.01,
        0.991,
        1.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        assert_eq!(TaaSettings::new(weight).validate(), REJECTED);
    }
}

#[test]
fn clip_scale_is_finite_and_within_half_to_two() {
    for clip_scale in [0.5, 1.0, 2.0] {
        let settings = TaaSettings {
            clip_scale,
            ..TaaSettings::DEFAULT
        };
        assert_eq!(settings.validate(), Ok(()));
    }
    for clip_scale in [0.49, 2.01, 0.0, -1.0, f32::NAN, f32::INFINITY] {
        let settings = TaaSettings {
            clip_scale,
            ..TaaSettings::DEFAULT
        };
        assert_eq!(settings.validate(), REJECTED);
    }
}

#[test]
fn resolve_validation_delegates_to_the_settings() {
    assert_eq!(PostResolve::taa(0.9).validate(), Ok(()));
    assert_eq!(PostResolve::taa(1.0).validate(), REJECTED);
    assert_eq!(
        AntiAliasing::new(MsaaSamples::X1, PostResolve::taa(f32::NAN)).validate(),
        REJECTED
    );
    assert_eq!(
        HdrPostSettings {
            resolve: PostResolve::taa(-0.5),
            ..HdrPostSettings::default()
        }
        .validate(),
        REJECTED
    );
}

#[test]
fn taa_enables_the_hdr_path_but_needs_no_display_referred_intermediate() {
    let resolve = PostResolve::taa(0.9);
    assert!(resolve.requested());
    assert!(!resolve.schedules_pass());
    assert_eq!(
        resolve.display_format(),
        PostResolve::None.display_format(),
        "TAA runs before tone mapping and leaves the intermediate format at its default"
    );
    let settings = HdrPostSettings {
        resolve,
        ..HdrPostSettings::default()
    };
    assert!(settings.enabled());
}

#[test]
fn taa_renders_with_the_default_sequence() {
    assert_eq!(
        PostResolve::taa(0.9).effective_jitter(),
        Some(ProjectionJitter::default())
    );
}

#[test]
fn other_resolves_render_unjittered() {
    for resolve in [
        PostResolve::None,
        PostResolve::fxaa(0.5, crate::FxaaQuality::default()),
        PostResolve::smaa(SmaaPreset::High),
        PostResolve::Fxaa(FxaaSettings {
            strength: 0.0,
            quality: crate::FxaaQuality::default(),
        }),
    ] {
        assert_eq!(resolve.effective_jitter(), None, "{resolve:?}");
    }
}
