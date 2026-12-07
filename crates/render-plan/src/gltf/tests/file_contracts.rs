use serde_json::json;

use super::{hardening::edit_glb, hardening::textured_quad, *};

#[test]
fn custom_vertex_attribute_is_ignored_after_checking_its_accessor() {
    for (accessor, valid) in [(0, true), (99, false)] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| {
            doc["meshes"][0]["primitives"][0]["attributes"]["_BATCHID"] = json!(accessor);
        });
        let result = load_glb(&bytes, GltfOptions::default());
        if valid {
            let asset = result.unwrap();
            let primitive = &asset.meshes()[0].primitives[0];
            assert_eq!(primitive.mesh.lods()[0].indices(), [0, 1, 2]);
            assert!(primitive.uv0.is_none());
        } else {
            assert!(
                matches!(result, Err(GltfError::Invalid(reason)) if reason.contains("_BATCHID"))
            );
        }
    }
}

#[test]
fn unsupported_content_returns_typed_errors() {
    let cases = [
        (
            "/accessors/0",
            "sparse",
            json!({"count":1,"indices":{"bufferView":0,"componentType":5121},"values":{"bufferView":0}}),
            "sparse",
        ),
        ("", "skins", json!([{"joints":[0]}]), "skins"),
        (
            "",
            "animations",
            json!([{"channels":[],"samplers":[]}]),
            "animations",
        ),
        (
            "/meshes/0/primitives/0",
            "targets",
            json!([{"POSITION":0}]),
            "morph",
        ),
        ("/buffers/0", "uri", json!("buffer.bin"), "URI buffers"),
        ("", "images", json!([{"uri":"texture.png"}]), "URI images"),
        (
            "",
            "extensionsRequired",
            json!(["KHR_draco_mesh_compression"]),
            "KHR_draco_mesh_compression",
        ),
        (
            "",
            "extensionsRequired",
            json!(["EXT_meshopt_compression"]),
            "EXT_meshopt_compression",
        ),
        (
            "",
            "extensionsRequired",
            json!(["KHR_texture_basisu"]),
            "KHR_texture_basisu",
        ),
    ];
    for (pointer, key, value, feature) in cases {
        let bytes = edit_glb(&triangle_glb(), |doc, _| {
            if key == "extensionsRequired" {
                doc["extensionsUsed"] = value.clone();
            }
            doc.pointer_mut(pointer).unwrap()[key] = value;
        });
        assert_unsupported(load_glb(&bytes, GltfOptions::default()), feature);
    }
}

fn assert_unsupported(result: Result<GltfAsset, GltfError>, feature: &str) {
    let err = result.unwrap_err();
    assert!(
        matches!(&err, GltfError::Unsupported(reason) if reason.contains(feature)),
        "{feature}: {err}"
    );
}

#[test]
fn custom_morph_attributes_are_checked_even_when_morphing_is_unsupported() {
    for index in [0, 99] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| {
            doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":0,"_CUSTOM":index}]);
        });
        let result = load_glb(&bytes, GltfOptions::default());
        if index == 0 {
            assert_unsupported(result, "morph");
        } else {
            assert!(
                matches!(result, Err(GltfError::Invalid(reason)) if reason.contains("_CUSTOM"))
            );
        }
    }
}

#[test]
fn glb_rejects_wrong_version_duplicate_json_late_bin_and_trailing_bytes() {
    let mut version = triangle_glb();
    version[4..8].copy_from_slice(&1_u32.to_le_bytes());
    assert_unsupported(load_glb(&version, GltfOptions::default()), "GLB version");
    let source = triangle_glb();
    let json_end = 20 + u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize;
    for (kind, expected) in [
        (b"JSON", "duplicate GLB JSON"),
        (b"JUNK", "unexpected GLB JSON or BIN"),
    ] {
        let mut bytes = source.clone();
        bytes.splice(json_end..json_end, [0, 0, 0, 0].iter().chain(kind).copied());
        let size = u32::try_from(bytes.len()).unwrap();
        bytes[8..12].copy_from_slice(&size.to_le_bytes());
        assert!(
            matches!(load_glb(&bytes, GltfOptions::default()), Err(GltfError::Invalid(reason)) if reason.contains(expected))
        );
    }
    let mut trailing = source;
    trailing.push(0);
    let size = u32::try_from(trailing.len()).unwrap();
    trailing[8..12].copy_from_slice(&size.to_le_bytes());
    assert!(
        matches!(load_glb(&trailing, GltfOptions::default()), Err(GltfError::Invalid(reason)) if reason.contains("chunk header"))
    );
}

#[test]
fn json_depth_above_hard_ceiling_returns_limit_before_parsing() {
    let options = GltfOptions {
        limits: GltfLimits {
            max_json_depth: 128,
            ..GltfLimits::default()
        },
        ..GltfOptions::default()
    };
    assert!(matches!(
        load_glb(&[], options),
        Err(GltfError::Limit {
            resource: "JSON nesting depth",
            limit: 127
        })
    ));
}

#[test]
fn multiple_buffers_are_unsupported_even_with_a_higher_buffer_budget() {
    let bytes = edit_glb(&triangle_glb(), |doc, _| {
        doc["buffers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"byteLength":36}));
    });
    for max_buffers in [1, 2] {
        let options = GltfOptions {
            limits: GltfLimits {
                max_buffers,
                ..GltfLimits::default()
            },
            ..GltfOptions::default()
        };
        assert_unsupported(load_glb(&bytes, options), "multiple buffers");
    }
}

fn segment(bytes: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    bytes.extend([0xff, marker]);
    bytes.extend(u16::try_from(payload.len() + 2).unwrap().to_be_bytes());
    bytes.extend(payload);
}

#[test]
fn jpeg_preflight_rejects_bad_scan_headers() {
    for (selectors, scans, quantization, huffman, reason) in [
        (
            &[8, 0][..],
            1,
            true,
            true,
            "JPEG scan component is not in the frame",
        ),
        (
            &[1, 0, 1, 0][..],
            1,
            true,
            true,
            "JPEG scan repeats a component selector",
        ),
        (
            &[1, 0][..],
            2,
            true,
            true,
            "JPEG sequential component is scanned twice",
        ),
        (
            &[1, 0][..],
            1,
            false,
            true,
            "JPEG scan uses an undefined quantization table",
        ),
        (
            &[1, 0][..],
            1,
            true,
            false,
            "JPEG scan uses an undefined Huffman table",
        ),
    ] {
        let mut bytes = vec![0xff, 0xd8];
        segment(
            &mut bytes,
            0xc0,
            &[8, 0, 1, 0, 1, 3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0],
        );
        if quantization {
            let mut table = [1; 65];
            table[0] = 0;
            segment(&mut bytes, 0xdb, &table);
        }
        if huffman {
            let mut table = [0; 18];
            table[1] = 1;
            segment(&mut bytes, 0xc4, &table);
            table[0] = 0x10;
            segment(&mut bytes, 0xc4, &table);
        }
        let mut scan = vec![u8::try_from(selectors.len() / 2).unwrap()];
        scan.extend(selectors);
        scan.extend([0, 63, 0]);
        for _ in 0..scans {
            segment(&mut bytes, 0xda, &scan);
        }
        // No entropy payload is needed to test the header walk.
        bytes.extend([0xff, 0xd9]);
        let err =
            load_glb(&textured_quad("image/jpeg", &bytes), GltfOptions::default()).unwrap_err();
        assert!(
            matches!(&err, GltfError::Image { index: 0, reason: actual } if actual == reason),
            "{reason}: {err}"
        );
    }
}

#[test]
fn jpeg_with_invalid_component_count_is_a_malformed_image() {
    let mut bytes = vec![0xff, 0xd8];
    segment(
        &mut bytes,
        0xc0,
        &[8, 0, 1, 0, 1, 2, 1, 0x11, 0, 2, 0x11, 0],
    );
    bytes.extend([0xff, 0xd9]);
    assert!(
        matches!(load_glb(&textured_quad("image/jpeg", &bytes), GltfOptions::default()), Err(GltfError::Image { index: 0, reason }) if reason.contains("component count"))
    );
}
