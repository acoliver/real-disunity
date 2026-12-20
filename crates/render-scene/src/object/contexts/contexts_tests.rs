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

#[test]
fn depth_and_raster_specializations_preserve_non_forward_records() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let gpu = crate::device::GpuContext::shared_for_test().unwrap();
    let device = gpu.device();
    let uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r2b test prepass uniform"),
        size: 256,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    });

    let (prepass, _) = crate::scene_metadata::pipelines(device, &uniform, MetadataOutput::Normal);
    let prepass_depth = prepass.for_depth(crate::renderer::depth::DepthMode::Shared);
    assert_eq!(
        prepass_depth.object_context().inputs(),
        ObjectContextInputs::Prepass(MetadataOutput::Normal)
    );

    let producer_inputs = ProducerInputs {
        output: MetadataOutput::Merged,
        layout: ReceiverLayout::Front,
        bias_bits: 0.02_f32.to_bits(),
        capture: ReceiverCapture::Normal,
    };
    let producer_sources = crate::scene_metadata::receiver::producer_sources(
        producer_inputs.output,
        producer_inputs.layout,
        f32::from_bits(producer_inputs.bias_bits),
        producer_inputs.capture,
    );
    let producer = crate::renderer::ScenePipelines::from_inputs(
        device,
        crate::renderer::SceneTarget {
            format: wgpu::TextureFormat::Rgba16Float,
            samples: 1,
        },
        ObjectContextInputs::Producer(producer_inputs),
        &producer_sources.terrain,
        None,
        None,
    );
    let producer_depth = producer.for_depth(crate::renderer::depth::DepthMode::Shared);
    assert_eq!(
        producer_depth.object_context().inputs(),
        ObjectContextInputs::Producer(producer_inputs)
    );

    let term =
        crate::compositor::terms::pipelines_for(device, CaptureTerm::Albedo, None, Some(false));
    let term_raster = term.for_raster(
        worldrunner_render_plan::SceneSpecularConvention::default(),
        wgpu::FrontFace::Cw,
    );
    assert_eq!(
        term_raster.object_context().inputs(),
        ObjectContextInputs::Term(TermInputs {
            term: CaptureTerm::Albedo,
            shadowed: false,
            screen: Some(false),
            gather: None,
        })
    );
}

#[test]
fn non_forward_and_gather_order_specializations_panic() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let gpu = crate::device::GpuContext::shared_for_test().unwrap();
    let device = gpu.device();
    let uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r2b panic test prepass uniform"),
        size: 256,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    });
    let (prepass, _) = crate::scene_metadata::pipelines(device, &uniform, MetadataOutput::Normal);

    let assert_panics = |label: &str, expected: &str, call: &mut dyn FnMut()| {
        let payload =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)).expect_err(label);
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or("");
        assert!(
            message.contains(expected),
            "{label}: unexpected panic {message:?}"
        );
    };
    assert_panics("receiver sibling", "of a non-forward context", &mut || {
        let _ = prepass.for_receiver_gradients(ReceiverLayout::Front, false);
    });
    assert_panics(
        "diagnostics variant",
        "of a non-forward context",
        &mut || {
            let _ = prepass.local_light_diagnostics_variant();
        },
    );
    assert_panics("alpha", "of a non-forward context", &mut || {
        let _ = prepass.alpha_context();
    });

    let shadow_layout = crate::shadows::local_receiver_layout(device);
    let screen_layout = crate::ssao::ambient_layout(device);
    let shadowed_sources = crate::shadows::receiver_sources(true, false, false);
    let shadowed = crate::renderer::ScenePipelines::from_inputs(
        device,
        crate::renderer::SceneTarget {
            format: wgpu::TextureFormat::Rgba16Float,
            samples: 1,
        },
        ObjectContextInputs::Forward(ForwardInputs {
            origin: ForwardOrigin::Shadowed {
                ssao: true,
                reflection: false,
                velocity: false,
            },
            receiver: None,
            gather: None,
            diagnostics: false,
        }),
        &shadowed_sources.terrain,
        Some(&shadow_layout),
        Some(&screen_layout),
    );
    let gathered = shadowed.for_receiver(SceneSsaoReceiver::DepthAwareGather);
    assert_panics(
        "receiver sibling on gathered forward",
        "receiver sibling of a gathered forward",
        &mut || {
            let _ = gathered.for_receiver_gradients(ReceiverLayout::Front, false);
        },
    );
}

#[test]
fn recorded_blend_contexts_record_their_kind_and_entry_class() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let gpu = crate::device::GpuContext::shared_for_test().unwrap();
    let device = gpu.device();
    let pipelines = crate::renderer::ScenePipelines::new(
        device,
        crate::renderer::ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let alpha = pipelines.alpha_context();
    let expected_forward = ForwardInputs {
        origin: ForwardOrigin::Plain {
            taa_velocity: false,
            ssao: false,
        },
        receiver: None,
        gather: None,
        diagnostics: false,
    };
    assert_eq!(alpha.inputs(), ObjectContextInputs::Alpha(expected_forward));

    for (kind, depth_write) in [
        (SceneBlendKind::Straight, false),
        (SceneBlendKind::Additive, true),
    ] {
        let blend = alpha.blend(kind, depth_write);
        assert_eq!(
            blend.inputs(),
            ObjectContextInputs::Blend {
                alpha: expected_forward,
                kind,
                depth_write,
            }
        );
        assert_eq!(
            EntryClass::of(&blend.entry()),
            EntryClass::Blend(kind, depth_write)
        );
    }
}

#[test]
fn for_receiver_records_term_gather_and_keeps_non_gathering_parents() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let gpu = crate::device::GpuContext::shared_for_test().unwrap();
    let device = gpu.device();

    for screen in [false, true] {
        let expected_screen = if screen {
            crate::terrain::program::Screen::ReflectionGather
        } else {
            crate::terrain::program::Screen::AmbientGather
        };
        let pipelines = crate::compositor::terms::pipelines_for(
            device,
            CaptureTerm::Albedo,
            None,
            Some(screen),
        );
        let nearest = pipelines.for_receiver(SceneSsaoReceiver::Nearest);
        assert_eq!(
            nearest.object_context().id(),
            pipelines.object_context().id()
        );
        let gathered = pipelines.for_receiver(SceneSsaoReceiver::DepthAwareGather);
        let expected = ObjectContextInputs::Term(TermInputs {
            term: CaptureTerm::Albedo,
            shadowed: false,
            screen: Some(screen),
            gather: Some(SceneSsaoReceiver::DepthAwareGather),
        });
        assert_eq!(gathered.object_context().inputs(), expected);
        assert_eq!(gathered.object_context().stored_source(), source(expected));
        assert_eq!(gathered.object_context().screen(), Some(expected_screen));
        assert!(gathered.has_ao_receiver());
    }

    let plain_term =
        crate::compositor::terms::pipelines_for(device, CaptureTerm::Albedo, None, None);
    let plain_selected = plain_term.for_receiver(SceneSsaoReceiver::DepthAwareGather);
    assert_eq!(
        plain_selected.object_context().id(),
        plain_term.object_context().id()
    );

    let uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r2c gather guard prepass uniform"),
        size: 256,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    });
    let (prepass, _) = crate::scene_metadata::pipelines(device, &uniform, MetadataOutput::Normal);
    assert_eq!(
        prepass
            .for_receiver(SceneSsaoReceiver::DepthAwareGather)
            .object_context()
            .id(),
        prepass.object_context().id()
    );

    let producer_inputs = ProducerInputs {
        output: MetadataOutput::Normal,
        layout: ReceiverLayout::Front,
        bias_bits: 0.02_f32.to_bits(),
        capture: ReceiverCapture::Normal,
    };
    let producer_sources = crate::scene_metadata::receiver::producer_sources(
        producer_inputs.output,
        producer_inputs.layout,
        f32::from_bits(producer_inputs.bias_bits),
        producer_inputs.capture,
    );
    let producer = crate::renderer::ScenePipelines::from_inputs(
        device,
        crate::renderer::SceneTarget {
            format: wgpu::TextureFormat::Rgba16Float,
            samples: 1,
        },
        ObjectContextInputs::Producer(producer_inputs),
        &producer_sources.terrain,
        None,
        None,
    );
    assert_eq!(
        producer
            .for_receiver(SceneSsaoReceiver::DepthAwareGather)
            .object_context()
            .id(),
        producer.object_context().id()
    );
}

#[test]
fn every_enumerated_context_lacks_the_decal_shapes_marker() {
    use crate::stock_digest_contexts::{
        buildable, configuration_set, enumeration_key, object_inputs,
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut checked = 0usize;
    for (construction, device, receiver, frame) in configuration_set() {
        if buildable(construction, &device, frame).is_err() {
            continue;
        }
        let (config, scene, frame_inputs) = object_inputs(construction, &device, receiver, frame);
        if !seen.insert(enumeration_key(&config, scene, &frame_inputs)) {
            continue;
        }
        let contexts = super::enumeration::object_context_sources(&config, scene, &frame_inputs)
            .expect("configuration_set rows build");
        for (id, _, context) in contexts {
            assert!(
                !context.source.contains(crate::draw::decals::SHAPES_MARKER),
                "{} carried decals::SHAPES_MARKER before composition",
                id.name()
            );
            checked += 1;
        }
    }
    assert!(checked > 0);
}
