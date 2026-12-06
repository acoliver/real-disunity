use serde_json::{Value, json};

use super::*;

pub(super) fn edit_glb(bytes: &[u8], edit: impl FnOnce(&mut Value, &mut Vec<u8>)) -> Vec<u8> {
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let mut json: Value = serde_json::from_slice(&bytes[20..20 + json_len]).unwrap();
    let mut bin = bytes[28 + json_len..].to_vec();
    edit(&mut json, &mut bin);
    glb(json.to_string().as_bytes(), &bin)
}

fn assert_invalid(bytes: &[u8], message: &str) {
    let error = load_glb(bytes, GltfOptions::default()).unwrap_err();
    assert!(
        matches!(error, GltfError::Invalid(ref reason) if reason.contains(message)),
        "{error}"
    );
}

#[test]
fn rejects_short_declared_glb_length() {
    let mut bytes = triangle_glb();
    bytes[8..12].copy_from_slice(&11_u32.to_le_bytes());
    assert_invalid(&bytes, "GLB length");
}

#[test]
fn rejects_too_long_and_misaligned_chunk_lengths() {
    for length in [u32::MAX - 3, 7] {
        let mut bytes = triangle_glb();
        bytes[12..16].copy_from_slice(&length.to_le_bytes());
        assert_invalid(&bytes, "chunk length");
    }
}

#[test]
fn rejects_primitive_accessor_references_before_upstream_validation() {
    for field in ["POSITION", "NORMAL", "indices"] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| {
            let primitive = &mut doc["meshes"][0]["primitives"][0];
            if field == "indices" {
                primitive[field] = json!(99);
            } else {
                primitive["attributes"][field] = json!(99);
            }
        });
        assert_invalid(&bytes, "accessor reference");
    }
}

#[test]
fn rejects_image_view_without_mime() {
    let bytes = edit_glb(&triangle_glb(), |doc, _| {
        doc["images"] = json!([{"bufferView":0}]);
    });
    assert_invalid(&bytes, "MIME type");
}

#[test]
fn rejects_image_with_no_source_or_two_sources() {
    for image in [
        json!({}),
        json!({"bufferView":0,"uri":"a.png","mimeType":"image/png"}),
    ] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| doc["images"] = json!([image]));
        assert_invalid(&bytes, "image source");
    }
}

fn textured_quad(mime: &str, image: &[u8]) -> Vec<u8> {
    quad(
        5123,
        json!({"images":[{"mimeType":mime,"bufferView":6}],
        "textures":[{"source":0}],"materials":[{"normalTexture":{"index":0}}]}),
        image,
    )
}

const MUTATIONS: usize = 2_000;
const JPEG: &[u8] = include_bytes!("../test-gray.jpg");

fn fixtures() -> [(Vec<u8>, usize); 3] {
    let png = png_fixture();
    [
        (triangle_glb(), 0),
        (textured_quad("image/png", &png), png.len()),
        (textured_quad("image/jpeg", JPEG), JPEG.len()),
    ]
}

fn mutate(source: &[u8], range: std::ops::Range<usize>, truncate: bool) {
    assert!(load_glb(source, GltfOptions::default()).is_ok());
    let mut state = 0x45f1_57cc_u32;
    for i in 0..MUTATIONS {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let index = range.start + (state >> 8) as usize % range.len();
        let mut bytes = source.to_vec();
        if truncate && i % 2 == 0 {
            bytes.truncate(index);
        } else {
            bytes[index] ^= 1 << (state & 7);
        }
        assert!(
            std::panic::catch_unwind(|| load_glb(&bytes, GltfOptions::default())).is_ok(),
            "mutation {i} at byte {index} panicked"
        );
    }
}

fn json_end(source: &[u8]) -> usize {
    20 + u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize
}

#[test]
fn whole_glb_mutations_do_not_panic() {
    for (source, _) in fixtures() {
        mutate(&source, 0..source.len(), true);
    }
}

#[test]
fn json_chunk_mutations_do_not_panic() {
    for (source, _) in fixtures() {
        mutate(&source, 20..json_end(&source), false);
    }
}

#[test]
fn embedded_image_mutations_do_not_panic() {
    for (source, len) in fixtures().into_iter().skip(1) {
        let start = json_end(&source) + 8 + 156;
        mutate(&source, start..start + len, false);
    }
}

#[test]
fn rejects_oversized_json_indices_before_they_alias_valid_records() {
    let png = png_fixture();
    let bytes = textured_quad("image/png", &png);
    let paths = [
        "/scene",
        "/nodes/0/mesh",
        "/nodes/1/children/0",
        "/scenes/0/nodes/0",
        "/meshes/0/primitives/0/attributes/POSITION",
        "/meshes/0/primitives/0/indices",
        "/meshes/0/primitives/0/material",
        "/accessors/0/bufferView",
        "/bufferViews/0/buffer",
        "/materials/0/normalTexture/index",
        "/textures/0/source",
        "/images/0/bufferView",
    ];
    for path in paths {
        let edited = edit_glb(&bytes, |doc, _| {
            let index = doc.pointer_mut(path).unwrap();
            *index = json!((1_u64 << 32) + index.as_u64().unwrap());
        });
        assert_invalid(&edited, "reference");
    }
}

#[test]
fn rejects_non_affine_node_matrices_in_either_space() {
    for bad in [json!(0.125), json!(1e39)] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| {
            doc["nodes"][0]["matrix"] = json!([1, 0, 0, bad, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
        });
        for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
            let error = load_glb(
                &bytes,
                GltfOptions {
                    space,
                    ..GltfOptions::default()
                },
            )
            .unwrap_err();
            assert!(
                matches!(error, GltfError::Invalid(s) if s.contains("node 0") && s.contains("affine"))
            );
        }
    }
}

#[test]
fn png_requires_complete_iend_and_disallows_animation() {
    let png = png_fixture();
    let truncated = textured_quad("image/png", &png[..png.len() - 1]);
    assert!(matches!(
        load_glb(&truncated, GltfOptions::default()),
        Err(GltfError::Image { index: 0, .. })
    ));
    let mut animated = Vec::new();
    let mut encoder = png::Encoder::new(&mut animated, 2, 2);
    encoder.set_animated(2, 0).unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[0; 4]).unwrap();
    writer.write_image_data(&[255; 4]).unwrap();
    writer.finish().unwrap();
    let bytes = textured_quad("image/png", &animated);
    assert!(
        matches!(load_glb(&bytes, GltfOptions::default()), Err(GltfError::Image {index: 0, reason}) if reason.contains("animated"))
    );
}

#[test]
fn unsupported_jpeg_frames_return_image_errors_before_decode() {
    let sof = JPEG
        .windows(2)
        .position(|pair| pair == [0xff, 0xc0])
        .unwrap();
    for (offset, value) in [(1, 0xc3), (1, 0xc9), (4, 12), (9, 4)] {
        let mut jpeg = JPEG.to_vec();
        jpeg[sof + offset] = value;
        let bytes = textured_quad("image/jpeg", &jpeg);
        assert!(
            matches!(load_glb(&bytes, GltfOptions::default()), Err(GltfError::Image {index: 0, reason}) if reason.contains("8-bit DCT"))
        );
    }
}

#[test]
fn missing_texture_source_is_rejected_even_when_unused() {
    let bytes = edit_glb(&triangle_glb(), |doc, _| doc["textures"] = json!([{}]));
    assert_invalid(&bytes, "texture source");
}

#[test]
fn limits_total_input_vertices_indices_and_mip_bytes() {
    let png = png_fixture();
    let bytes = quad(
        5123,
        json!({"images":[{"mimeType":"image/png","bufferView":6}],
        "textures":[{"source":0}],"materials":[{"normalTexture":{"index":0},
        "pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}]}),
        &png,
    );
    let bytes = edit_glb(&bytes, |doc, _| {
        let first = doc["meshes"][0].clone();
        doc["meshes"].as_array_mut().unwrap().push(first);
    });
    let exact = GltfLimits {
        max_input_bytes: bytes.len(),
        max_texture_bytes: 40,
        max_vertices: 8,
        max_indices: 12,
        ..GltfLimits::default()
    };
    let load = |limits| {
        load_glb(
            &bytes,
            GltfOptions {
                limits,
                ..GltfOptions::default()
            },
        )
    };
    assert!(load(exact).is_ok());
    for (limits, label, max) in [
        (
            GltfLimits {
                max_input_bytes: bytes.len() - 1,
                ..exact
            },
            "input bytes",
            bytes.len() - 1,
        ),
        (
            GltfLimits {
                max_texture_bytes: 39,
                ..exact
            },
            "decoded texture bytes",
            39,
        ),
        (
            GltfLimits {
                max_vertices: 7,
                ..exact
            },
            "vertices",
            7,
        ),
        (
            GltfLimits {
                max_indices: 11,
                ..exact
            },
            "indices",
            11,
        ),
    ] {
        let error = load(limits).unwrap_err();
        assert!(
            matches!(error, GltfError::Limit { resource, limit } if resource == label && limit == max),
            "{error}"
        );
    }
}

fn interleaved(stride: u32, size: u32) -> Vec<u8> {
    edit_glb(&triangle_glb(), |doc, bin| {
        let mut data = Vec::new();
        for position in bin.chunks_exact(12) {
            data.extend_from_slice(position);
            data.extend([0_f32, 0.0, 1.0].into_iter().flat_map(f32::to_le_bytes));
        }
        *bin = data;
        doc["buffers"][0]["byteLength"] = json!(72);
        doc["bufferViews"][0]["byteLength"] = json!(size);
        doc["bufferViews"][0]["byteStride"] = json!(stride);
        doc["accessors"]
            .as_array_mut()
            .unwrap()
            .push(json!({"bufferView":0,"byteOffset":12,
            "componentType":5126,"count":3,"type":"VEC3"}));
        doc["meshes"][0]["primitives"][0]["attributes"]["NORMAL"] = json!(1);
    })
}

#[test]
fn interleaved_accessors_allow_valid_stride_and_reject_bad_layouts() {
    let asset = load_glb(&interleaved(24, 72), GltfOptions::default()).unwrap();
    let lod = &asset.meshes()[0].primitives[0].mesh.lods()[0];
    assert_eq!(lod.vertices()[1].position_millimeters, [1000, 0, 0]);
    assert_eq!(lod.vertices()[1].normal_micro, [0, 0, 1_000_000]);
    assert_invalid(&interleaved(22, 72), "stride");
    assert_invalid(&interleaved(24, 71), "exceeds");
    let misaligned = edit_glb(&interleaved(24, 72), |doc, _| {
        doc["accessors"][1]["byteOffset"] = json!(10);
    });
    assert_invalid(&misaligned, "alignment");
    let strided_indices = edit_glb(&quad(5123, json!({}), &[]), |doc, bin| {
        bin.resize(168, 0);
        doc["buffers"][0]["byteLength"] = json!(168);
        doc["bufferViews"][5]["byteLength"] = json!(24);
        doc["bufferViews"][5]["byteStride"] = json!(4);
    });
    assert_invalid(&strided_indices, "tightly packed");
}

#[test]
fn reserved_all_ones_indices_are_rejected_even_when_in_bounds() {
    for (ty, count, width) in [(5121, 256, 1), (5123, 65_536, 2)] {
        let bytes = edit_glb(&triangle_glb(), |doc, bin| {
            let offset = count * 12;
            bin.resize(offset, 0);
            bin.extend([255].repeat(width));
            bin.extend([0].repeat(width * 2));
            doc["buffers"][0]["byteLength"] = json!(bin.len());
            doc["bufferViews"][0]["byteLength"] = json!(offset);
            doc["bufferViews"]
                .as_array_mut()
                .unwrap()
                .push(json!({"buffer":0,"byteOffset":offset,"byteLength":width * 3}));
            doc["accessors"][0]["count"] = json!(count);
            doc["accessors"]
                .as_array_mut()
                .unwrap()
                .push(json!({"bufferView":1,"componentType":ty,"count":3,"type":"SCALAR"}));
            doc["meshes"][0]["primitives"][0]["indices"] = json!(1);
        });
        assert_invalid(&bytes, "reserved index");
    }
}

#[test]
fn extension_color_textures_are_srgb_and_scalar_textures_are_linear() {
    use crate::{SceneTexture, TextureColorSpace};
    let bytes = quad(
        5123,
        json!({"images":[{"mimeType":"image/png","bufferView":6}],
        "textures":[{"source":0}],"materials":[{"extensions":{
        "KHR_materials_specular":{"specularColorTexture":{"index":0},"specularTexture":{"index":0}},
        "KHR_materials_sheen":{"sheenColorTexture":{"index":0},"sheenRoughnessTexture":{"index":0}}}}]}),
        &png_fixture(),
    );
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let ext = &asset.materials()[0].extensions;
    let spec = ext.specular.as_ref().unwrap();
    let sheen = ext.sheen.as_ref().unwrap();
    for (binding, expected) in [
        (spec.color_texture, TextureColorSpace::Srgb),
        (sheen.color_texture, TextureColorSpace::Srgb),
        (spec.texture, TextureColorSpace::Linear),
        (sheen.roughness_texture, TextureColorSpace::Linear),
    ] {
        let texture = &asset.textures()[binding.unwrap().texture.raw() as usize];
        assert!(
            matches!(texture, SceneTexture::Texels { color_space, .. } if *color_space == expected)
        );
    }
}

#[test]
fn odd_width_mip_preserves_texel_area() {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, 5, 1);
    encoder.set_color(png::ColorType::Grayscale);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&[255, 255, 0, 0, 0])
        .unwrap();
    let bytes = quad(
        5123,
        json!({"images":[{"mimeType":"image/png","bufferView":6}],
        "textures":[{"source":0}],"materials":[{"occlusionTexture":{"index":0}}]}),
        &png,
    );
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let handle = asset.materials()[0].occlusion.unwrap().texture;
    let crate::SceneTexture::Texels { mips, bytes, .. } = &asset.textures()[handle.raw() as usize]
    else {
        panic!("expected decoded texels");
    };
    assert_eq!(*mips, 3);
    assert_eq!(&bytes[28..], [102, 102, 102, 255]);
}

#[test]
fn png_and_jpeg_scratch_limits_apply_before_pixel_decode() {
    let progressive = include_bytes!("../test-progressive.jpg");
    for (mime, bytes) in [
        ("image/png", png_fixture().as_slice()),
        ("image/jpeg", JPEG),
        ("image/jpeg", progressive),
    ] {
        let fixture = textured_quad(mime, bytes);
        assert!(load_glb(&fixture, GltfOptions::default()).is_ok());
        assert!(matches!(
            load_glb(
                &fixture,
                GltfOptions {
                    limits: GltfLimits {
                        max_image_scratch_bytes: 1,
                        ..GltfLimits::default()
                    },
                    ..GltfOptions::default()
                }
            ),
            Err(GltfError::Limit {
                resource: "image scratch bytes",
                limit: 1
            })
        ));
    }
}

#[test]
fn progressive_jpeg_budget_accounts_for_resident_coefficient_planes() {
    let options = GltfOptions {
        limits: GltfLimits {
            max_image_scratch_bytes: 133_500,
            ..GltfLimits::default()
        },
        ..GltfOptions::default()
    };
    let progressive = include_bytes!("../test-progressive.jpg");
    let fixture = textured_quad("image/jpeg", progressive);
    assert!(matches!(
        load_glb(&fixture, options),
        Err(GltfError::Limit {
            resource: "image scratch bytes",
            ..
        })
    ));
    assert!(load_glb(&textured_quad("image/jpeg", JPEG), options).is_ok());
}

#[test]
fn json_bytes_and_record_limits_precede_typed_document_validation() {
    let fixture = textured_quad("image/jpeg", JPEG);
    let limits = GltfLimits::default();
    for (resource, limits) in [
        (
            "JSON bytes",
            GltfLimits {
                max_json_bytes: 1,
                ..limits
            },
        ),
        (
            "nodes",
            GltfLimits {
                max_nodes: 1,
                ..limits
            },
        ),
        (
            "meshes",
            GltfLimits {
                max_meshes: 0,
                ..limits
            },
        ),
        (
            "primitives",
            GltfLimits {
                max_primitives: 0,
                ..limits
            },
        ),
        (
            "accessors",
            GltfLimits {
                max_accessors: 0,
                ..limits
            },
        ),
        (
            "materials",
            GltfLimits {
                max_materials: 0,
                ..limits
            },
        ),
        (
            "images",
            GltfLimits {
                max_images: 0,
                ..limits
            },
        ),
        (
            "textures",
            GltfLimits {
                max_textures: 0,
                ..limits
            },
        ),
    ] {
        assert!(
            matches!(load_glb(&fixture, GltfOptions {limits, ..GltfOptions::default()}),
            Err(GltfError::Limit {resource: actual, ..}) if actual == resource)
        );
    }
}

#[test]
fn position_bounds_are_checked_and_only_one_validation_error_is_reported() {
    let malformed_bounds = edit_glb(&triangle_glb(), |doc, _| {
        doc["accessors"][0]["min"] = json!([0, 0]);
    });
    assert_invalid(&malformed_bounds, "POSITION accessor 0");
    let invalid_records = edit_glb(&triangle_glb(), |doc, _| {
        doc["materials"] = json!([{"alphaMode":"UNKNOWN"}, {"alphaMode":"ALSO_UNKNOWN"}]);
    });
    assert!(matches!(load_glb(&invalid_records, GltfOptions::default()),
        Err(GltfError::Parse(gltf::Error::Validation(errors))) if errors.len() == 1));
}

#[test]
fn structured_json_mutations_are_rejected() {
    let original = textured_quad("image/png", &png_fixture());
    for path in [
        "",
        "/asset",
        "/meshes/0",
        "/meshes/0/primitives/0",
        "/meshes/0/primitives/0/attributes",
        "/materials/0/normalTexture",
        "/materials/0/normalTexture/extensions",
    ] {
        let bytes = edit_glb(&original, |doc, _| {
            if path.ends_with("/extensions") {
                doc["materials"][0]["normalTexture"]["extensions"] = json!([]);
            } else {
                *doc.pointer_mut(path).unwrap() = json!([]);
            }
        });
        assert_invalid(&bytes, "object");
    }
    let fixture = edit_glb(&original, |doc, _| doc["samplers"] = json!([{}]));
    for (path, value) in [
        ("/meshes/0/primitives/0/mode", 4),
        ("/accessors/0/componentType", 5126),
        ("/bufferViews/0/target", 34962),
        ("/samplers/0/magFilter", 9729),
        ("/samplers/0/minFilter", 9987),
        ("/samplers/0/wrapS", 10497),
        ("/samplers/0/wrapT", 10497),
    ] {
        let bytes = edit_glb(&fixture, |doc, _| {
            let (parent, field) = path.rsplit_once('/').unwrap();
            doc.pointer_mut(parent).unwrap()[field] = json!((1_u64 << 32) + value);
        });
        assert_invalid(&bytes, "numeric enum");
    }
    let bytes = edit_glb(&original, |doc, _| doc["nodes"] = json!([{}, {}, {}]));
    let limits = GltfLimits {
        max_nodes: 2,
        ..GltfLimits::default()
    };
    assert!(matches!(
        load_glb(
            &bytes,
            GltfOptions {
                limits,
                ..GltfOptions::default()
            }
        ),
        Err(GltfError::Limit {
            resource: "nodes",
            limit: 2
        })
    ));
}

#[test]
fn streaming_limits_stop_before_the_rest_of_the_document() {
    for (json, resource) in [
        (r#"{"n\u006fdes":[{}, {}, {}, INVALID"#, "nodes"),
        (r#"{"extras":[[[[[[ INVALID"#, "JSON nesting depth"),
        (
            r#"{"meshes":[{"primitives":[{}, {}]},{"primitives":[{}, INVALID"#,
            "primitives",
        ),
    ] {
        let limits = GltfLimits {
            max_nodes: 2,
            max_primitives: 2,
            max_json_depth: 5,
            ..GltfLimits::default()
        };
        assert!(
            matches!(load_glb(&glb(json.as_bytes(), &[]), GltfOptions {limits, ..GltfOptions::default()}),
            Err(GltfError::Limit {resource: found, ..}) if found == resource)
        );
    }
}

#[test]
fn png_exif_does_not_count_against_pixel_scratch() {
    let mut png = png_fixture();
    let mut exif = vec![0; 2 * 1024 * 1024];
    exif[..8].copy_from_slice(b"II\x2a\0\x08\0\0\0");
    let mut encoded = Vec::new();
    let mut writer = png::Encoder::new(&mut encoded, 2, 2)
        .write_header()
        .unwrap();
    writer.write_chunk(png::chunk::eXIf, &exif).unwrap();
    writer.write_image_data(&[0; 4]).unwrap();
    writer.finish().unwrap();
    let end = 33 + 12 + exif.len();
    png.splice(33..33, encoded[33..end].iter().copied());
    let options = GltfOptions {
        limits: GltfLimits {
            max_image_scratch_bytes: 528 * 1024,
            ..GltfLimits::default()
        },
        ..GltfOptions::default()
    };
    let clean = load_glb(&textured_quad("image/png", &png_fixture()), options).unwrap();
    let with_exif = load_glb(&textured_quad("image/png", &png), options).unwrap();
    assert_eq!(with_exif.textures(), clean.textures());
}

#[test]
fn wide_single_mcu_row_jpeg_has_a_checked_scratch_boundary() {
    let jpeg = include_bytes!("../test-wide.jpg");
    // 8192x8 grayscale: output, padded samples, two live i16 rows, and a whole queued row.
    let bound = 8 * 8192 * 8 + 4 * jpeg.len() + 128 * 1024 + 128;
    let bytes = textured_quad("image/jpeg", jpeg);
    let load = |max_image_scratch_bytes| {
        load_glb(
            &bytes,
            GltfOptions {
                limits: GltfLimits {
                    max_image_scratch_bytes,
                    ..GltfLimits::default()
                },
                ..GltfOptions::default()
            },
        )
    };
    assert!(matches!(
        load(bound - 1),
        Err(GltfError::Limit {
            resource: "image scratch bytes",
            ..
        })
    ));
    assert!(load(bound + 1).is_ok());
}
