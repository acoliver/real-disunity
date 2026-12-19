use worldrunner_render_plan::{SceneBlendKind, SceneSsaoReceiver};

use super::enumeration::PayloadFrame;
use super::{
    ContextRefusal, EntryClass, ForwardInputs, ForwardOrigin, ObjectContextInputs, ProducerInputs,
    ReceiverSibling, TermInputs, object_context_source, step,
};
use crate::compositor::terms::CaptureTerm;
use crate::object::program::{Caster, Entry};
use crate::scene_metadata::MetadataOutput;
use crate::scene_metadata::receiver::{ReceiverCapture, ReceiverLayout};

const TERMS: [CaptureTerm; 6] = [
    CaptureTerm::Albedo,
    CaptureTerm::SunVisibility,
    CaptureTerm::DirectDiffuse,
    CaptureTerm::AmbientDiffuse,
    CaptureTerm::EnvironmentSpecular,
    CaptureTerm::SunSpecular,
];

fn forward(origin: ForwardOrigin) -> ForwardInputs {
    ForwardInputs {
        origin,
        receiver: None,
        gather: None,
        diagnostics: false,
    }
}

fn source(inputs: ObjectContextInputs) -> String {
    object_context_source(inputs)
        .unwrap_or_else(|refusal| panic!("{inputs:?} refused: {refusal}"))
        .source
}

#[test]
fn the_caster_builds() {
    let caster = object_context_source(ObjectContextInputs::Caster).expect("the caster builds");
    assert_eq!(caster.entry, EntryClass::Caster);
    assert!(!caster.previous_transforms);
    assert_eq!(caster.source, crate::shadows::depth_source());
}

/// The branches the configuration set never reaches, against direct production calls.
#[test]
fn unexercised_origins_and_producers_match_their_constructors() {
    for velocity in [false, true] {
        let reflection = source(ObjectContextInputs::Forward(forward(
            ForwardOrigin::Reflection {
                velocity,
                application_ao: true,
            },
        )));
        let expected = crate::ssr::forward::velocity_sources(
            crate::shader::ForwardSources::STOCK,
            velocity,
            true,
        );
        assert_eq!(reflection, expected.object);

        let shadowed = source(ObjectContextInputs::Forward(forward(
            ForwardOrigin::Shadowed {
                ssao: false,
                reflection: true,
                velocity,
            },
        )));
        let stock = crate::shader::ForwardSources {
            object: crate::shadows::SHADOWED_WGSL,
            terrain: crate::shadows::shadowed_terrain_source(),
        };
        let expected = crate::ssr::forward::velocity_sources(stock, velocity, false);
        assert_eq!(
            shadowed, expected.object,
            "shadowed reflections never apply AO"
        );
    }
    for (transmission, capture) in [
        (false, ReceiverCapture::Position),
        (true, ReceiverCapture::Normal),
    ] {
        let payload = PayloadFrame {
            bias_bits: 0.0f32.to_bits(),
            transmission,
        };
        assert_eq!(payload.capture(), capture);
        let producer = source(ObjectContextInputs::Producer(ProducerInputs {
            output: MetadataOutput::Normal,
            layout: payload.layout(),
            bias_bits: payload.bias_bits,
            capture: payload.capture(),
        }));
        let expected = crate::scene_metadata::receiver::producer_sources(
            MetadataOutput::Normal,
            ReceiverLayout::Front,
            0.0,
            capture,
        );
        assert_eq!(producer, expected.object, "{capture:?}");
    }
}

#[test]
fn blends_share_the_alpha_text_and_carry_their_entry() {
    let selected = forward(ForwardOrigin::Plain {
        taa_velocity: true,
        ssao: true,
    });
    let alpha = object_context_source(ObjectContextInputs::Alpha(selected)).unwrap();
    assert_eq!(alpha.entry, EntryClass::Forward);
    assert!(!alpha.previous_transforms);
    for kind in [
        SceneBlendKind::Straight,
        SceneBlendKind::Premultiplied,
        SceneBlendKind::Additive,
    ] {
        for depth_write in [false, true] {
            let blend = object_context_source(ObjectContextInputs::Blend {
                alpha: selected,
                kind,
                depth_write,
            })
            .unwrap();
            assert_eq!(blend.source, alpha.source);
            assert_eq!(blend.entry, EntryClass::Blend(kind, depth_write));
            assert!(!blend.previous_transforms);
        }
    }
}

/// The instrumented alpha decides the reflection replay on the uninstrumented selected text.
#[test]
fn instrumented_alpha_reads_reflections_from_the_undiagnosed_text() {
    let selected = ForwardInputs {
        diagnostics: true,
        ..forward(ForwardOrigin::Reflection {
            velocity: false,
            application_ao: false,
        })
    };
    let expected = crate::ssr::forward::replay_source(
        &crate::renderer::local_light_diagnostics::source(crate::shader::ENVIRONMENT_WGSL),
        false,
    );
    assert_eq!(source(ObjectContextInputs::Alpha(selected)), expected);
}

#[test]
#[should_panic(expected = "only shadowed forwards build receiver siblings")]
fn a_receiver_sibling_needs_a_shadowed_origin() {
    let _ = object_context_source(ObjectContextInputs::Forward(ForwardInputs {
        receiver: Some(ReceiverSibling {
            layout: ReceiverLayout::Front,
            card_reject: false,
        }),
        ..forward(ForwardOrigin::Plain {
            taa_velocity: false,
            ssao: true,
        })
    }));
}

#[test]
#[should_panic(expected = "no gather sibling exists")]
fn a_forward_gather_needs_screen_occlusion() {
    let _ = object_context_source(ObjectContextInputs::Forward(ForwardInputs {
        gather: Some(SceneSsaoReceiver::DepthAwareGather),
        ..forward(ForwardOrigin::Plain {
            taa_velocity: false,
            ssao: false,
        })
    }));
}

#[test]
#[should_panic(expected = "no gather sibling exists")]
fn a_term_gather_needs_screen_metadata() {
    let _ = object_context_source(ObjectContextInputs::Term(TermInputs {
        term: CaptureTerm::Albedo,
        shadowed: false,
        screen: None,
        gather: Some(SceneSsaoReceiver::DepthAwareGather),
    }));
}

#[test]
#[should_panic(expected = "contours draw the uninstrumented forward")]
fn a_contour_parent_is_uninstrumented() {
    let _ = object_context_source(ObjectContextInputs::Contour(ForwardInputs {
        diagnostics: true,
        ..forward(ForwardOrigin::Plain {
            taa_velocity: false,
            ssao: false,
        })
    }));
}

#[test]
fn forward_steps_accept_only_forward_contexts() {
    let value = forward(ForwardOrigin::Plain {
        taa_velocity: false,
        ssao: false,
    });
    assert_eq!(ObjectContextInputs::Forward(value).forward("alpha"), value);
    let refused = std::panic::catch_unwind(|| {
        ObjectContextInputs::Prepass(MetadataOutput::Normal).forward("alpha")
    })
    .expect_err("a prepass is not a forward context");
    let message = refused
        .downcast_ref::<String>()
        .expect("the panic carries a formatted message");
    assert!(
        message.starts_with("alpha of a non-forward context: Prepass(Normal)"),
        "{message}"
    );
}

/// The term gather siblings against direct production calls, for every term, shadowing and
/// screen; `Nearest` never gathers.
#[test]
fn term_gather_siblings_match_the_receiver_source() {
    let receiver = SceneSsaoReceiver::DepthAwareGather;
    for term in TERMS {
        for shadowed in [false, true] {
            for reflection in [false, true] {
                let inputs = TermInputs {
                    term,
                    shadowed,
                    screen: Some(reflection),
                    gather: None,
                };
                let text = crate::compositor::terms::sources(
                    crate::compositor::terms::term_sources(
                        crate::shadows::capture_sources(shadowed),
                        term,
                    ),
                    true,
                    reflection,
                )
                .object;
                assert_eq!(source(ObjectContextInputs::Term(inputs)), text);
                let gathered = source(ObjectContextInputs::Term(TermInputs {
                    gather: Some(receiver),
                    ..inputs
                }));
                assert_eq!(
                    gathered,
                    crate::ssao::receiver::source(&text, receiver),
                    "{inputs:?}"
                );
                assert_eq!(step::gather(&text, SceneSsaoReceiver::Nearest), None);
            }
        }
    }
}

#[test]
fn entry_classes_drop_only_the_caster_depth_state() {
    let caster = Caster {
        compare: wgpu::CompareFunction::LessEqual,
        bias: wgpu::DepthBiasState::default(),
    };
    assert_eq!(EntryClass::of(&Entry::Forward), EntryClass::Forward);
    assert_eq!(
        EntryClass::of(&Entry::Blend(SceneBlendKind::Additive, true)),
        EntryClass::Blend(SceneBlendKind::Additive, true)
    );
    assert_eq!(EntryClass::of(&Entry::Contour), EntryClass::Contour);
    assert_eq!(EntryClass::of(&Entry::Caster(caster)), EntryClass::Caster);
}

#[test]
#[should_panic(expected = "celestial contexts are not object contexts")]
fn celestial_entries_have_no_class() {
    let _ = EntryClass::of(&Entry::Celestial);
}

/// The digest writes these strings into its context map, and production panics with the
/// contour one.
#[test]
fn refusals_display_their_exact_messages() {
    assert_eq!(
        ContextRefusal::ContourWithoutInvariantPosition.to_string(),
        "contour producers must keep invariant raster positions"
    );
    assert_eq!(
        ContextRefusal::CasterKeepsInvariantPosition.to_string(),
        "the caster keeps an invariant position after the independent rewrite"
    );
}

#[test]
fn verbatim_stored_text_diagnoses_and_keeps_undiagnosed_motion_flag() {
    use super::StoredText;
    let plain = crate::shader::ENVIRONMENT_WGSL;
    let moving = crate::velocity::object_source(plain);

    let plain_diag = StoredText::verbatim(plain, true);
    assert_eq!(plain_diag.source(), step::diagnostics(plain));
    assert!(!plain_diag.previous_transforms());

    let moving_diag = StoredText::verbatim(&moving, true);
    assert_eq!(moving_diag.source(), step::diagnostics(&moving));
    assert!(moving_diag.previous_transforms());
}

#[test]
fn verbatim_specializations_match_their_step_functions_and_cache_unlit() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let gpu = crate::device::GpuContext::shared_for_test().unwrap();
    let device = gpu.device();
    let target = crate::renderer::SceneTarget {
        format: wgpu::TextureFormat::Rgba16Float,
        samples: 1,
    };
    let shadowed_sources = crate::shadows::receiver_sources(true, true, true);
    let shadow_layout = crate::shadows::local_receiver_layout(device);
    let screen_layout = crate::ssr::forward::layout(device);
    let pipelines = crate::renderer::ScenePipelines::with_screen_space(
        device,
        target,
        &shadowed_sources.object,
        &shadowed_sources.terrain,
        Some(&shadow_layout),
        Some(&screen_layout),
    );
    assert_eq!(
        pipelines.unlit_source(),
        crate::renderer::unlit_source(&shadowed_sources.object)
    );

    let sibling = pipelines.for_receiver_gradients(ReceiverLayout::Front, false);
    let expected_sibling = step::receiver(
        &shadowed_sources.object,
        ReceiverSibling {
            layout: ReceiverLayout::Front,
            card_reject: false,
        },
    );
    assert_eq!(sibling.object_context().stored_source(), expected_sibling);

    let gathered = sibling.for_receiver(SceneSsaoReceiver::DepthAwareGather);
    let expected_gather =
        step::gather(&expected_sibling, SceneSsaoReceiver::DepthAwareGather).unwrap();
    assert_eq!(gathered.object_context().stored_source(), expected_gather);

    let diagnosed = gathered.local_light_diagnostics_variant();
    assert_eq!(
        diagnosed.object_context().stored_source(),
        step::diagnostics(&expected_gather)
    );

    let alpha = diagnosed.alpha_context();
    assert_eq!(
        alpha.stored_source(),
        step::alpha(&expected_gather, true, true)
    );
    assert!(!alpha.writes_previous_transforms());

    let blend = alpha.blend(SceneBlendKind::Straight, false);
    assert_eq!(blend.stored_source(), alpha.stored_source());
    assert_eq!(
        EntryClass::of(&blend.entry()),
        EntryClass::Blend(SceneBlendKind::Straight, false)
    );

    let contour = gathered.object_context().contour();
    assert_eq!(
        contour.stored_source(),
        step::contour(&expected_gather).unwrap()
    );
    assert_eq!(
        contour.writes_previous_transforms(),
        gathered.object_context().writes_previous_transforms()
    );
}
