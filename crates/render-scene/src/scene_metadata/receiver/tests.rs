use super::*;

#[test]
fn receiver_layout_is_lossless_and_checks_both_colour_limits() {
    for (layout, bytes, colors) in [
        (ReceiverLayout::Front, 24, 4),
        (ReceiverLayout::Opposing, 48, 6),
    ] {
        assert_eq!(layout.bytes(), bytes);
        let mut limits = wgpu::Limits {
            max_color_attachment_bytes_per_sample: bytes + 16,
            max_color_attachments: colors,
            ..Default::default()
        };
        assert_eq!(layout.validate(&limits, 2), Ok(()));
        limits.max_color_attachment_bytes_per_sample -= 1;
        assert!(layout.validate(&limits, 2).is_err());
        limits.max_color_attachment_bytes_per_sample += 1;
        limits.max_color_attachments -= 1;
        assert!(layout.validate(&limits, 2).is_err());
        assert_eq!(
            layout
                .allocations([65, 49])
                .validate(&wgpu::Limits::default())
                .unwrap(),
            u64::from(bytes) * 65 * 49
        );
    }
}

#[test]
fn receiver_reservations_charge_exact_layouts_only_in_the_paired_sample_domain() {
    use crate::compositor::{ReceiverGradientReservation as Reservation, RendererConfiguration};
    let mut settings = RendererConfiguration::new(
        [65, 49],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    settings.ssao = Some(crate::ssr::neutral_ao());
    settings.receiver_gradients = Reservation::None;
    let limits = wgpu::Limits::default();
    let base = settings.allocations().validate(&limits).unwrap();
    for (reservation, bytes) in [(Reservation::Front, 24), (Reservation::Opposing, 48)] {
        settings.receiver_gradients = reservation;
        assert_eq!(
            settings.allocations().validate(&limits).unwrap() - base,
            bytes * 65 * 49
        );
    }
    for samples in [2, 4, 8] {
        settings.frame.samples = samples;
        settings.receiver_gradients = Reservation::None;
        let base = settings.allocations().validate(&limits).unwrap();
        settings.receiver_gradients = Reservation::Opposing;
        assert_eq!(settings.allocations().validate(&limits).unwrap(), base);
    }
    settings.ssao = None;
    settings.frame.samples = 1;
    settings.receiver_gradients = Reservation::None;
    let base = settings.allocations().validate(&limits).unwrap();
    settings.receiver_gradients = Reservation::Opposing;
    assert_eq!(settings.allocations().validate(&limits).unwrap(), base);
    assert!(!Reservation::None.admits(ReceiverLayout::Front));
    assert!(Reservation::Front.admits(ReceiverLayout::Front));
    assert!(!Reservation::Front.admits(ReceiverLayout::Opposing));
    assert!(Reservation::Opposing.admits(ReceiverLayout::Opposing));
}

fn validate(source: &str) {
    let module = naga::front::wgsl::parse_str(source)
        .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap();
}

#[test]
fn receiver_producers_and_consumers_validate_without_local_receiver_derivatives() {
    for layout in [ReceiverLayout::Front, ReceiverLayout::Opposing] {
        for output in [
            crate::scene_metadata::MetadataOutput::Normal,
            crate::scene_metadata::MetadataOutput::Merged,
        ] {
            let sources = producer_sources(
                output,
                layout,
                0.012,
                crate::scene_metadata::receiver::ReceiverCapture::Normal,
            );
            for (source, input) in [
                (&sources.object, "input.world_position"),
                (&sources.terrain, "input"),
            ] {
                validate(source);
                assert_eq!(source_formats(source), layout.formats());
                assert!(source.contains(&format!(
                    "scene_capture_receiver({input}, projected.normal)"
                )));
            }
        }
        for reflection in [false, true] {
            for velocity in [false, true] {
                let sources = crate::shadows::receiver_sources(true, reflection, velocity);
                for (source, terrain) in [(&sources.object, false), (&sources.terrain, true)] {
                    let probe = probe_source(source);
                    validate(&probe);
                    validate(&consumer_source(&probe, layout, terrain));
                    let source = consumer_source(source, layout, terrain);
                    validate(&source);
                    assert!(!source.contains("dpdx(normal) * shadow.bias.y"));
                    assert!(!source.contains("dpdy(normal) * shadow.bias.y"));
                    assert!(source.contains("scene_receiver_pixel = vec2<i32>"));
                }
                validate(&card_reject_source(&sources.object, layout));
            }
        }
    }
}

#[test]
fn terrain_local_and_producer_share_selected_plane_displacements_at_seams() {
    let crate::shader::ForwardSourceSet {
        terrain: producer, ..
    } = producer_sources(
        crate::scene_metadata::MetadataOutput::Merged,
        ReceiverLayout::Opposing,
        0.012,
        ReceiverCapture::Normal,
    );
    let solve = function_source(&producer, "scene_receiver_displacement");
    for ssao in [false, true] {
        for reflection in [false, true] {
            for velocity in [false, true] {
                let crate::shader::ForwardSourceSet { terrain: local, .. } =
                    crate::shadows::receiver_sources(ssao, reflection, velocity);
                let receiver = function_source(&local, "cascaded_sunlight_visibility");
                assert!(
                    !receiver.contains("dpdx(position)"),
                    "terrain must not cross triangle planes"
                );
                assert!(!receiver.contains("dpdy(position)"));
                for source in crate::terrain::program::source::test_sources(&local) {
                    validate(&source);
                    assert_eq!(
                        function_source(&source, "scene_receiver_displacement"),
                        solve
                    );
                    let shaded = if reflection || velocity {
                        "shaded_terrain"
                    } else {
                        "fs_terrain"
                    };
                    let entry = function_source(&source, shaded);
                    assert!(
                        entry.find("scene_prepare_terrain_receiver(input)").unwrap()
                            < entry.find("scene_surface_lighting(").unwrap()
                    );
                    let receiver = function_source(&source, "cascaded_sunlight_visibility");
                    for axis in ['x', 'y'] {
                        assert!(receiver.contains(&format!("bitcast<vec3<f32>>(select(bitcast<vec3<u32>>(scene_receiver_d{axis} + dpd{axis}(normal) * shadow.bias.y), bitcast<vec3<u32>>(scene_receiver_d{axis}), shadow.bias.y == 0.0))")));
                    }
                }
            }
        }
    }
}

#[test]
fn nonzero_receivers_keep_independent_front_and_opposing_normal_derivatives() {
    for bias in [0.012_f32, -0.012] {
        let crate::shader::ForwardSourceSet { object, terrain } = producer_sources(
            crate::scene_metadata::MetadataOutput::Merged,
            ReceiverLayout::Opposing,
            bias,
            ReceiverCapture::Normal,
        );
        for (source, terrain) in [(object, false), (terrain, true)] {
            let capture = function_source(&source, "scene_capture_receiver");
            for (side, normal) in [(0, "normal"), (1, "-normal")] {
                for axis in ['x', 'y'] {
                    let position = if terrain {
                        format!("scene_receiver_d{axis}")
                    } else {
                        format!("dpd{axis}(position)")
                    };
                    assert!(capture.contains(&format!("let d{axis}_{side} = {position} + dpd{axis}({normal}) * bitcast<f32>({}u);", bias.to_bits())));
                }
            }
            validate(&source);
        }
    }
}

#[test]
fn hardware_terrain_displacement_is_an_explicit_sensitivity_reference() {
    let crate::shader::ForwardSourceSet { terrain: local, .. } =
        crate::shadows::receiver_sources(true, true, true);
    let hardware = hardware_receiver_reference(&local);
    validate(&hardware);
    for source in [&local, &hardware] {
        validate(&probe_source(source));
    }
    assert!(!function_source(&local, "cascaded_sunlight_visibility").contains("dpdx(position)"));
    assert!(function_source(&hardware, "cascaded_sunlight_visibility").contains("dpdx(position)"));
    assert_eq!(
        function_source(&local, "scene_receiver_displacement"),
        function_source(&hardware, "scene_receiver_displacement")
    );
}

#[test]
fn uncovered_receiver_controls_validate_for_each_live_consumer_family() {
    let sources = crate::shadows::receiver_sources(true, true, true);
    for layout in [ReceiverLayout::Front, ReceiverLayout::Opposing] {
        for family in poison::ConsumerFamily::ALL {
            for (source, terrain) in [(&sources.object, false), (&sources.terrain, true)] {
                let consumer = consumer_source(source, layout, terrain);
                let control = poison::source(&consumer, layout, family, terrain);
                validate(&control);
                assert_eq!(
                    control != consumer,
                    terrain == matches!(family, poison::ConsumerFamily::Terrain),
                );
            }
        }
    }
}

#[test]
fn receiver_pixel_initialization_targets_shading_functions_without_changing_material_evaluation() {
    let sources = crate::shadows::receiver_sources(true, false, false);
    let material = function_source(&sources.object, "shade_material");
    for layout in [ReceiverLayout::Front, ReceiverLayout::Opposing] {
        let consumer = consumer_source(&sources.object, layout, false);
        validate(&consumer);
        assert_eq!(function_source(&consumer, "shade_material"), material);
        for name in ["shade", "scene_card_shade"] {
            let body = function_source(&consumer, name);
            let pixel = "scene_receiver_pixel = vec2<i32>(original.clip_position.xy);";
            assert_eq!(body.matches(pixel).count(), 1, "{name}");
            assert!(body.find(pixel).unwrap() < body.find("var input = original;").unwrap());
        }
    }
}
