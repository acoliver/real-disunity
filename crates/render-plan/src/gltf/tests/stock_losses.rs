use serde_json::json;

use super::{hardening::edit_glb, stock_and_tangents::textured, *};

#[test]
fn tiny_positive_alpha_cutoff_is_a_strict_error_and_a_lossy_loss() {
    // 4e-7 is positive but rounds to zero micro-units: stock would keep
    // every fragment, so strict refuses and lossy reports.
    let asset = load_glb(
        &textured(&json!({"alphaMode":"MASK","alphaCutoff":4e-7,
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0}}})),
        GltfOptions::default(),
    )
    .unwrap();
    let (_, p, raw) = asset.instances().next().unwrap();
    assert_eq!(raw.alpha_mode, GltfAlphaMode::Mask { cutoff: 4e-7 });
    assert_eq!(asset.validate_stock(p).unwrap_err().slot, "alphaCutoff");
    assert_eq!(asset.stock_primitive(0, 0).unwrap_err().slot, "alphaCutoff");
    let (_, _, losses) = p
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::MaskCoverage]);
    // A zero cutoff stays zero and is not this loss.
    let asset = load_glb(
        &textured(&json!({"alphaMode":"MASK","alphaCutoff":0.0})),
        GltfOptions::default(),
    )
    .unwrap();
    asset
        .validate_stock(&asset.meshes()[0].primitives[0])
        .unwrap();
    // A cutoff whose micro rounding stays above 1_000_000 keeps its meaning.
    let asset = load_glb(
        &textured(&json!({"alphaMode":"MASK","alphaCutoff":1.000_000_6})),
        GltfOptions::default(),
    )
    .unwrap();
    assert_eq!(
        asset.materials()[0].alpha_mode,
        GltfAlphaMode::Mask {
            cutoff: 1.000_000_6
        }
    );
    assert!(
        asset
            .validate_stock(&asset.meshes()[0].primitives[0])
            .is_err()
    );
}

#[test]
fn cutoff_just_above_one_narrows_to_the_next_f32_above_one() {
    let near = 1.0_f64 + 1e-8;
    let asset = load_glb(
        &textured(&json!({"alphaMode":"MASK","alphaCutoff":near})),
        GltfOptions::default(),
    )
    .unwrap();
    let GltfAlphaMode::Mask { cutoff } = asset.materials()[0].alpha_mode else {
        panic!("expected a mask")
    };
    assert!(cutoff > 1.0);
    assert_eq!(cutoff.to_bits(), 1.0_f32.next_up().to_bits());
    assert_eq!(
        asset
            .validate_stock(&asset.meshes()[0].primitives[0])
            .unwrap_err()
            .slot,
        "alphaCutoff"
    );
    let (_, p, raw) = asset.instances().next().unwrap();
    let (_, stock, losses) = p
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::FullyMasked]);
    assert_eq!(
        stock.alpha_mode(),
        crate::SceneAlphaMode::Mask {
            cutoff_micro: 1_000_000
        }
    );
}

#[test]
fn strict_stock_refuses_each_visible_loss_and_lossy_names_its_slot() {
    let binding = json!({"index":0});
    for (material, sampler, white, expected) in [
        (
            json!({}),
            json!({}),
            false,
            StockLoss::VertexColors { slot: "COLOR_0" },
        ),
        (
            json!({"normalTexture":binding}),
            json!({"wrapS":33071}),
            true,
            StockLoss::Sampler {
                slot: "normalTexture",
            },
        ),
        (
            json!({"normalTexture":binding}),
            json!({"minFilter":9986}),
            true,
            StockLoss::Sampler {
                slot: "normalTexture",
            },
        ),
        (
            json!({"emissiveFactor":[0.5,0.5,0.5]}),
            json!({}),
            true,
            StockLoss::UntexturedEmission {
                slot: "emissiveFactor",
            },
        ),
        (
            json!({"emissiveFactor":[0.5,0.25,0.5],"emissiveTexture":binding}),
            json!({}),
            true,
            StockLoss::ColoredEmission {
                slot: "emissiveFactor",
            },
        ),
    ] {
        let bytes = edit_glb(&textured(&material), |doc, bin| {
            doc["samplers"] = json!([sampler]);
            doc["textures"][0]["sampler"] = json!(0);
            if !white {
                bin[128] = 128;
            }
        });
        let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
        let (_, p, mat) = asset.instances().next().unwrap();
        assert_eq!(asset.validate_stock(p).unwrap_err().slot, expected.slot());
        assert_eq!(
            asset.stock_primitive(0, 0).unwrap_err().slot,
            expected.slot()
        );
        assert_eq!(
            p.clone()
                .into_stock(mat, asset.white_texture)
                .unwrap_err()
                .slot,
            expected.slot()
        );
        let (_, _, losses) = p
            .clone()
            .into_stock_with_losses(mat, asset.white_texture)
            .unwrap();
        let mut expected_losses = vec![expected];
        if matches!(expected, StockLoss::ColoredEmission { .. }) {
            expected_losses.push(StockLoss::TexturedEmission {
                slot: "emissiveTexture",
            });
        }
        // The normal-mapped rows load without authored tangents, so the
        // generated-basis loss joins the row's own loss.
        if matches!(
            expected,
            StockLoss::Sampler {
                slot: "normalTexture"
            }
        ) {
            expected_losses.push(StockLoss::GeneratedTangents);
        }
        assert_eq!(losses, expected_losses);
        assert!(p.clone().into_stock_lossy(mat, asset.white_texture).is_ok());
    }
}

#[test]
fn consumes_primitive_with_its_own_default_or_explicit_material() {
    let bytes = edit_glb(
        &textured(&json!({"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}})),
        |doc, bin| {
            bin[128..144].fill(255);
            let mut default = doc["meshes"][0]["primitives"][0].clone();
            default.as_object_mut().unwrap().remove("material");
            doc["meshes"][0]["primitives"]
                .as_array_mut()
                .unwrap()
                .push(default);
        },
    );
    let mut parts = load_glb(&bytes, GltfOptions::default())
        .unwrap()
        .into_parts();
    let base = parts.materials[0].base_color.unwrap().texture;
    assert_ne!(Some(base), parts.white_texture);
    assert_eq!(
        parts.take_stock_primitive(0, 1).unwrap().1.albedo(),
        parts.white_texture.unwrap()
    );
    assert_eq!(parts.take_stock_primitive(0, 0).unwrap().1.albedo(), base);
    assert!(parts.take_stock_primitive(0, 0).is_err());
}

#[test]
fn duplicate_required_extensions_are_invalid() {
    let bytes = edit_glb(&triangle_glb(), |doc, _| {
        doc["extensionsUsed"] = json!(["KHR_texture_transform"]);
        doc["extensionsRequired"] = json!(["KHR_texture_transform", "KHR_texture_transform"]);
    });
    assert!(
        matches!(load_glb(&bytes, GltfOptions::default()), Err(GltfError::Invalid(message)) if message.contains("duplicate"))
    );
}

#[test]
fn active_emissive_texture_is_always_reported_as_a_stock_loss() {
    for (factor, texel, base) in [
        ([0.5, 0.5, 0.5], [255, 255, 255, 255], [1.0; 4]),
        ([1.0; 3], [255, 0, 0, 255], [1.0; 4]),
        ([1.0; 3], [255, 255, 255, 255], [0.5, 0.25, 1.0, 1.0]),
    ] {
        let material = json!({"emissiveFactor":factor,"emissiveTexture":{"index":0},
            "pbrMetallicRoughness":{"baseColorFactor":base}});
        let png = super::png_chunks::rgba(texel);
        let bytes = quad(
            5123,
            json!({"images":[{"mimeType":"image/png","bufferView":6}],
            "textures":[{"source":0}],"materials":[material]}),
            &png,
        );
        let bytes = edit_glb(&bytes, |_, bin| bin[128..144].fill(255));
        let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
        let (_, p, raw) = asset.instances().next().unwrap();
        assert_eq!(asset.validate_stock(p).unwrap_err().slot, "emissiveTexture");
        assert_eq!(
            asset.stock_primitive(0, 0).unwrap_err().slot,
            "emissiveTexture"
        );
        assert_eq!(
            p.clone()
                .into_stock(raw, asset.white_texture)
                .unwrap_err()
                .slot,
            "emissiveTexture"
        );
        let (_, _, losses) = p
            .clone()
            .into_stock_with_losses(raw, asset.white_texture)
            .unwrap();
        assert_eq!(
            losses,
            [StockLoss::TexturedEmission {
                slot: "emissiveTexture"
            }]
        );
    }
}

#[test]
fn emission_colour_gltf_constant_is_strict_and_lossless() {
    for (factor, channels) in [
        ([0.5, 0.5, 0.5], [500_000; 3]),
        ([0.8, 0.25, 0.0], [800_000, 250_000, 0]),
    ] {
        let asset = load_glb(
            &textured(&json!({"emissiveFactor":factor})),
            GltfOptions::default(),
        )
        .unwrap();
        let (_, primitive, raw) = asset.instances().next().unwrap();
        asset.validate_stock(primitive).unwrap();
        let (_, strict) = asset.stock_primitive(0, 0).unwrap();
        let (_, lossy, losses) = primitive
            .clone()
            .into_stock_with_losses(raw, asset.white_texture)
            .unwrap();
        assert!(losses.is_empty());
        assert_eq!(strict, lossy);
        assert_eq!(strict.self_illumination(), None);
        assert_eq!(strict.emission_colour().unwrap().channels(), channels);
    }
}

#[test]
fn emission_colour_gltf_texture_only_loses_the_rgb_map() {
    let asset = load_glb(
        &textured(&json!({"emissiveFactor":[0.8,0.25,0],"emissiveTexture":{"index":0}})),
        GltfOptions::default(),
    )
    .unwrap();
    let (_, primitive, raw) = asset.instances().next().unwrap();
    assert_eq!(
        asset.validate_stock(primitive).unwrap_err().slot,
        "emissiveTexture"
    );
    assert_eq!(
        asset.stock_primitive(0, 0).unwrap_err().slot,
        "emissiveTexture"
    );
    assert_eq!(
        primitive
            .clone()
            .into_stock(raw, asset.white_texture)
            .unwrap_err()
            .slot,
        "emissiveTexture"
    );
    let (_, material, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert_eq!(
        losses,
        [StockLoss::TexturedEmission {
            slot: "emissiveTexture"
        }]
    );
    assert_eq!(
        material.self_illumination(),
        raw.emissive.map(|map| map.texture)
    );
    assert_eq!(
        material.emission_colour().unwrap().channels(),
        [800_000, 250_000, 0]
    );
}
