use super::ForwardOrigin;
use super::enumeration::{
    ObjectContextConfig, ObjectEffects, ObjectFrameInputs, PayloadFrame, ReflectionForward,
};
use crate::renderer::depth::DepthMode;
use crate::scene_metadata::receiver::{ReceiverCapture, ReceiverLayout};

/// A colour budget below the three reflection targets plus the residual (`velocity.rs:63-72`).
const LOW_COLOUR_BUDGET: u32 = 16;

fn config(effects: ObjectEffects, colour_budget: u32) -> ObjectContextConfig {
    ObjectContextConfig {
        effects,
        limits: wgpu::Limits {
            max_color_attachment_bytes_per_sample: colour_budget,
            ..wgpu::Limits::default()
        },
        backend: wgpu::Backend::Vulkan,
    }
}

fn effects(reflections: bool, receivers: bool) -> ObjectEffects {
    ObjectEffects {
        taa_velocity: true,
        ssao: false,
        reflections: reflections.then_some(ReflectionForward {
            application_ao: false,
        }),
        receivers,
        depth_fitting: false,
    }
}

#[test]
fn payload_layout_and_capture_follow_bias_and_transmission() {
    for (bias, transmission, layout, capture) in [
        (0.0, false, ReceiverLayout::Front, ReceiverCapture::Position),
        (0.0, true, ReceiverLayout::Front, ReceiverCapture::Normal),
        (
            -0.0,
            false,
            ReceiverLayout::Front,
            ReceiverCapture::Position,
        ),
        (0.02, false, ReceiverLayout::Front, ReceiverCapture::Normal),
        (
            0.02,
            true,
            ReceiverLayout::Opposing,
            ReceiverCapture::Normal,
        ),
    ] {
        let payload = PayloadFrame {
            bias_bits: f32::to_bits(bias),
            transmission,
        };
        assert_eq!(payload.layout(), layout, "{payload:?}");
        assert_eq!(payload.capture(), capture, "{payload:?}");
    }
}

#[test]
fn a_low_colour_budget_takes_velocity_from_reflection_draws_only() {
    let low = config(effects(true, true), LOW_COLOUR_BUDGET);
    assert_eq!(
        low.reflection(),
        Some(ForwardOrigin::Reflection {
            velocity: false,
            application_ao: false,
        })
    );
    let Some(ForwardOrigin::Shadowed {
        ssao,
        reflection,
        velocity,
    }) = low.shadowed()
    else {
        panic!("receivers build the shadowed forward");
    };
    assert_eq!((ssao, reflection, velocity), (false, true, false));
    let ForwardOrigin::Plain { taa_velocity, ssao } = low.plain() else {
        panic!("the plain constructor builds a plain forward");
    };
    assert_eq!((taa_velocity, ssao), (true, false));

    let without_reflections = config(effects(false, true), LOW_COLOUR_BUDGET);
    assert_eq!(without_reflections.reflection(), None);
    assert_eq!(
        without_reflections.shadowed(),
        Some(ForwardOrigin::Shadowed {
            ssao: false,
            reflection: false,
            velocity: true,
        })
    );

    let wide = config(
        effects(true, true),
        wgpu::Limits::default().max_color_attachment_bytes_per_sample,
    );
    let Some(ForwardOrigin::Reflection {
        velocity,
        application_ao,
    }) = wide.reflection()
    else {
        panic!("reflections build the reflection forward");
    };
    assert_eq!((velocity, application_ao), (true, false));
}

#[test]
fn sibling_and_producer_need_a_payload() {
    let fitted = ObjectEffects {
        depth_fitting: true,
        ..effects(false, true)
    };
    let unfitted = effects(false, true);
    for effects in [fitted, unfitted] {
        let config = config(effects, LOW_COLOUR_BUDGET);
        let frame = ObjectFrameInputs {
            depth: DepthMode::Reuse,
            payload: None,
        };
        assert_eq!(config.receiver_sibling(&frame), None, "{effects:?}");
        assert_eq!(config.producer(&frame), None, "{effects:?}");
    }
}

#[test]
#[should_panic(expected = "a receiver payload exists only with resident receivers and metadata")]
fn a_payload_without_resident_metadata_is_a_contradiction() {
    let config = config(effects(false, true), LOW_COLOUR_BUDGET);
    let frame = ObjectFrameInputs {
        depth: DepthMode::Reuse,
        payload: Some(PayloadFrame {
            bias_bits: 0.02f32.to_bits(),
            transmission: false,
        }),
    };
    let _ = config.producer(&frame);
}
