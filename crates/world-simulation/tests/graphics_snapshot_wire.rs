//! The byte encoding of a graphics snapshot: it round-trips every field and refuses bad input.

use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use worldrunner_world_simulation::graphics::snapshot_wire::{
    MAX_SNAPSHOT_BYTES, WireError, decode, encode,
};
use worldrunner_world_simulation::graphics::{
    ComputeKernel, ComputeShaderId, DrawBatch, GraphicsSnapshot, MaterialEdit, MaterialId,
    OffscreenWork, PropertyValue, RenderTextureId, RendererListDesc, RendererMesh, ShaderSource,
    TargetRef, TextureRef, TextureSlot, WorldComputeShader, WorldSampler,
};
use worldrunner_world_simulation::presentation::{Camera, CameraClear, Projection};
use worldrunner_world_simulation::{MeshRenderer, RendererKind, SkinRoot, World};

mod graphics_world;
use graphics_world::{
    camera, material, render_texture, renderer, renderer_with, shader, snapshot, world,
};

use worldrunner_world_simulation::graphics::GeneratedColour;

const FRAME_VERSION: u32 = 31;
const SECTION_HEADER_BYTES: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Section {
    tag: [u8; 4],
    version: u16,
    payload: Vec<u8>,
}

fn sections(bytes: &[u8]) -> Vec<Section> {
    assert_eq!(&bytes[..4], b"DGSN");
    assert_eq!(
        u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        FRAME_VERSION
    );
    let mut cursor = 12;
    let mut result = Vec::new();
    while cursor < bytes.len() {
        let tag = bytes[cursor..cursor + 4].try_into().unwrap();
        let version = u16::from_le_bytes(bytes[cursor + 4..cursor + 6].try_into().unwrap());
        let length =
            u32::from_le_bytes(bytes[cursor + 6..cursor + 10].try_into().unwrap()) as usize;
        cursor += SECTION_HEADER_BYTES;
        result.push(Section {
            tag,
            version,
            payload: bytes[cursor..cursor + length].to_vec(),
        });
        cursor += length;
    }
    result
}

fn section(tag: [u8; 4], version: u16, payload: &[u8]) -> Vec<u8> {
    [
        tag.as_slice(),
        &version.to_le_bytes(),
        &u32::try_from(payload.len()).unwrap().to_le_bytes(),
        payload,
    ]
    .concat()
}

fn frame(sections: &[Vec<u8>]) -> Vec<u8> {
    let body = sections.concat();
    [
        &b"DGSN"[..],
        &FRAME_VERSION.to_le_bytes(),
        &u32::try_from(body.len()).unwrap().to_le_bytes(),
        &body,
    ]
    .concat()
}

fn snapshot_with_renderer_mask(mask: u32) -> GraphicsSnapshot {
    let mut world = world();
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let renderer = MeshRenderer {
        rendering_layer_mask: mask,
        ..MeshRenderer::default()
    };
    renderer_with(&mut world, (0, true), (1 << 41) + 1, renderer);
    renderer_with(
        &mut world,
        (4, true),
        (1 << 41) + 2,
        MeshRenderer::default(),
    );
    let target = render_texture(&mut world, [8, 8]);
    world
        .record_offscreen(OffscreenWork::CameraRender { camera, target })
        .unwrap();
    snapshot(&mut world)
}

fn renderer_masks(snapshot: &GraphicsSnapshot) -> BTreeMap<u64, (u32, u32)> {
    snapshot
        .renderers
        .iter()
        .map(|renderer| {
            let RendererMesh::Asset(mesh) = renderer.mesh else {
                panic!("expected an asset")
            };
            (mesh, (renderer.layer, renderer.rendering_layer_mask))
        })
        .collect()
}

fn slot(texture: TextureRef) -> TextureSlot {
    TextureSlot {
        texture,
        scale: [2.0, 0.5],
        offset: [-1.25, 3.5e-9],
    }
}

/// Every kind of property value, with floats whose bit patterns a lossy encoding would change.
fn every_property(texture: TextureRef) -> [PropertyValue; 5] {
    let matrix = std::array::from_fn(|index| 0.1 * f32::from(u8::try_from(index).unwrap()) - 0.3);
    [
        PropertyValue::Float("_Float".into(), f32::MIN_POSITIVE),
        PropertyValue::Int("_Int".into(), -7),
        PropertyValue::Vector("_Vector".into(), [1.0 / 3.0, -0.0, 1.0e-30, 3.0e30]),
        PropertyValue::Matrix("_Matrix".into(), matrix),
        PropertyValue::Texture("_Texture".into(), slot(texture)),
    ]
}

fn edit_all(world: &mut World, id: MaterialId, values: [PropertyValue; 5]) {
    for value in values {
        world
            .edit_material(id, MaterialEdit::Property(value))
            .unwrap();
    }
}

/// A world whose frame holds a camera render, a blit with pass -1, a copy and a dispatch, the
/// materials with all five property kinds, a property block, a render texture sampler, global
/// state and renderers, and the snapshot taken from it.
fn full_snapshot() -> GraphicsSnapshot {
    let mut world = world();
    let target = render_texture(&mut world, [16, 8]);
    let other = render_texture(&mut world, [4, 4]);
    let settings = Camera {
        projection: Projection::Perspective,
        clear: CameraClear::DepthOnly,
        background: [0.1, 0.2, 0.3, 0.4],
        depth: -3,
        culling_mask: 0b1_0001,
        viewport: [0.25, 0.0, 0.5, 1.0],
        target_texture: Some(target),
        projection_matrix: Some([0.5; 16]),
        world_to_camera: Some([0.25; 16]),
        ..Camera::default()
    };
    let rotation = Quat::from_rotation_y(0.7);
    let camera = camera(&mut world, settings, Vec3::new(1.0, 2.0, 3.0), rotation);
    let blit_shader = shader(&mut world, "Blit");
    let blit = material(&mut world, blit_shader);
    edit_blit_material(&mut world, blit, other);
    for value in every_property(TextureRef::Asset((1 << 40) + 5)) {
        world.set_global_property(value).unwrap();
    }
    world.set_global_keyword("GLOBAL_ON", true).unwrap();
    add_renderers(&mut world, blit);
    record_work(&mut world, camera, target, blit, other);
    snapshot(&mut world)
}

fn edit_blit_material(world: &mut World, blit: MaterialId, other: RenderTextureId) {
    edit_all(world, blit, every_property(TextureRef::Render(other)));
    let edits = [
        MaterialEdit::Keyword {
            name: "FAST".into(),
            enabled: true,
        },
        MaterialEdit::Pass {
            name: "Shadow".into(),
            enabled: false,
        },
        MaterialEdit::RenderQueue(3000),
    ];
    for edit in edits {
        world.edit_material(blit, edit).unwrap();
    }
}

/// A renderer with a property block, a queue and an empty slot, and one on another layer.
fn add_renderers(world: &mut World, blit: MaterialId) {
    let mut properties = worldrunner_world_simulation::graphics::ShaderProperties::default();
    for value in every_property(TextureRef::None) {
        properties.set(value).unwrap();
    }
    let mut slot_block = worldrunner_world_simulation::graphics::ShaderProperties::default();
    slot_block
        .set(PropertyValue::Texture(
            "_MainTex".into(),
            slot(TextureRef::Asset((1 << 40) + 11)),
        ))
        .unwrap();
    slot_block
        .set(PropertyValue::Texture(
            "_Named".into(),
            slot(TextureRef::Unsent),
        ))
        .unwrap();
    let block = MeshRenderer {
        property_block: Some(properties),
        slot_blocks: BTreeMap::from([(1, slot_block)]),
        render_queue: Some(2450),
        material_count: 2,
        slot_materials: vec![Some(blit), None],
        ..MeshRenderer::default()
    };
    renderer_with(world, (0, true), (1 << 41) + 1, block);
    renderer(world, 4, (1 << 41) + 2, vec![Some(blit)]);
    let bone = renderer(world, 4, (1 << 41) + 3, vec![]);
    let mut skinned = MeshRenderer::of_kind(RendererKind::Skinned);
    skinned.skin.drawn_mesh = (1 << 41) + 4;
    skinned.skin.root = Some(SkinRoot {
        bone,
        bind_pose: std::array::from_fn(|i| f32::from(u8::try_from(i).unwrap())),
    });
    renderer_with(world, (0, true), 0, skinned);
    let mut unrooted = MeshRenderer::of_kind(RendererKind::Skinned);
    unrooted.skin.drawn_mesh = (1 << 41) + 5;
    renderer_with(world, (0, true), 0, unrooted);
}

/// A compute shader with a sized and an unsized kernel, a buffer bound to the first and every
/// kind of value set on it.
fn readback_shader(world: &mut World, other: RenderTextureId) -> ComputeShaderId {
    let compute = world
        .create_compute_shader(WorldComputeShader {
            name: "Readback".into(),
            source: ShaderSource {
                file: "resources.assets".into(),
                path_id: -8167,
            },
            kernels: vec![
                ComputeKernel {
                    name: "Sized".into(),
                    thread_group_size: Some([8, 4, 2]),
                },
                ComputeKernel {
                    name: "Unsized".into(),
                    thread_group_size: None,
                },
            ],
            generation: 0,
        })
        .unwrap();
    let buffer = world.create_compute_buffer(2, 8, 5).unwrap();
    world
        .set_compute_buffer_data(buffer, 3, &[0xDE, 0xAD, 0xBE, 0xEF])
        .unwrap();
    world
        .bind_compute_buffer(compute, 0, "_Output".into(), buffer)
        .unwrap();
    for value in every_property(TextureRef::Render(other)) {
        world.set_compute_property(compute, Some(0), value).unwrap();
    }
    compute
}

fn record_work(
    world: &mut World,
    camera: worldrunner_world_simulation::ComponentHandle,
    target: RenderTextureId,
    blit: MaterialId,
    other: RenderTextureId,
) {
    let compute = readback_shader(world, other);
    let records = [
        OffscreenWork::CameraRender { camera, target },
        OffscreenWork::Blit {
            source: TextureRef::Asset((1 << 40) + 9),
            target: TargetRef::Render(target),
            material: Some(blit),
            pass: -1,
        },
        OffscreenWork::Blit {
            source: TextureRef::None,
            target: TargetRef::Render(other),
            material: None,
            pass: 2,
        },
        OffscreenWork::CopyTexture {
            source: TextureRef::Render(other),
            source_element: 0,
            source_mip: 0,
            target: TargetRef::Render(target),
            target_element: 0,
            target_mip: 0,
        },
    ];
    for record in records {
        world.record_offscreen(record).unwrap();
    }
    world.dispatch_compute(compute, 0, [64, 32, 1]).unwrap();
}

#[test]
fn a_snapshot_with_every_variant_and_field_round_trips_exactly() {
    let snapshot = full_snapshot();
    // Five records, and the direct writes of every property kind and one keyword ordered ahead of them.
    let direct_writes = every_property(TextureRef::None).len() + 1;
    assert_eq!(snapshot.work.len(), 5 + direct_writes);
    assert!(snapshot.global.is_some() && !snapshot.cameras.is_empty());
    assert!(!snapshot.renderers.is_empty() && !snapshot.compute_buffers.is_empty());
    let bytes = encode(&snapshot).unwrap();
    assert_eq!(decode(&bytes).unwrap(), snapshot);
}

#[test]
fn a_renderer_view_keeps_the_block_of_each_slot_apart_from_the_all_slot_block() {
    let snapshot = full_snapshot();
    let decoded = decode(&encode(&snapshot).unwrap()).unwrap();
    let blocked = &decoded.renderers[0];
    assert_eq!(blocked.slot_blocks.keys().copied().collect::<Vec<_>>(), [1]);
    let slot_texture = blocked.slot_blocks[&1].texture("_MainTex").unwrap();
    assert_eq!(slot_texture.texture, TextureRef::Asset((1 << 40) + 11));
    let unsent = blocked.slot_blocks[&1].texture("_Named").unwrap();
    assert_eq!(unsent.texture, TextureRef::Unsent);
    assert!(
        blocked
            .property_block
            .as_ref()
            .unwrap()
            .texture("_MainTex")
            .is_none()
    );
    assert!(decoded.renderers[1].slot_blocks.is_empty());
}

#[test]
fn the_count_of_skinned_renderers_left_out_round_trips() {
    let full = full_snapshot();
    assert_eq!(full.skinned_not_drawn, 1);
    let decoded = decode(&encode(&full).unwrap()).unwrap();
    assert_eq!(decoded.skinned_not_drawn, 1);
    assert_eq!(
        decoded.renderers.len(),
        4,
        "the rooted skinned renderer is listed"
    );
}

#[test]
fn floats_keep_their_bits_including_negative_zero_and_nan_payloads() {
    let mut snapshot = full_snapshot();
    let global = snapshot.global.as_mut().unwrap();
    // The state the frame replays from holds only what an earlier frame left, and the setters
    // refuse the values this test needs, so it puts them in the copy itself.
    global
        .properties
        .floats
        .push(("_Bits".into(), f32::from_bits(0x7FC0_1234)));
    global.properties.vectors.push((
        "_Edge".into(),
        [-0.0, f32::INFINITY, f32::NEG_INFINITY, f32::from_bits(1)],
    ));
    let view = snapshot.cameras.values_mut().next().unwrap();
    view.settings.background = [f64::from_bits(0x7FF8_0000_0000_0042), -0.0, 1.0e-300, 0.0];
    let back = decode(&encode(&snapshot).unwrap()).unwrap();
    let global = back.global.as_ref().unwrap();
    assert_eq!(
        global.properties.float("_Bits").unwrap().to_bits(),
        0x7FC0_1234
    );
    let vector = global.properties.vector("_Edge").unwrap();
    assert_eq!(
        vector.map(f32::to_bits),
        [
            (-0.0_f32).to_bits(),
            f32::INFINITY.to_bits(),
            f32::NEG_INFINITY.to_bits(),
            1
        ]
    );
    let background = back.cameras.values().next().unwrap().settings.background;
    assert_eq!(
        background.map(f64::to_bits),
        [
            0x7FF8_0000_0000_0042,
            (-0.0_f64).to_bits(),
            1.0e-300_f64.to_bits(),
            0
        ]
    );
}

#[test]
fn an_empty_snapshot_round_trips() {
    let empty = GraphicsSnapshot::default();
    let bytes = encode(&empty).unwrap();
    assert_eq!(&bytes[..8], b"DGSN\x1f\0\0\0");
    assert_eq!(decode(&bytes).unwrap(), empty);
}

#[test]
fn a_render_texture_sampler_round_trips() {
    let mut snapshot = full_snapshot();
    let sampler = WorldSampler {
        wrap_u: 1,
        wrap_v: 2,
        wrap_w: 3,
        filter: 2,
        aniso_level: 9,
        mip_bias: -0.75,
    };
    snapshot
        .render_textures
        .values_mut()
        .next()
        .unwrap()
        .sampler = sampler;
    let back = decode(&encode(&snapshot).unwrap()).unwrap();
    assert_eq!(
        back.render_textures.values().next().unwrap().sampler,
        sampler
    );
}

#[test]
fn input_cut_short_at_any_byte_is_refused_as_truncated() {
    let bytes = encode(&full_snapshot()).unwrap();
    for length in 0..bytes.len() {
        assert_eq!(
            decode(&bytes[..length]),
            Err(WireError::Truncated),
            "cut at {length}"
        );
    }
}

#[test]
fn bytes_after_the_snapshot_are_refused() {
    let mut bytes = encode(&full_snapshot()).unwrap();
    bytes.push(0);
    assert_eq!(decode(&bytes), Err(WireError::TrailingBytes));
}

#[test]
fn another_marker_or_version_is_refused_by_name() {
    let bytes = encode(&GraphicsSnapshot::default()).unwrap();
    let mut marker = bytes.clone();
    marker[0] = b'X';
    assert_eq!(decode(&marker), Err(WireError::BadMarker));
    for version in [0, 28, 29, 30, FRAME_VERSION + 1, u32::MAX] {
        let mut other = bytes.clone();
        other[4..8].copy_from_slice(&version.to_le_bytes());
        assert_eq!(decode(&other), Err(WireError::UnknownVersion(version)));
    }
}

#[test]
fn a_body_length_over_the_cap_is_refused_before_anything_is_read() {
    let mut bytes = encode(&GraphicsSnapshot::default()).unwrap();
    bytes[8..12].copy_from_slice(&(MAX_SNAPSHOT_BYTES + 1).to_le_bytes());
    assert_eq!(decode(&bytes), Err(WireError::TooLong));
    bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode(&bytes), Err(WireError::TooLong));
}

#[test]
fn a_body_length_that_disagrees_with_the_input_is_refused() {
    let bytes = encode(&GraphicsSnapshot::default()).unwrap();
    let body = u32::try_from(bytes.len() - 12).unwrap();
    let mut longer = bytes.clone();
    longer[8..12].copy_from_slice(&(body + 1).to_le_bytes());
    assert_eq!(decode(&longer), Err(WireError::Truncated));
    let mut shorter = bytes;
    shorter[8..12].copy_from_slice(&(body - 1).to_le_bytes());
    assert_eq!(decode(&shorter), Err(WireError::TrailingBytes));
}

#[test]
fn a_body_longer_than_the_snapshot_it_holds_is_refused() {
    let mut bytes = encode(&GraphicsSnapshot::default()).unwrap();
    bytes.push(0);
    let body = u32::try_from(bytes.len() - 12).unwrap();
    bytes[8..12].copy_from_slice(&body.to_le_bytes());
    assert_eq!(decode(&bytes), Err(WireError::Truncated));
    assert_eq!(
        decode(&with_section(*b"WORK", &[0; 5])),
        Err(WireError::TrailingBytes)
    );
}

fn with_section(tag: [u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut parts = sections(&encode(&GraphicsSnapshot::default()).unwrap());
    if let Some(existing) = parts.iter_mut().find(|part| part.tag == tag) {
        existing.payload = payload.to_vec();
    } else {
        parts.push(Section {
            tag,
            version: 1,
            payload: payload.to_vec(),
        });
    }
    frame(
        &parts
            .iter()
            .map(|part| section(part.tag, part.version, &part.payload))
            .collect::<Vec<_>>(),
    )
}

#[test]
fn a_count_over_the_cap_or_longer_than_the_input_is_refused() {
    let huge = u32::MAX.to_le_bytes();
    assert_eq!(
        decode(&with_section(*b"WORK", &huge)),
        Err(WireError::TooLong)
    );
    let beyond_input = 1_000_u32.to_le_bytes();
    assert_eq!(
        decode(&with_section(*b"WORK", &beyond_input)),
        Err(WireError::Truncated)
    );
}

#[test]
fn an_unknown_work_kind_is_refused_by_name() {
    let mut tail = 1_u32.to_le_bytes().to_vec();
    tail.push(200);
    assert_eq!(
        decode(&with_section(*b"WORK", &tail)),
        Err(WireError::UnknownTag(200))
    );
}

#[test]
fn text_that_is_not_utf8_is_refused() {
    let mut snapshot = full_snapshot();
    snapshot.shaders.values_mut().next().unwrap().name = "AB".into();
    let mut bytes = encode(&snapshot).unwrap();
    let at = bytes.windows(2).position(|pair| pair == b"AB").unwrap();
    bytes[at] = 0xFF;
    assert_eq!(decode(&bytes), Err(WireError::BadText));
}

#[test]
fn renderer_mask_changes_the_decoded_snapshot_independently_of_fixture_noise() {
    let baseline = snapshot_with_renderer_mask(1);
    let same_input = snapshot_with_renderer_mask(1);
    let changed_mask = snapshot_with_renderer_mask(0x8000_0004);

    let decoded_baseline = decode(&encode(&baseline).unwrap()).unwrap();
    let decoded_same = decode(&encode(&same_input).unwrap()).unwrap();
    let decoded_changed = decode(&encode(&changed_mask).unwrap()).unwrap();
    let expected = BTreeMap::from([((1 << 41) + 1, (0, 1)), ((1 << 41) + 2, (4, 1))]);
    assert_eq!(
        renderer_masks(&baseline),
        expected,
        "projection keeps authored and default masks"
    );
    assert_eq!(
        renderer_masks(&same_input),
        expected,
        "equal inputs project equally"
    );
    assert_eq!(
        renderer_masks(&changed_mask),
        BTreeMap::from([((1 << 41) + 1, (0, 0x8000_0004)), ((1 << 41) + 2, (4, 1)),]),
        "projection keeps the changed mask and the separate default renderer"
    );
    assert_eq!(
        renderer_masks(&decoded_baseline),
        expected,
        "wire round trip keeps both masks"
    );
    assert_eq!(
        renderer_masks(&decoded_same),
        expected,
        "equal-input control survives the wire"
    );
    assert_eq!(
        renderer_masks(&decoded_changed),
        BTreeMap::from([((1 << 41) + 1, (0, 0x8000_0004)), ((1 << 41) + 2, (4, 1)),]),
        "wire round trip keeps the changed mask"
    );
    assert_ne!(decoded_baseline.renderers, decoded_changed.renderers);

    let mut version_22 = encode(&baseline).unwrap();
    version_22[4..8].copy_from_slice(&22_u32.to_le_bytes());
    assert_eq!(decode(&version_22), Err(WireError::UnknownVersion(22)));
}

#[test]
fn a_map_that_holds_a_key_twice_is_refused() {
    // Two shaders (a key, name and no source) with the same key.
    let mut shaders = 2_u32.to_le_bytes().to_vec();
    for name in ["A", "B"] {
        shaders.extend_from_slice(&(1_u64 << 32 | 1).to_le_bytes());
        shaders.extend_from_slice(&1_u32.to_le_bytes());
        shaders.extend_from_slice(name.as_bytes());
        shaders.push(0);
    }
    assert_eq!(
        decode(&with_section(*b"SHDR", &shaders)),
        Err(WireError::DuplicateKey)
    );
}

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
    for version in [1, 3] {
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
                supported: 2
            }),
            "a required section has its own version"
        );
    }
    let duplicate = frame(&[
        section(*b"WORK", 2, &[0, 0, 0, 0]),
        section(*b"WORK", 2, &[0, 0, 0, 0]),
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
    invalid.renderer_sets[0] = vec![u32::MAX];
    assert_eq!(
        decode(&encode(&invalid).unwrap()),
        Err(WireError::RendererOutOfRange(u32::MAX))
    );
    let mut invalid = snapshot;
    let work = *invalid.record_sets.keys().next().unwrap();
    invalid.record_sets.insert(work, u32::MAX);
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
    snapshot.renderers[0].mesh = generated_geometry(&snapshot, GeneratedColour::Linear);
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
    snapshot.renderers[0].mesh = generated_geometry(&snapshot, GeneratedColour::CanvasGamma);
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
    snapshot.work.extend([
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
    snapshot.work.push(OffscreenWork::DrawMeshBatch {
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
