//! Zero-bias receivers capture quad operands before coverage rejection.
use super::*;

#[test]
fn receiver_capture_specializes_only_exact_zero_front_without_transmission() {
    for layout in [ReceiverLayout::Front, ReceiverLayout::Opposing] {
        for transmission in [false, true] {
            for bias in [0.0, -0.0, f32::from_bits(1), -f32::from_bits(1), 0.012] {
                let expected = if layout == ReceiverLayout::Front && bias == 0.0 && !transmission {
                    ReceiverCapture::Position
                } else {
                    ReceiverCapture::Normal
                };
                assert_eq!(
                    ReceiverCapture::select(layout, bias, transmission),
                    expected
                );
            }
        }
    }
}

#[test]
fn position_capture_sources_validate_for_both_signed_zeros_and_outputs() {
    for output in [
        super::super::MetadataOutput::Normal,
        super::super::MetadataOutput::Merged,
    ] {
        for bias in [0.0, -0.0] {
            let crate::shader::ForwardSourceSet { object, terrain } = producer_sources(
                output,
                ReceiverLayout::Front,
                bias,
                ReceiverCapture::Position,
            );
            for (source, terrain) in [(object, false), (terrain, true)] {
                let module = naga::front::wgsl::parse_str(&source).unwrap();
                naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::all(),
                )
                .validate(&module)
                .unwrap();
                let capture = function_source(&source, "scene_capture_receiver");
                assert!(!capture.contains("dpdx(normal)"));
                assert!(!capture.contains("dpdy(normal)"));
                let (dx, dy) = if terrain {
                    ("scene_receiver_dx", "scene_receiver_dy")
                } else {
                    ("dpdx(position)", "dpdy(position)")
                };
                assert!(capture.contains(&format!("let dx_0 = {dx};")));
                assert!(capture.contains(&format!("let dy_0 = {dy};")));
                assert_eq!(source_formats(&source), ReceiverLayout::Front.formats());
            }
        }
    }
}

#[test]
fn position_capture_survives_every_terrain_runtime_surface() {
    for output in [
        super::super::MetadataOutput::Normal,
        super::super::MetadataOutput::Merged,
    ] {
        for bias in [0.0, -0.0] {
            let crate::shader::ForwardSourceSet { terrain, .. } = producer_sources(
                output,
                ReceiverLayout::Front,
                bias,
                ReceiverCapture::Position,
            );
            for source in crate::terrain::program::source::test_sources(&terrain) {
                let body = function_source(&source, "fs_terrain");
                assert_eq!(body.matches("scene_capture_receiver(").count(), 1);
                assert!(body.contains("receiver_0_a, receiver_0_b"));
                assert_eq!(source_formats(&source), ReceiverLayout::Front.formats());
                let capture = function_source(&source, "scene_capture_receiver");
                assert_eq!(capture, function_source(&terrain, "scene_capture_receiver"));
                assert!(capture.contains("scene_prepare_terrain_receiver(input);"));
                assert!(capture.contains("let dx_0 = scene_receiver_dx;"));
                assert!(capture.contains("let dy_0 = scene_receiver_dy;"));
                assert!(!capture.contains("dpdx(normal)"));
                assert!(!capture.contains("dpdy(normal)"));
                assert_eq!(
                    function_source(&source, "scene_receiver_displacement"),
                    function_source(&terrain, "scene_receiver_displacement")
                );
                let module = naga::front::wgsl::parse_str(&source).unwrap();
                naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::all(),
                )
                .validate(&module)
                .unwrap();
            }
        }
    }
}

#[test]
#[should_panic(expected = "evaluation != ReceiverCapture::Position")]
fn position_capture_rejects_nonzero_bias() {
    producer_sources(
        super::super::MetadataOutput::Merged,
        ReceiverLayout::Front,
        f32::from_bits(1),
        ReceiverCapture::Position,
    );
}

#[test]
fn position_capture_survives_every_object_runtime_variant() {
    use worldrunner_render_program::module::{
        StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
    };
    for output in [
        super::super::MetadataOutput::Normal,
        super::super::MetadataOutput::Merged,
    ] {
        for bias in [0.0, -0.0] {
            let crate::shader::ForwardSourceSet { object, .. } = producer_sources(
                output,
                ReceiverLayout::Front,
                bias,
                ReceiverCapture::Position,
            );
            let source = crate::renderer::depth::DepthMode::Independent.vertex_source(&object);
            assert_eq!(source, object);
            let vertex = StageProgram::new(
                StageModule {
                    source: StageSource::Wgsl(std::sync::Arc::from(source.as_ref())),
                    entry_point: crate::shader::VERTEX_ENTRY_POINT.to_owned(),
                    kind: StageKind::Vertex,
                },
                StageDeclarations::default(),
            )
            .unwrap();
            let body = function_source(&object, "reflection_metadata");
            assert!(
                body.find("scene_capture_receiver(").unwrap()
                    < body.find("if !scene_geometry_covered(input)").unwrap()
            );
            assert!(body.contains("receiver_0_a, receiver_0_b"));
            for key in crate::pipeline::PipelineKey::ALL {
                let fragment = vertex
                    .sibling(key.fragment_entry(), StageKind::Fragment)
                    .unwrap()
                    .with_overrides(&key.fragment_constants(1))
                    .unwrap();
                assert_eq!(fragment.module().source, vertex.module().source);
                let entry = function_source(&object, key.fragment_entry());
                assert!(entry.contains("reflection_metadata("));
                if key.relief {
                    let value = if output == super::super::MetadataOutput::Merged {
                        "surface"
                    } else {
                        "metadata"
                    };
                    assert!(entry.contains(&format!("{value}.receiver_0_a")));
                    assert!(entry.contains(&format!("{value}.receiver_0_b")));
                }
            }
        }
    }
}
