use serde_json::{Value, json};

use super::{hardening::edit_glb, stock_and_tangents::textured, *};

const EXTENSION: &str = "KHR_materials_emissive_strength";

fn load_emissive_fixture(material: &Value, required: bool) -> GltfAsset {
    let bytes = edit_glb(&textured(material), |doc, _| {
        doc["extensionsUsed"] = json!([EXTENSION]);
        if required {
            doc["extensionsRequired"] = doc["extensionsUsed"].clone();
        }
    });
    load_glb(&bytes, GltfOptions::default()).unwrap()
}

fn untextured_emissive_asset(factor: [f64; 3], strength: f64) -> GltfAsset {
    load_emissive_fixture(
        &json!({
            "emissiveFactor": factor,
            "extensions": { (EXTENSION): { "emissiveStrength": strength } }
        }),
        true,
    )
}

fn assert_exact_stock_emission(factor: [f64; 3], strength: f64, expected: Option<[u32; 3]>) {
    let asset = untextured_emissive_asset(factor, strength);
    assert_eq!(asset.required_extensions(), [EXTENSION]);
    let (_, strict) = asset.stock_primitive(0, 0).unwrap();
    let (_, p, raw) = asset.instances().next().unwrap();
    let (_, lossy, losses) = p
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    for material in [strict, lossy] {
        assert_eq!(
            material
                .emission_color()
                .map(crate::SceneEmissionColor::channels),
            expected
        );
        assert_eq!(material.self_illumination(), None);
    }
}

#[test]
fn stock_emissive_strength_folds_into_independent_channels() {
    assert_exact_stock_emission([0.8, 0.25, 0.0], 2.0, Some([1_600_000, 500_000, 0]));
}

#[test]
fn stock_emissive_strength_accepts_the_bound() {
    assert_exact_stock_emission([0.8, 0.25, 0.0], 80.0, Some([64_000_000, 20_000_000, 0]));
}

#[test]
fn stock_emissive_strength_accepts_9_16_and_only_clamps_above_64() {
    let accepted = untextured_emissive_asset([0.8, 0.0, 0.0], 11.45);
    let (_, strict) = accepted.stock_primitive(0, 0).unwrap();
    assert_eq!(
        strict.emission_color().unwrap().channels(),
        [9_160_000, 0, 0]
    );
    let (_, primitive, raw) = accepted.instances().next().unwrap();
    let (_, lossy, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, accepted.white_texture)
        .unwrap();
    assert_eq!(
        lossy.emission_color().unwrap().channels(),
        [9_160_000, 0, 0]
    );
    assert!(losses.is_empty(), "{losses:?}");

    let above = untextured_emissive_asset([1.0, 0.0, 0.0], 64.000_001);
    assert_eq!(
        above.stock_primitive(0, 0).unwrap_err().reason,
        "an effective emission channel exceeds 64.0"
    );
    let (_, primitive, raw) = above.instances().next().unwrap();
    let (_, lossy, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, above.white_texture)
        .unwrap();
    assert_eq!(
        lossy.emission_color().unwrap().channels(),
        [64_000_000, 0, 0]
    );
    assert_eq!(losses, [StockLoss::ClampedEmission]);
}

#[test]
fn stock_emissive_strength_omits_zero_effective_emission() {
    assert_exact_stock_emission([0.8, 0.25, 0.0], 0.0, None);
    assert_exact_stock_emission([0.0; 3], 2.0, None);
}

#[test]
fn stock_emissive_strength_reports_only_the_clamped_effective_channel() {
    for strength in [81.0, 82.0] {
        let asset = untextured_emissive_asset([0.8, 0.25, 0.0], strength);
        let err = asset.stock_primitive(0, 0).unwrap_err();
        let (_, p, raw) = asset.instances().next().unwrap();
        let (_, material, losses) = p
            .clone()
            .into_stock_with_losses(raw, asset.white_texture)
            .unwrap();
        assert_eq!(
            material.emission_color().unwrap().channels(),
            [
                64_000_000,
                if strength > 81.5 {
                    20_500_000
                } else {
                    20_250_000
                },
                0
            ]
        );
        assert_eq!(err.slot, "emissiveStrength");
        assert_eq!(err.reason, "an effective emission channel exceeds 64.0");
        assert_eq!(losses, [StockLoss::ClampedEmission]);
        assert_eq!(losses[0].slot(), err.slot);
        assert_eq!(
            losses[0].to_string(),
            "emissiveStrength: stock clamps effective emission to 64.0 per channel"
        );
    }
}

fn textured_emissive_asset(strength: u32) -> GltfAsset {
    load_emissive_fixture(
        &json!({
            "emissiveFactor": [0.8, 0.25, 0.0],
            "emissiveTexture": { "index": 0 },
            "extensions": { (EXTENSION): { "emissiveStrength": strength } }
        }),
        false,
    )
}

#[test]
fn representable_strength_keeps_the_separate_emissive_texture_loss() {
    let asset = textured_emissive_asset(2);
    assert_eq!(
        asset.stock_primitive(0, 0).unwrap_err().slot,
        "emissiveTexture"
    );
    let (_, p, raw) = asset.instances().next().unwrap();
    let (_, stock, losses) = p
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
        stock.self_illumination(),
        raw.emissive.map(|map| map.texture)
    );
    assert_eq!(
        stock.emission_color().unwrap().channels(),
        [1_600_000, 500_000, 0]
    );
}

#[test]
fn clipped_textured_emission_reports_both_losses() {
    let asset = textured_emissive_asset(81);
    let (_, primitive, raw) = asset.instances().next().unwrap();
    let (_, stock, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert_eq!(
        losses,
        [
            StockLoss::ClampedEmission,
            StockLoss::TexturedEmission {
                slot: "emissiveTexture"
            },
        ]
    );
    assert_eq!(
        stock.self_illumination(),
        raw.emissive.map(|map| map.texture)
    );
    assert_eq!(
        stock.emission_color().unwrap().channels(),
        [64_000_000, 20_250_000, 0]
    );
}

#[test]
fn stock_emissive_texture_checks_uv_only_above_the_quantization_boundary() {
    let load = |strength: f64, uv: u32| {
        load_emissive_fixture(
            &json!({
                "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } },
                "emissiveFactor": [1.0, 0.5, 0.0],
                "emissiveTexture": { "index": 0, "texCoord": uv },
                "extensions": { (EXTENSION): { "emissiveStrength": strength } }
            }),
            false,
        )
    };
    let below = load(0.499_999e-6, 1);
    let (_, strict) = below.stock_primitive(0, 0).unwrap();
    let (_, primitive, raw) = below.instances().next().unwrap();
    let (_, lossy, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, below.white_texture)
        .unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    for material in [strict, lossy] {
        assert_eq!(material.emission_color(), None);
        assert_eq!(material.self_illumination(), None);
    }

    let above = load(0.500_001e-6, 1);
    let (_, primitive, raw) = above.instances().next().unwrap();
    let strict = above.stock_primitive(0, 0).unwrap_err();
    let lossy = primitive
        .clone()
        .into_stock_with_losses(raw, above.white_texture)
        .unwrap_err();
    for error in [strict, lossy] {
        assert_eq!(error.slot, "emissiveTexture");
        assert_eq!(
            error.reason,
            "UV set or transform differs from baseColorTexture"
        );
    }

    // Matching the base UVs allows the lossy mapping and exposes its active mask.
    let matched = load(0.500_001e-6, 0);
    let (_, primitive, raw) = matched.instances().next().unwrap();
    let (_, material, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, matched.white_texture)
        .unwrap();
    assert_eq!(material.emission_color().unwrap().channels(), [1, 0, 0]);
    assert_eq!(
        material.self_illumination(),
        Some(raw.emissive.unwrap().texture)
    );
    assert_eq!(
        losses,
        [StockLoss::TexturedEmission {
            slot: "emissiveTexture"
        }]
    );
}
