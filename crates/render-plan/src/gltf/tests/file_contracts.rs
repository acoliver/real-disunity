use serde_json::json;

use super::{
    hardening::{edit_glb, textured_quad},
    *,
};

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
            json!([{"POSITION":0,"TEXCOORD_0":0}]),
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

#[test]
fn custom_morph_attributes_are_checked_before_being_ignored() {
    for index in [0, 99] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| {
            doc["meshes"][0]["weights"] = json!([0.5]);
            doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":0,"_CUSTOM":index}]);
        });
        let result = load_glb(&bytes, GltfOptions::default());
        if index == 0 {
            let asset = result.unwrap();
            let vertices = asset.meshes()[0].primitives[0].mesh().lods()[0].vertices();
            assert_eq!(vertices[1].position_millimeters, [1500, 0, 0]);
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
fn json_depth_above_hard_ceiling_returns_invalid_limits_before_parsing() {
    let options = GltfOptions {
        limits: GltfLimits {
            max_json_depth: 128,
            ..GltfLimits::default()
        },
        ..GltfOptions::default()
    };
    assert!(matches!(
        load_glb(&[], options),
        Err(GltfError::InvalidLimits {
            resource: "JSON nesting depth",
            requested: 128,
            ceiling: 127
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

pub(super) fn segment(bytes: &mut Vec<u8>, marker: u8, payload: &[u8]) {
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
fn stock_minor_jpeg_unsupported_frame_dimensions_and_components() {
    for (frame, reason) in [
        (
            &[8, 0, 1, 0, 1, 2, 1, 0x11, 0, 2, 0x11, 0][..],
            "component count",
        ),
        (&[8, 0, 0, 0, 1, 1, 1, 0x11, 0][..], "zero height"),
    ] {
        let mut bytes = vec![0xff, 0xd8];
        segment(&mut bytes, 0xc0, frame);
        bytes.extend([0xff, 0xd9]);
        assert_unsupported(
            load_glb(&textured_quad("image/jpeg", &bytes), GltfOptions::default()),
            reason,
        );
    }
}

#[test]
fn unsupported_document_content_takes_precedence_over_damaged_png() {
    let source = textured_quad("image/png", b"damaged PNG");
    for (path, field, value, feature) in [
        (
            "/meshes/0/primitives/0",
            "targets",
            json!([{"POSITION":0,"TEXCOORD_0":0}]),
            "morph targets",
        ),
        (
            "/meshes/0/primitives/0",
            "mode",
            json!(1),
            "non-triangle primitive mode",
        ),
        (
            "/meshes/0/primitives/0/attributes",
            "JOINTS_0",
            json!(0),
            "skin vertex attributes",
        ),
        (
            "/meshes/0/primitives/0/attributes",
            "WEIGHTS_0",
            json!(0),
            "skin vertex attributes",
        ),
    ] {
        let bytes = edit_glb(&source, |doc, _| {
            doc.pointer_mut(path).unwrap()[field] = value;
        });
        assert_unsupported(load_glb(&bytes, GltfOptions::default()), feature);
    }
    let bytes = edit_glb(&source, |doc, _| {
        doc["images"]
            .as_array_mut()
            .unwrap()
            .push(json!({"uri":"another.png"}));
    });
    assert_unsupported(load_glb(&bytes, GltfOptions::default()), "URI images");
    let bytes = edit_glb(&source, |doc, _| {
        doc["buffers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"byteLength": 36}));
    });
    assert_unsupported(load_glb(&bytes, GltfOptions::default()), "multiple buffers");
    // Every unsupported kind, paired with the damaged PNG, still reports the
    // unsupported feature rather than the image error.
    for (field, value, feature) in [
        ("skins", json!([{"joints":[0]}]), "skins"),
        (
            "animations",
            json!([{"channels":[],"samplers":[]}]),
            "animations",
        ),
        (
            "extensionsUsed",
            json!(["KHR_draco_mesh_compression"]),
            "KHR_draco_mesh_compression",
        ),
        (
            "extensionsUsed",
            json!(["EXT_meshopt_compression"]),
            "EXT_meshopt_compression",
        ),
        (
            "extensionsUsed",
            json!(["KHR_texture_basisu"]),
            "KHR_texture_basisu",
        ),
    ] {
        let bytes = edit_glb(&source, |doc, _| doc[field] = value.clone());
        assert_unsupported(load_glb(&bytes, GltfOptions::default()), feature);
    }
}

#[test]
fn sparse_replacement_can_share_the_base_view() {
    let bytes = edit_glb(&triangle_glb(), |doc, bin| {
        // The first byte selects vertex zero. Its replacement follows the base positions.
        bin.extend([2_f32, 0., 0.].into_iter().flat_map(f32::to_le_bytes));
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"][0]["byteLength"] = json!(bin.len());
        doc["accessors"][0]["sparse"] = json!({
            "count": 1,
            "indices": {"bufferView": 0, "componentType": 5121},
            "values": {"bufferView": 0, "byteOffset": 36}
        });
        doc["accessors"][0]["max"] = json!([2, 1, 0]);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let primitive = &asset.meshes()[0].primitives[0];
    assert_eq!(
        primitive.mesh().lods()[0].vertices()[0].position_millimeters,
        [2000, 0, 0]
    );
}

#[test]
fn sparse_structure_is_checked_before_damaged_png() {
    let source = textured_quad("image/png", b"damaged PNG");
    let sparse = edit_glb(&source, |doc, _| {
        doc["accessors"][0]["sparse"] = json!({
            "count": 1,
            "indices": {"bufferView": 0, "componentType": 5123},
            "values": {"bufferView": 0}
        });
    });
    assert!(matches!(
        load_glb(&sparse, GltfOptions::default()),
        Err(GltfError::Image { index: 0, .. })
    ));
    let invalid = edit_glb(&sparse, |doc, _| {
        doc["accessors"][0]["sparse"]["count"] = json!(2);
    });
    // The first two u16 entries are both zero, so the indices repeat.
    let err = load_glb(&invalid, GltfOptions::default()).unwrap_err();
    assert!(
        matches!(&err, GltfError::Invalid(reason) if reason.contains("sparse")),
        "{err}"
    );
}

#[test]
fn stock_major_unsupported_embedded_mime_precedes_damaged_png() {
    let source = textured_quad("image/png", b"damaged PNG");
    for uri_null in [false, true] {
        let webp = edit_glb(&source, |doc, _| {
            let mut image = json!({"mimeType":"image/webp","bufferView":6});
            if uri_null {
                image["uri"] = serde_json::Value::Null;
            }
            doc["images"].as_array_mut().unwrap().push(image);
        });
        assert_unsupported(
            load_glb(&webp, GltfOptions::default()),
            "image type image/webp",
        );
    }
}

#[test]
fn accepts_gltf_2_minor_versions_only_with_a_compatible_minimum() {
    for (asset, accepted) in [
        (json!({"version":"2.0"}), true),
        (json!({"version":"2.7"}), true),
        (json!({"version":"2.17","minVersion":"2.0"}), true),
        (json!({"version":"2.17","minVersion":"2.1"}), false),
        (json!({"version":"3.0","minVersion":"2.0"}), false),
        (json!({"version":"1.0"}), false),
        (json!({"version":"2."}), false),
        (json!({"version":"2.1.0"}), false),
        (json!({"version":"2.a"}), false),
    ] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| doc["asset"] = asset.clone());
        let result = load_glb(&bytes, GltfOptions::default());
        if accepted {
            assert!(result.is_ok(), "{asset}: {result:?}");
        } else {
            assert_unsupported(result, "version");
        }
    }
    // A version 3.0 document that is also invalid as 2.0 reports the version
    // error, which runs before the shape checks.
    let bytes = edit_glb(&triangle_glb(), |doc, _| {
        doc["asset"] = json!({"version":"3.0"});
        doc["buffers"][0]["byteLength"] = json!("not a number");
    });
    assert_unsupported(load_glb(&bytes, GltfOptions::default()), "version");
}

#[test]
fn compression_extensions_are_rejected_when_listed_only_as_used() {
    for extension in [
        "KHR_draco_mesh_compression",
        "EXT_meshopt_compression",
        "KHR_texture_basisu",
    ] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| {
            doc["extensionsUsed"] = json!([extension]);
        });
        assert_unsupported(load_glb(&bytes, GltfOptions::default()), extension);
    }
}

#[test]
fn first_glb_chunk_must_be_json_even_if_its_body_is_valid_json() {
    let mut bytes = triangle_glb();
    bytes[16..20].copy_from_slice(b"JUNK");
    assert_invalid_container(&bytes, "first GLB chunk is not JSON");
}

#[test]
fn bin_chunk_length_must_match_the_declaration_except_for_alignment_padding() {
    let source = triangle_glb();
    for length in [32, 37] {
        let bytes = edit_glb(&source, |doc, _| {
            doc["buffers"][0]["byteLength"] = json!(length);
        });
        assert_invalid_container(&bytes, "BIN chunk does not match its buffer declaration");
    }
}

#[test]
fn buffer_view_must_end_inside_its_declared_buffer() {
    let bytes = edit_glb(&triangle_glb(), |doc, bin| {
        doc["bufferViews"][0]["byteLength"] = json!(40);
        doc["buffers"][0]["byteLength"] = json!(37);
        bin.resize(37, 0);
    });
    assert_invalid_container(&bytes, "buffer view exceeds its buffer");
}

fn assert_invalid_container(bytes: &[u8], expected: &str) {
    let error = load_glb(bytes, GltfOptions::default()).unwrap_err();
    assert!(
        matches!(&error, GltfError::Invalid(reason) if reason == expected),
        "{error}"
    );
}

#[test]
fn null_node_transform_fields_are_absent() {
    let identity = json!([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
    for (node, translation) in [
        (
            json!({"matrix":null,"rotation":[0,0,0,1],"translation":[1,2,3]}),
            [1., 2., 3.],
        ),
        (json!({"rotation":null}), [0.; 3]),
        (
            json!({"matrix":identity,"rotation":null,"translation":null,"scale":null}),
            [0.; 3],
        ),
    ] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| doc["nodes"][0] = node);
        let options = GltfOptions {
            space: GltfSpace::Authored,
            ..GltfOptions::default()
        };
        let asset = load_glb(&bytes, options).unwrap();
        assert_eq!(
            asset.nodes()[0].local_transform,
            glam::Mat4::from_translation(translation.into())
        );
    }
}

#[test]
fn oversized_sizes_are_invalid_before_the_usize_cast() {
    // The gltf crate casts these 64-bit sizes to usize, which truncates on a
    // 32-bit target. A GLB cannot be longer than u32::MAX, so a declaration
    // above it is malformed and must be rejected with the specific message.
    const OVER: u64 = 4_294_967_297;
    for (edit, message) in [
        (
            "buffer byteLength",
            "buffer 0 byteLength 4294967297 exceeds u32::MAX",
        ),
        (
            "bufferView byteOffset",
            "buffer view 0 byteOffset 4294967297 exceeds u32::MAX",
        ),
        (
            "bufferView byteLength",
            "buffer view 0 byteLength 4294967297 exceeds u32::MAX",
        ),
        (
            "accessor byteOffset",
            "accessor 0 byteOffset 4294967297 exceeds u32::MAX",
        ),
        (
            "accessor count",
            "accessor 0 count 4294967297 exceeds u32::MAX",
        ),
    ] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| match edit {
            "buffer byteLength" => doc["buffers"][0]["byteLength"] = json!(OVER),
            "bufferView byteOffset" => doc["bufferViews"][0]["byteOffset"] = json!(OVER),
            "bufferView byteLength" => doc["bufferViews"][0]["byteLength"] = json!(OVER),
            "accessor byteOffset" => doc["accessors"][0]["byteOffset"] = json!(OVER),
            _ => doc["accessors"][0]["count"] = json!(OVER),
        });
        let error = load_glb(&bytes, GltfOptions::default()).unwrap_err();
        assert!(
            matches!(error, GltfError::Invalid(ref reason) if reason.contains(message)),
            "{edit}: {error}"
        );
    }
}

#[test]
fn unsupported_version_wins_over_invalid_gltf_2_fields() {
    for (path, invalid) in [
        (
            "/nodes/0",
            json!({
                "matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1], "translation":[0,0,0]
            }),
        ),
        ("/nodes/0/rotation", json!([0, 1])),
        ("/accessors/0/componentType", json!((1_u64 << 32) + 5126)),
        ("/buffers/0/byteLength", json!((1_u64 << 32) + 1)),
        ("/nodes/0/mesh", json!(99)),
    ] {
        let bytes = edit_glb(&triangle_glb(), |doc, _| {
            doc["asset"]["version"] = json!("3.0");
            if path == "/nodes/0/rotation" {
                doc["nodes"][0]["rotation"] = invalid;
            } else {
                *doc.pointer_mut(path).unwrap() = invalid;
            }
        });
        assert_unsupported(load_glb(&bytes, GltfOptions::default()), "version");
    }
}

#[test]
fn buffer_byte_length_guard_accepts_u32_max_and_rejects_exactly_two_to_32() {
    let mut doc = json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":u32::MAX}]});
    shapes::validate(&doc, GltfLimits::default()).unwrap();
    doc["buffers"][0]["byteLength"] = json!(1_u64 << 32);
    assert!(matches!(
        load_glb(&glb(doc.to_string().as_bytes(), &[]), GltfOptions::default()),
        Err(GltfError::Invalid(reason)) if reason.contains("byteLength 4294967296 exceeds u32::MAX")
    ));
}

#[test]
fn path_loader_enforces_the_encoded_byte_limit_and_loads_at_the_limit() {
    use std::io::Write;
    struct TempGlb(std::path::PathBuf);
    impl Drop for TempGlb {
        fn drop(&mut self) {
            std::fs::remove_file(&self.0).expect("remove the test's GLB fixture");
        }
    }
    let path = std::env::temp_dir().join(format!("render-plan-path-{}.glb", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    let path = TempGlb(path);
    let bytes = triangle_glb();
    file.write_all(&bytes).unwrap();
    drop(file);
    let mut options = GltfOptions::default();
    let limit = bytes.len() - 1;
    options.limits.max_input_bytes = limit;
    assert!(matches!(
        load_glb_path(&path.0, options),
        Err(GltfError::Limit { resource: "input bytes", limit: found }) if found == limit
    ));
    options.limits.max_input_bytes += 1;
    let asset = load_glb_path(&path.0, options).unwrap();
    assert_eq!(
        asset.meshes()[0].primitives[0].mesh().lods()[0].indices(),
        [0, 1, 2]
    );
}

#[cfg(unix)]
#[test]
fn path_loader_reads_past_zero_reported_length() {
    use std::{io::Write, process::Command};

    struct Fifo(std::path::PathBuf);
    impl Drop for Fifo {
        fn drop(&mut self) {
            std::fs::remove_file(&self.0).expect("remove the test's FIFO");
        }
    }
    let path = std::env::temp_dir().join(format!("render-plan-fifo-{}", std::process::id()));
    assert!(
        Command::new("mkfifo")
            .args(["-m", "600"])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    let fifo = Fifo(path);
    assert_eq!(std::fs::metadata(&fifo.0).unwrap().len(), 0);
    let bytes = edit_glb(&triangle_glb(), |doc, _| {
        doc["extras"] = json!("x".repeat(32_768));
    });
    let mut options = GltfOptions::default();
    options.limits.max_input_bytes = bytes.len();
    let asset = std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            std::fs::File::options()
                .write(true)
                .open(&fifo.0)
                .unwrap()
                .write_all(&bytes)
        });
        let loaded = load_glb_path(&fifo.0, options);
        writer.join().unwrap().unwrap();
        loaded.unwrap()
    });
    assert_eq!(
        asset.meshes()[0].primitives[0].mesh().lods()[0].indices(),
        [0, 1, 2]
    );
}
