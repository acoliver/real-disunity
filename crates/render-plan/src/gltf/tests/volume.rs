use serde_json::{Value, json};

use super::{hardening::edit_glb, stock_and_tangents::textured, *};

#[test]
fn required_volume_extension_is_accepted_and_retained() {
    let bytes = textured(&json!({"extensions":{"KHR_materials_volume":{}}}));
    let required = edit_glb(&bytes, |doc, _| {
        doc["extensionsUsed"] = json!(["KHR_materials_volume"]);
        doc["extensionsRequired"] = json!(["KHR_materials_volume"]);
    });

    let asset = load_glb(&required, GltfOptions::default()).unwrap();
    assert_eq!(asset.required_extensions(), ["KHR_materials_volume"]);
    assert_eq!(
        asset.into_parts().required_extensions(),
        ["KHR_materials_volume"]
    );
}

#[test]
fn optional_volume_is_recognized_without_becoming_required() {
    let bytes = textured(&json!({"extensions":{"KHR_materials_volume":{}}}));
    let optional = edit_glb(&bytes, |doc, _| {
        doc["extensionsUsed"] = json!(["KHR_materials_volume"]);
    });

    let asset = load_glb(&optional, GltfOptions::default()).unwrap();
    assert!(asset.required_extensions().is_empty());
    assert!(asset.materials()[0].extensions.unrecognized.is_empty());
}

#[test]
fn default_and_zero_thickness_volume_preserve_stock_without_loss() {
    for volume in [
        json!({"attenuationColor":[0.2,0.4,0.6],"thicknessTexture":{"index":0}}),
        json!({"thicknessFactor":0,"attenuationColor":[0.2,0.4,0.6],"thicknessTexture":{"index":0}}),
    ] {
        let asset = load_glb(
            &textured(&json!({"extensions":{"KHR_materials_volume":volume}})),
            GltfOptions::default(),
        )
        .unwrap();
        let (_, primitive, material) = asset.instances().next().unwrap();
        asset.stock_primitive(0, 0).unwrap();
        let (_, _, losses) = primitive
            .clone()
            .into_stock_with_losses(material, asset.white_texture)
            .unwrap();
        assert!(losses.is_empty(), "{losses:?}");
    }
}

#[test]
fn nonzero_thickness_is_a_strict_stock_blocker_and_exact_extension_loss() {
    let asset = load_volume(&json!({"thicknessFactor":0.25}));
    assert_eq!(
        asset.stock_primitive(0, 0).unwrap_err().slot,
        "KHR_materials_volume"
    );
    let (_, primitive, material) = asset.instances().next().unwrap();
    let (_, _, losses) = primitive
        .clone()
        .into_stock_with_losses(material, asset.white_texture)
        .unwrap();
    assert_eq!(
        losses,
        [StockLoss::Extension {
            slot: "KHR_materials_volume"
        }]
    );
}

#[test]
fn volume_stock_boundary_uses_authored_millionths() {
    for (thickness, should_block) in [(4.999_999_99e-7, false), (5.000_000_01e-7, true)] {
        let asset = load_volume(&json!({"thicknessFactor":thickness}));
        let strict = asset.stock_primitive(0, 0);
        if should_block {
            assert_eq!(strict.unwrap_err().slot, "KHR_materials_volume");
        } else {
            strict.unwrap();
        }
        let (_, primitive, material) = asset.instances().next().unwrap();
        let (_, _, losses) = primitive
            .clone()
            .into_stock_with_losses(material, asset.white_texture)
            .unwrap();
        assert_eq!(
            losses,
            should_block
                .then_some(StockLoss::Extension {
                    slot: "KHR_materials_volume"
                })
                .as_slice()
        );
    }
}

#[test]
fn negative_volume_thickness_is_typed_and_names_the_field() {
    assert_volume_invalid(&json!({"thicknessFactor":-0.1}), "thicknessFactor");
}

#[test]
fn overflowing_volume_thickness_is_typed_and_names_the_field() {
    assert_volume_invalid(&json!({"thicknessFactor":1e40}), "thicknessFactor");
}

#[test]
fn zero_volume_attenuation_distance_is_typed_and_names_the_field() {
    assert_volume_invalid(&json!({"attenuationDistance":0}), "attenuationDistance");
}

#[test]
fn negative_volume_attenuation_distance_is_typed_and_names_the_field() {
    assert_volume_invalid(&json!({"attenuationDistance":-1}), "attenuationDistance");
}

#[test]
fn overflowing_volume_attenuation_distance_is_typed_and_names_the_field() {
    assert_volume_invalid(&json!({"attenuationDistance":1e40}), "attenuationDistance");
}

#[test]
fn underflowing_volume_attenuation_distance_is_typed_and_names_the_field() {
    assert_volume_invalid(&json!({"attenuationDistance":1e-46}), "attenuationDistance");
}

#[test]
fn below_range_volume_attenuation_color_is_checked_before_narrowing() {
    assert_volume_invalid(
        &json!({"attenuationColor":[-1e-50, 0, 1]}),
        "attenuationColor",
    );
}

#[test]
fn above_range_volume_attenuation_color_is_checked_before_narrowing() {
    assert_volume_invalid(
        &json!({"attenuationColor":[0, 1.000_000_000_1, 1]}),
        "attenuationColor",
    );
}

#[test]
fn wrong_length_volume_attenuation_color_is_typed_and_names_the_field() {
    assert_volume_invalid(&json!({"attenuationColor":[1, 0]}), "attenuationColor");
}

#[test]
fn wrong_type_volume_attenuation_color_is_typed_and_names_the_field() {
    assert_volume_invalid(&json!({"attenuationColor":"white"}), "attenuationColor");
}

fn load_volume(volume: &Value) -> GltfAsset {
    load_glb(
        &textured(&json!({"extensions":{"KHR_materials_volume":volume}})),
        GltfOptions::default(),
    )
    .unwrap()
}

fn assert_volume_invalid(volume: &Value, field: &str) {
    let result = load_glb(
        &textured(&json!({"extensions":{"KHR_materials_volume":volume}})),
        GltfOptions::default(),
    );
    assert!(
        matches!(&result, Err(GltfError::Invalid(reason)) if reason.contains(field)),
        "expected invalid {field}, got {:?}",
        result.err()
    );
}
