use worldrunner_render_plan::{SceneBlendKind, SceneSsaoReceiver};

use super::enumeration::{
    ObjectContextConfig, ObjectContextId, ObjectEffects, ObjectFrameInputs, ObjectSceneInputs,
    PayloadFrame, ReflectionForward, object_context_sources,
};
use super::{
    ForwardInputs, ForwardOrigin, ObjectContextInputs, ObjectContextSource, object_context_source,
};
use crate::compositor::terms::CaptureTerm;
use crate::renderer::depth::DepthMode;
use crate::scene_metadata::MetadataOutput;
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
            diagnostics: false,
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
        diagnostics: false,
        payload: Some(PayloadFrame {
            bias_bits: 0.02f32.to_bits(),
            transmission: false,
        }),
    };
    let _ = config.producer(&frame);
}

const TERMS: [CaptureTerm; 6] = [
    CaptureTerm::Albedo,
    CaptureTerm::SunVisibility,
    CaptureTerm::DirectDiffuse,
    CaptureTerm::AmbientDiffuse,
    CaptureTerm::EnvironmentSpecular,
    CaptureTerm::SunSpecular,
];

fn names(
    contexts: &[(ObjectContextId, ObjectContextInputs, ObjectContextSource)],
) -> Vec<&'static str> {
    contexts.iter().map(|(id, _, _)| id.name()).collect()
}

fn find(
    contexts: &[(ObjectContextId, ObjectContextInputs, ObjectContextSource)],
    target: ObjectContextId,
) -> &(ObjectContextId, ObjectContextInputs, ObjectContextSource) {
    contexts
        .iter()
        .find(|(id, _, _)| *id == target)
        .unwrap_or_else(|| panic!("missing {target:?}"))
}

fn assert_triples_and_order(
    contexts: &[(ObjectContextId, ObjectContextInputs, ObjectContextSource)],
) {
    let mut order = ObjectContextId::ORDER.iter().peekable();
    for (id, inputs, source) in contexts {
        while order.next_if(|&&slot| slot != *id).is_some() {}
        assert_eq!(order.next(), Some(id), "{id:?} out of ORDER");
        assert_eq!(
            object_context_source(*inputs).expect("enumerated context builds"),
            *source,
            "{id:?}"
        );
    }
}

#[test]
fn receivers_without_metadata_draw_bare_shadowed_forward_and_no_producer() {
    for taa_velocity in [false, true] {
        let cfg = config(
            ObjectEffects {
                taa_velocity,
                ssao: false,
                reflections: None,
                receivers: true,
                depth_fitting: false,
            },
            wgpu::Limits::default().max_color_attachment_bytes_per_sample,
        );
        let scene = ObjectSceneInputs {
            ssao_receiver: SceneSsaoReceiver::DepthAwareGather,
        };
        let frame = ObjectFrameInputs {
            depth: DepthMode::Reuse,
            diagnostics: false,
            payload: None,
        };
        let contexts = object_context_sources(&cfg, scene, &frame).expect("state 1 builds");
        assert_triples_and_order(&contexts);
        assert_eq!(
            names(&contexts),
            vec![
                "forward",
                "alpha",
                "blend",
                "contour",
                "term_albedo",
                "term_sun_visibility",
                "term_direct_diffuse",
                "term_ambient_diffuse",
                "term_environment_specular",
                "term_sun_specular",
                "caster",
            ]
        );
        let (_, forward_inputs, forward_source) = find(&contexts, ObjectContextId::Forward);
        assert_eq!(
            *forward_inputs,
            ObjectContextInputs::Forward(ForwardInputs {
                origin: ForwardOrigin::Shadowed {
                    ssao: false,
                    reflection: false,
                    velocity: taa_velocity,
                },
                receiver: None,
                gather: None,
                diagnostics: false,
            })
        );
        assert_eq!(
            forward_source.source,
            crate::shadows::receiver_sources(false, false, taa_velocity).object
        );
        for term in TERMS {
            let (_, _, term_source) = find(&contexts, ObjectContextId::Term(term));
            let expected = crate::compositor::terms::sources(
                crate::compositor::terms::term_sources(crate::shadows::capture_sources(true), term),
                false,
                false,
            )
            .object;
            assert_eq!(term_source.source, expected, "{term:?}");
        }
    }
}

#[test]
fn receivers_and_metadata_without_payload_skip_producer_and_constructed_forward() {
    let budget = wgpu::Limits::default().max_color_attachment_bytes_per_sample;
    let scene = ObjectSceneInputs {
        ssao_receiver: SceneSsaoReceiver::DepthAwareGather,
    };
    for reflections in [false, true] {
        let cfg = config(
            ObjectEffects {
                taa_velocity: false,
                ssao: true,
                reflections: reflections.then_some(ReflectionForward {
                    application_ao: false,
                }),
                receivers: true,
                depth_fitting: false,
            },
            budget,
        );
        for diagnostics in [false, true] {
            let frame = ObjectFrameInputs {
                depth: DepthMode::Reuse,
                diagnostics,
                payload: None,
            };
            let contexts = object_context_sources(&cfg, scene, &frame).expect("state 2 builds");
            assert_triples_and_order(&contexts);

            let mut expected = Vec::new();
            if reflections {
                expected.push("forward_reflection_resident");
            }
            expected.push("gather");
            if diagnostics {
                expected.push("forward_diagnostics");
            }
            expected.extend(["forward", "alpha", "blend", "contour", "prepass"]);
            if reflections {
                expected.push("prepass_merged");
            }
            for term in TERMS {
                expected.push(ObjectContextId::Term(term).name());
                expected.push(ObjectContextId::TermGather(term).name());
            }
            expected.push("caster");
            assert_eq!(names(&contexts), expected);

            let gathered = ForwardInputs {
                origin: ForwardOrigin::Shadowed {
                    ssao: true,
                    reflection: reflections,
                    velocity: false,
                },
                receiver: None,
                gather: Some(SceneSsaoReceiver::DepthAwareGather),
                diagnostics: false,
            };
            let alpha_forward = ForwardInputs {
                diagnostics,
                ..gathered
            };
            assert_eq!(
                find(&contexts, ObjectContextId::Gather).1,
                ObjectContextInputs::Forward(gathered)
            );
            assert_eq!(
                find(&contexts, ObjectContextId::Alpha).1,
                ObjectContextInputs::Alpha(alpha_forward)
            );
            assert_eq!(
                find(&contexts, ObjectContextId::Blend).1,
                ObjectContextInputs::Blend {
                    alpha: alpha_forward,
                    kind: SceneBlendKind::Straight,
                    depth_write: false,
                }
            );
            assert_eq!(
                find(&contexts, ObjectContextId::Contour).1,
                ObjectContextInputs::Contour(gathered)
            );

            let with_payload = object_context_sources(
                &cfg,
                scene,
                &ObjectFrameInputs {
                    payload: Some(PayloadFrame {
                        bias_bits: 0.02f32.to_bits(),
                        transmission: false,
                    }),
                    ..frame
                },
            )
            .expect("matching payload row builds");
            assert_eq!(
                find(&contexts, ObjectContextId::Forward).2.source,
                find(&with_payload, ObjectContextId::ForwardConstructed)
                    .2
                    .source
            );
        }
    }
}

#[test]
fn metadata_from_depth_fitting_alone_adds_prepass_and_screen_terms_without_gather() {
    let cfg = config(
        ObjectEffects {
            taa_velocity: false,
            ssao: false,
            reflections: None,
            receivers: false,
            depth_fitting: true,
        },
        wgpu::Limits::default().max_color_attachment_bytes_per_sample,
    );
    let scene = ObjectSceneInputs {
        ssao_receiver: SceneSsaoReceiver::DepthAwareGather,
    };
    let frame = ObjectFrameInputs {
        depth: DepthMode::Reuse,
        diagnostics: false,
        payload: None,
    };
    let contexts = object_context_sources(&cfg, scene, &frame).expect("state 3 builds");
    assert_triples_and_order(&contexts);
    assert_eq!(
        names(&contexts),
        vec![
            "forward",
            "alpha",
            "blend",
            "contour",
            "prepass",
            "term_albedo",
            "term_sun_visibility",
            "term_direct_diffuse",
            "term_ambient_diffuse",
            "term_environment_specular",
            "term_sun_specular",
        ]
    );
    assert_eq!(
        find(&contexts, ObjectContextId::Prepass).2.source,
        crate::scene_metadata::sources(MetadataOutput::Normal).object
    );
    for term in TERMS {
        let expected = crate::compositor::terms::sources(
            crate::compositor::terms::term_sources(crate::shadows::capture_sources(false), term),
            true,
            false,
        )
        .object;
        assert_eq!(
            find(&contexts, ObjectContextId::Term(term)).2.source,
            expected,
            "{term:?}"
        );
    }
}

#[test]
#[should_panic(expected = "a receiver payload exists only with resident receivers and metadata")]
fn a_payload_without_resident_receivers_is_a_contradiction() {
    let cfg = config(
        ObjectEffects {
            taa_velocity: false,
            ssao: true,
            reflections: None,
            receivers: false,
            depth_fitting: false,
        },
        LOW_COLOUR_BUDGET,
    );
    let scene = ObjectSceneInputs {
        ssao_receiver: SceneSsaoReceiver::Nearest,
    };
    let frame = ObjectFrameInputs {
        depth: DepthMode::Reuse,
        diagnostics: false,
        payload: Some(PayloadFrame {
            bias_bits: 0.02f32.to_bits(),
            transmission: false,
        }),
    };
    let _ = object_context_sources(&cfg, scene, &frame);
}
