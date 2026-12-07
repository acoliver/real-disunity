use serde_json::json;

use super::{stock_and_tangents::textured, *};

#[test]
fn stock_occlusion_at_zero_ignores_the_binding_and_its_uv_mapping() {
    let asset = load_glb(
        &textured(&json!({
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0}},
            "occlusionTexture":{"index":0,"texCoord":1,"strength":0.0}
        })),
        GltfOptions::default(),
    )
    .unwrap();
    assert!(asset.materials()[0].occlusion.is_some());
    let (_, stock) = asset.stock_primitive(0, 0).unwrap();
    assert_eq!(stock.ambient_occlusion(), None);
}

#[test]
fn stock_occlusion_at_one_passes_through() {
    let asset = load_glb(
        &textured(&json!({"occlusionTexture":{"index":0,"strength":1.0}})),
        GltfOptions::default(),
    )
    .unwrap();
    let (_, stock) = asset.stock_primitive(0, 0).unwrap();
    assert_eq!(
        stock.ambient_occlusion(),
        asset.materials()[0].occlusion.map(|b| b.texture)
    );
    assert_eq!(
        stock.features().unwrap().ambient_occlusion,
        crate::SceneAmbientOcclusion::UNOCCLUDED
    );
}

#[test]
fn intermediate_occlusion_strength_is_only_supported_lossily() {
    let asset = load_glb(
        &textured(&json!({"occlusionTexture":{"index":0,"strength":0.25}})),
        GltfOptions::default(),
    )
    .unwrap();
    assert_eq!(
        asset.stock_primitive(0, 0).unwrap_err().slot,
        "occlusionTexture.strength"
    );
    let (_, p, m) = asset.instances().next().unwrap();
    let (_, stock, losses) = p
        .clone()
        .into_stock_with_losses(m, asset.white_texture)
        .unwrap();
    assert_eq!(
        losses,
        [StockLoss::OcclusionStrength {
            slot: "occlusionTexture.strength"
        }]
    );
    assert_eq!(stock.ambient_occlusion(), m.occlusion.map(|b| b.texture));
    assert_eq!(
        stock.features().unwrap().ambient_occlusion,
        crate::SceneAmbientOcclusion::UNOCCLUDED
    );
}

#[test]
fn stock_accepts_extensions_with_no_shading_effect() {
    let source = textured(&json!({"extensions":{
        "KHR_materials_clearcoat":{"clearcoatRoughnessFactor":0.5,"clearcoatTexture":{"index":0}},
        "KHR_materials_emissive_strength":{"emissiveStrength":2.0},
        "KHR_materials_ior":{"ior":1.5},
        "KHR_materials_sheen":{"sheenRoughnessFactor":0.5,"sheenColorTexture":{"index":0}},
        "KHR_materials_specular":{},
        "KHR_materials_transmission":{"transmissionTexture":{"index":0}}
    }}));
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    asset.stock_primitive(0, 0).unwrap();
    let (_, p, m) = asset.instances().next().unwrap();
    let (_, _, losses) = p
        .clone()
        .into_stock_with_losses(m, asset.white_texture)
        .unwrap();
    assert!(losses.is_empty(), "{losses:?}");
}

#[test]
fn unrecognized_optional_material_extensions_are_reported_separately() {
    let bytes = textured(&json!({"extensions":{"VENDOR_alpha":{},"VENDOR_beta":{}}}));
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let error = asset.validate_stock(primitive).unwrap_err();
    assert!(error.reason.contains("VENDOR_alpha"));
    let (_, _, losses) = primitive
        .clone()
        .into_stock_with_losses(material, asset.white_texture)
        .unwrap();
    let names: Vec<_> = losses
        .iter()
        .map(|loss| {
            let StockLoss::UnrecognizedExtension { index } = *loss else {
                panic!("unexpected loss {loss:?}");
            };
            material.extensions.unrecognized[index].as_str()
        })
        .collect();
    assert_eq!(names, ["VENDOR_alpha", "VENDOR_beta"]);
}

#[test]
fn out_of_range_normal_scales_are_clamped_only_in_lossy_stock() {
    for (scale, expected) in [(-1.0, 0), (5.0, 4_000_000)] {
        // Authored tangents keep the generated-basis loss out of this row,
        // so only the clamp is reported.
        let source = super::stock_and_tangents::with_tangents(
            &textured(&json!({"normalTexture":{"index":0,"scale":scale}})),
            [1., 0., 0., 1.],
        );
        let asset = load_glb(&source, GltfOptions::default()).unwrap();
        assert_eq!(
            asset.stock_primitive(0, 0).unwrap_err().slot,
            "normalTexture.scale"
        );
        let (_, primitive, raw) = asset.instances().next().unwrap();
        let (_, stock, losses) = primitive
            .clone()
            .into_stock_with_losses(raw, asset.white_texture)
            .unwrap();
        assert_eq!(stock.normal_scale_micro(), expected);
        assert_eq!(losses, [StockLoss::ClampedNormalScale]);
    }
}

#[test]
fn mask_cutoff_above_one_hides_even_fully_opaque_texels_in_lossy_stock() {
    // Colour-only material: no normal map, so no tangent loss joins the row.
    let asset = load_glb(
        &textured(&json!({"alphaMode":"MASK","alphaCutoff":2.0})),
        GltfOptions::default(),
    )
    .unwrap();
    assert_eq!(asset.stock_primitive(0, 0).unwrap_err().slot, "alphaCutoff");
    let (_, primitive, raw) = asset.instances().next().unwrap();
    let (_, stock, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert_eq!(stock.alpha_factor_micro(), 0);
    assert_eq!(
        stock.alpha_mode(),
        crate::SceneAlphaMode::Mask {
            cutoff_micro: 1_000_000
        }
    );
    assert_eq!(losses, [StockLoss::FullyMasked]);
}

#[test]
fn double_sided_normal_map_reports_back_face_loss() {
    for (double_sided, scale, uv, back_face) in [
        (true, 1.0, 0, true),
        (false, 1.0, 0, false),
        (true, 0.0, 0, false),
        (true, 0.0, 1, false),
    ] {
        let asset = load_glb(
            &textured(&json!({
                "doubleSided":double_sided,"normalTexture":{"index":0,"scale":scale,"texCoord":uv},
                "pbrMetallicRoughness":{"baseColorTexture":{"index":0}}
            })),
            GltfOptions::default(),
        )
        .unwrap();
        let (_, primitive, material) = asset.instances().next().unwrap();
        if back_face {
            assert_eq!(
                asset.validate_stock(primitive).unwrap_err().slot,
                "normalTexture"
            );
            assert_eq!(
                asset.stock_primitive(0, 0).unwrap_err().slot,
                "normalTexture"
            );
        }
        if scale == 0.0 {
            assert!(material.normal.is_some());
            assert!(!primitive.tangents_generated());
            assert_eq!(asset.stock_primitive(0, 0).unwrap().1.normal(), None);
        }
        let (_, _, losses) = primitive
            .clone()
            .into_stock_with_losses(material, asset.white_texture)
            .unwrap();
        assert_eq!(losses.contains(&StockLoss::BackFaceTangents), back_face);
        if scale == 0.0 {
            assert!(losses.is_empty(), "{losses:?}");
        }
    }
}

#[test]
fn mask_quantization_must_keep_rgba8_coverage() {
    for (factor, cutoff, texture, changes_coverage) in [
        (0.999_999_76, 1.0, false, true),
        (1.0, 0.999_999_76, false, false),
        (1.0, 0.501_960_75, true, true),
        (1.0, 0.5, true, false),
        (1.0, 4e-7, false, false),
    ] {
        let mut raw = json!({
            "alphaMode":"MASK","alphaCutoff":cutoff,
            "pbrMetallicRoughness":{"baseColorFactor":[1.0,1.0,1.0,factor]}
        });
        if texture {
            raw["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index":0});
        }
        let asset = load_glb(&textured(&raw), GltfOptions::default()).unwrap();
        let (_, primitive, material) = asset.instances().next().unwrap();
        let strict = asset.stock_primitive(0, 0);
        if changes_coverage {
            assert_eq!(strict.unwrap_err().slot, "alphaCutoff", "{raw}");
        } else {
            strict.unwrap();
        }
        let (_, _, losses) = primitive
            .clone()
            .into_stock_with_losses(material, asset.white_texture)
            .unwrap();
        assert_eq!(
            losses,
            changes_coverage
                .then_some(StockLoss::MaskCoverage)
                .as_slice(),
            "{raw}"
        );
    }
}

#[test]
fn nonzero_normal_scale_that_packs_to_zero_is_a_stock_loss() {
    let authored = super::stock_and_tangents::with_tangents(
        &textured(&json!({"normalTexture":{"index":0,"scale":4e-7}})),
        [1., 0., 0., 1.],
    );
    let asset = load_glb(&authored, GltfOptions::default()).unwrap();
    let (_, primitive, raw) = asset.instances().next().unwrap();
    assert_eq!(
        asset.validate_stock(primitive).unwrap_err().slot,
        "normalTexture.scale"
    );
    let (_, material, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert_eq!(material.normal_scale_micro(), 0);
    assert_eq!(losses, [StockLoss::NormalScaleRoundsToZero]);
}
