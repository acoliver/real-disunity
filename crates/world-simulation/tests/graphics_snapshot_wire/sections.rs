//! Section ordering, versioning and dependencies in the graphics snapshot.

use super::*;
use worldrunner_world_simulation::graphics::{DrawBatch, GeneratedColour, RendererListDesc};

#[test]
fn full_and_empty_frames_round_trip_bit_exactly_with_all_required_sections() {
    let empty = encode(&GraphicsSnapshot::default()).unwrap();
    let empty_sections = sections(&empty);
    let expected = [
        *b"WORK", *b"SHDR", *b"MATL", *b"RTEX", *b"GLOB", *b"ENVR", *b"CAMR", *b"LGHT", *b"REND",
        *b"SETS", *b"CNVS", *b"CSHD", *b"CBUF",
    ];
    for tag in expected {
        assert!(
            empty_sections.iter().any(|part| part.tag == tag),
            "missing {tag:?}"
        );
    }
    assert_eq!(encode(&decode(&empty).unwrap()).unwrap(), empty);

    let bytes = encode(&full_snapshot()).unwrap();
    assert_eq!(encode(&decode(&bytes).unwrap()).unwrap(), bytes);
}

#[test]
fn reordered_known_sections_and_unknown_optional_sections_decode_identically() {
    let encoded = encode(&full_snapshot()).unwrap();
    let mut parts = sections(&encoded);
    parts.reverse();
    parts.insert(
        3,
        Section {
            tag: *b"FUTR",
            version: u16::MAX,
            payload: vec![1, 2, 3],
        },
    );
    let reordered = frame(
        &parts
            .iter()
            .map(|part| section(part.tag, part.version, &part.payload))
            .collect::<Vec<_>>(),
    );
    assert_eq!(decode(&reordered).unwrap(), decode(&encoded).unwrap());
}

#[test]
fn missing_and_unsupported_required_sections_are_rejected() {
    let encoded = encode(&GraphicsSnapshot::default()).unwrap();
    let parts = sections(&encoded);
    let missing = frame(
        &parts
            .iter()
            .filter(|part| part.tag != *b"GLOB")
            .map(|part| section(part.tag, part.version, &part.payload))
            .collect::<Vec<_>>(),
    );
    assert_eq!(
        decode(&missing),
        Err(WireError::MissingSection { tag: *b"GLOB" }),
        "GLOB is required even when empty"
    );
    for version in [2, 4] {
        let changed = frame(
            &parts
                .iter()
                .map(|part| {
                    section(
                        part.tag,
                        if part.tag == *b"WORK" {
                            version
                        } else {
                            part.version
                        },
                        &part.payload,
                    )
                })
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            decode(&changed),
            Err(WireError::UnsupportedSectionVersion {
                tag: *b"WORK",
                found: version,
                supported: 3
            }),
            "a required section has its own version"
        );
    }
    let duplicate = frame(&[
        section(*b"WORK", 3, &[0, 0, 0, 0]),
        section(*b"WORK", 3, &[0, 0, 0, 0]),
    ]);
    assert_eq!(
        decode(&duplicate),
        Err(WireError::DuplicateSection { tag: *b"WORK" })
    );
}

#[test]
fn renderer_sets_keep_their_indices_and_invalid_set_indices_are_refused() {
    let snapshot = full_snapshot();
    assert!(!snapshot.renderer_sets.is_empty());
    assert!(!snapshot.record_sets.is_empty());
    assert_eq!(decode(&encode(&snapshot).unwrap()).unwrap(), snapshot);
    let mut invalid = snapshot.clone();
    invalid.renderer_sets.make_mut()[0] = vec![u32::MAX];
    assert_eq!(
        decode(&encode(&invalid).unwrap()),
        Err(WireError::RendererOutOfRange(u32::MAX))
    );
    let mut invalid = snapshot;
    let work = *invalid.record_sets.keys().next().unwrap();
    invalid.record_sets.make_mut().insert(work, u32::MAX);
    assert_eq!(
        decode(&encode(&invalid).unwrap()),
        Err(WireError::InvalidRecordSet {
            work,
            set: u32::MAX
        })
    );
}

#[test]
fn removing_renderer_geometry_providers_does_not_silently_default_meshes() {
    let mut snapshot = full_snapshot();
    let geometry = generated_geometry(&snapshot, GeneratedColour::Linear);
    snapshot.renderers.make_mut()[0].mesh = geometry;
    let parts = sections(&encode(&snapshot).unwrap());
    for tag in [*b"MESH", *b"GMSH"] {
        let missing = frame(
            &parts
                .iter()
                .filter(|part| part.tag != tag)
                .map(|part| section(part.tag, part.version, &part.payload))
                .collect::<Vec<_>>(),
        );
        assert_eq!(decode(&missing), Err(WireError::MissingSection { tag }));
    }
}

#[test]
fn section_headers_reject_truncation_and_overflow_lengths() {
    let encoded = encode(&GraphicsSnapshot::default()).unwrap();
    for length in 0..encoded.len() {
        assert!(decode(&encoded[..length]).is_err(), "cut at {length}");
    }
    let mut invalid = encoded.clone();
    invalid[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode(&invalid).is_err());
}

const GEOMETRY_TINT: [f32; 4] = [101.25, 102.5, 103.75, 104.];

fn generated_geometry(snapshot: &GraphicsSnapshot, colour: GeneratedColour) -> RendererMesh {
    use std::sync::Arc;
    use worldrunner_world_simulation::graphics::{UiExtraUv, UiGeometry, UiVertex};

    RendererMesh::Generated {
        component: *snapshot.cameras.keys().next().unwrap(),
        tint: GEOMETRY_TINT,
        colour,
        sort_origin: [1., 2., 3.],
        geometry: Arc::new(
            UiGeometry::new(
                vec![UiVertex {
                    position: [0., 1., 2.],
                    normal: [0.; 3],
                    uv: [0., 1.],
                    color: [1.; 4],
                    extra_uv: UiExtraUv::default(),
                }],
                vec![0, 0, 0],
            )
            .unwrap(),
        ),
    }
}

#[test]
fn malformed_canvas_payloads_are_rejected_before_use() {
    let mut snapshot = full_snapshot();
    let geometry = generated_geometry(&snapshot, GeneratedColour::CanvasGamma);
    snapshot.renderers.make_mut()[0].mesh = geometry;
    let parts = sections(&encode(&snapshot).unwrap());
    let payload = &parts
        .iter()
        .find(|part| part.tag == *b"GMSH")
        .unwrap()
        .payload;
    let counts = 4 + 4 + 1 + 16 + 12 + 16; // Count, row, colour, component, origin and tint.
    assert_eq!(
        payload[counts - 16..counts],
        GEOMETRY_TINT.map(f32::to_le_bytes).concat()
    );
    for (offset, replacement, error) in [
        (0, u32::MAX, WireError::TooLong),
        (4, u32::MAX, WireError::TooLong),
        (0, 1 << 20, WireError::Truncated),
        (4, 2, WireError::InvalidGeneratedGeometry),
        (8, f32::NAN.to_bits(), WireError::InvalidGeneratedGeometry),
        (
            8 + 12,
            f32::NAN.to_bits(),
            WireError::InvalidGeneratedGeometry,
        ),
        (8 + 72, 1, WireError::InvalidGeneratedGeometry),
    ] {
        let mut invalid = parts.clone();
        let geometry = invalid
            .iter_mut()
            .find(|part| part.tag == *b"GMSH")
            .unwrap();
        geometry.payload[counts + offset..counts + offset + 4]
            .copy_from_slice(&replacement.to_le_bytes());
        let bytes = frame(
            &invalid
                .iter()
                .map(|part| section(part.tag, part.version, &part.payload))
                .collect::<Vec<_>>(),
        );
        assert_eq!(decode(&bytes), Err(error));
    }
}

#[test]
fn batch_list_draw_and_global_records_replay_in_their_original_order() {
    let mut snapshot = full_snapshot();
    let material = *snapshot.materials.keys().next().unwrap();
    let buffer = *snapshot.compute_buffers.keys().next().unwrap();
    let list = 0x0102_0304_0506_0708;
    snapshot.work.make_mut().extend([
        OffscreenWork::SetGlobalKeyword {
            name: "ORDER_A".into(),
            enabled: true,
        },
        OffscreenWork::DrawMeshBatch {
            mesh: (1 << 41) + 9,
            material,
            submesh: 2,
            pass: -1,
            batch: DrawBatch {
                buffer,
                offset: 0,
                size: 16,
                metadata: vec![("_Color".into(), 0x1234)],
                visible: vec![2, 0],
                pass_tags: vec!["UniversalForward".into()],
                layer: 4,
                list,
                split_visibility_mask: 3,
                flags: 7,
            },
        },
        OffscreenWork::CreateRendererList {
            id: list,
            desc: RendererListDesc::Draw {
                cull: 1,
                pass_tags: vec!["UniversalForward".into()],
                queue_min: 0,
                queue_max: 2500,
                layer_mask: 0xFFFF_FFFF,
                rendering_layer_mask: 0x8000_0001,
                sorting: 0x1234,
                per_object: 0x56,
                override_material: Some(material),
                override_pass: 2,
            },
        },
        OffscreenWork::DrawRendererList { list },
        OffscreenWork::SetGlobalKeyword {
            name: "ORDER_B".into(),
            enabled: false,
        },
    ]);
    let encoded = encode(&snapshot).unwrap();
    let tags = sections(&encoded)
        .iter()
        .map(|part| part.tag)
        .collect::<Vec<_>>();
    for tag in [*b"BATC", *b"BLYR", *b"BLST", *b"LIST"] {
        assert!(tags.contains(&tag), "missing table or column {tag:?}");
    }
    assert_eq!(decode(&encoded).unwrap().work, snapshot.work);
}

#[test]
fn referenced_batch_columns_are_required() {
    let mut snapshot = full_snapshot();
    let material = *snapshot.materials.keys().next().unwrap();
    let buffer = *snapshot.compute_buffers.keys().next().unwrap();
    snapshot.work.make_mut().push(OffscreenWork::DrawMeshBatch {
        mesh: 1,
        material,
        submesh: 0,
        pass: 0,
        batch: DrawBatch {
            buffer,
            offset: 0,
            size: 4,
            metadata: vec![],
            visible: vec![],
            pass_tags: vec![],
            layer: 1,
            list: 0,
            split_visibility_mask: 0,
            flags: 0,
        },
    });
    let encoded = encode(&snapshot).unwrap();
    let parts = sections(&encoded);
    for required in [*b"BLYR", *b"BLST"] {
        let missing = frame(
            &parts
                .iter()
                .filter(|part| part.tag != required)
                .map(|part| section(part.tag, part.version, &part.payload))
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            decode(&missing),
            Err(WireError::MissingSection { tag: required })
        );
    }
}

#[test]
fn removed_camera_ui_opcode_is_refused() {
    let payload = [1, 0, 0, 0, 24];
    assert_eq!(
        decode(&with_section(*b"WORK", &payload)),
        Err(WireError::UnknownTag(24))
    );
}
