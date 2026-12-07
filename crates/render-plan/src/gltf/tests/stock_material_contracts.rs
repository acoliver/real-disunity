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

#[test]
fn normal_scale_below_one_billionth_is_rejected_strictly_and_reported_lossily() {
    // f32(4.999_999_99e-7) is nonzero, so the narrowed binding stays active, but
    // the stock rounds the scale to zero and the map is effectively absent.
    let asset = load_glb(
        &textured(&json!({"normalTexture":{"index":0,"scale":4.999_999_99e-7}})),
        GltfOptions::default(),
    )
    .unwrap();
    let error = asset.stock_primitive(0, 0).unwrap_err();
    assert_eq!(error.slot, "normalTexture.scale");
    let (_, p, m) = asset.instances().next().unwrap();
    let (_, stock, losses) = p
        .clone()
        .into_stock_with_losses(m, asset.white_texture)
        .unwrap();
    assert!(losses.contains(&StockLoss::NormalScaleRoundsToZero));
    assert_eq!(stock.normal(), None);
}

#[test]
fn normal_scale_underflowing_f32_is_rejected_strictly_and_reported_lossily() {
    // 1e-46 is nonzero in f64 but underflows f32 to zero.
    let asset = load_glb(
        &textured(&json!({"normalTexture":{"index":0,"scale":1e-46}})),
        GltfOptions::default(),
    )
    .unwrap();
    let error = asset.stock_primitive(0, 0).unwrap_err();
    assert_eq!(error.slot, "normalTexture.scale");
    let (_, p, m) = asset.instances().next().unwrap();
    let (_, stock, losses) = p
        .clone()
        .into_stock_with_losses(m, asset.white_texture)
        .unwrap();
    assert!(losses.contains(&StockLoss::NormalScaleRoundsToZero));
    assert_eq!(stock.normal(), None);
}

#[test]
fn zero_normal_scale_drops_the_map_without_a_rounding_loss() {
    // An exactly zero scale is absent by authoring, not by rounding.
    let asset = load_glb(
        &textured(&json!({"normalTexture":{"index":0,"scale":0.0}})),
        GltfOptions::default(),
    )
    .unwrap();
    asset.stock_primitive(0, 0).unwrap();
    let (_, p, m) = asset.instances().next().unwrap();
    let (_, stock, losses) = p
        .clone()
        .into_stock_with_losses(m, asset.white_texture)
        .unwrap();
    assert!(!losses.contains(&StockLoss::NormalScaleRoundsToZero));
    assert_eq!(stock.normal(), None);
}

#[test]
fn clamped_negative_scale_drops_the_uv_mapping_and_its_frame_losses() {
    // Base colour on UV0, normal map on UV1 with scale -1: the clamp to zero
    // makes the map absent, so the UV-set check never sees the second set and
    // only the clamp is reported.
    let source = super::stock_and_tangents::with_tangents(
        &textured(&json!({
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0,"texCoord":0}},
            "normalTexture":{"index":0,"texCoord":1,"scale":-1}
        })),
        [1., 0., 0., 1.],
    );
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let (_, primitive, raw) = asset.instances().next().unwrap();
    let (_, stock, losses) = primitive
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::ClampedNormalScale]);
    assert_eq!(stock.normal(), None);
    assert_eq!(stock.normal_scale_micro(), 0);
}

#[test]
fn two_active_maps_on_different_uv_sets_still_fail_strict() {
    // Both scales are in range, so both maps are active and the UV-set check
    // still rejects the split.
    let asset = load_glb(
        &textured(&json!({
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0,"texCoord":0}},
            "normalTexture":{"index":0,"texCoord":1}
        })),
        GltfOptions::default(),
    )
    .unwrap();
    let (_, primitive, _) = asset.instances().next().unwrap();
    assert_eq!(
        asset.validate_stock(primitive).unwrap_err().slot,
        "normalTexture"
    );
}

#[test]
fn stock_blocker_mask_compares_exact_binary_products() {
    for (factor, cutoff, changes_coverage) in [
        (0.00204, 8.000_000_000_000_001e-6, true),
        (0.75, 0.25_f64.next_down(), false),
        (0.75, 0.25, false),
        (0.75, 0.25_f64.next_up(), true),
    ] {
        let asset = load_glb(
            &textured(&json!({"alphaMode":"MASK","alphaCutoff":cutoff,
                "pbrMetallicRoughness":{"baseColorTexture":{"index":0},
                                       "baseColorFactor":[1,1,1,factor]}})),
            GltfOptions::default(),
        )
        .unwrap();
        let strict = asset.stock_primitive(0, 0);
        if changes_coverage {
            assert_eq!(strict.unwrap_err().slot, "alphaCutoff");
        } else {
            strict.unwrap();
        }
        let (_, p, raw) = asset.instances().next().unwrap();
        let (_, _, losses) = p
            .clone()
            .into_stock_with_losses(raw, asset.white_texture)
            .unwrap();
        assert_eq!(losses.contains(&StockLoss::MaskCoverage), changes_coverage);
        assert_eq!(losses.len(), usize::from(changes_coverage));
    }
}

#[test]
fn stock_blocker_edited_normal_scale_matches_authored_scale() {
    let load = |scale| {
        load_glb(
            &textured(&json!({"normalTexture":{"index":0,"scale":scale}})),
            GltfOptions::default(),
        )
        .unwrap()
    };
    let expected = load(1.0).stock_primitive(0, 0).unwrap_err().slot;
    let asset = load(0.0);
    asset.stock_primitive(0, 0).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let mut edited = material.clone();
    edited.normal_scale = 1.0;
    assert_eq!(
        primitive
            .clone()
            .into_stock(&edited, asset.white_texture)
            .unwrap_err()
            .slot,
        expected
    );
    let mut parts = asset.into_parts();
    parts.materials[0] = edited;
    assert_eq!(parts.take_stock_primitive(0, 0).unwrap_err().slot, expected);
}

#[test]
fn stock_blocker_edited_mask_factors_match_authored_values() {
    for edit_cutoff in [false, true] {
        // Both edited factors still round to 0.25 or 0.75 respectively, so
        // stock keeps byte 85 while the edited material discards it.
        let asset = load_glb(
            &textured(&json!({"alphaMode":"MASK","alphaCutoff":0.25,
                "pbrMetallicRoughness":{"baseColorTexture":{"index":0},
                                       "baseColorFactor":[1,1,1,0.75]}})),
            GltfOptions::default(),
        )
        .unwrap();
        asset.stock_primitive(0, 0).unwrap();
        let (_, p, raw) = asset.instances().next().unwrap();
        let mut edited = raw.clone();
        if edit_cutoff {
            edited.alpha_mode = GltfAlphaMode::Mask {
                cutoff: 0.25_f32.next_up(),
            };
        } else {
            edited.base_color_factor[3] = 0.75_f32.next_down();
        }
        assert_eq!(
            p.clone()
                .into_stock(&edited, asset.white_texture)
                .unwrap_err()
                .slot,
            "alphaCutoff"
        );
        let (_, _, losses) = p
            .clone()
            .into_stock_with_losses(&edited, asset.white_texture)
            .unwrap();
        assert_eq!(losses, [StockLoss::MaskCoverage]);
        let mut parts = asset.into_parts();
        parts.materials[0] = edited;
        assert_eq!(
            parts.take_stock_primitive(0, 0).unwrap_err().slot,
            "alphaCutoff"
        );
    }
}

#[test]
fn untextured_mask_compares_the_cutoff_at_authored_precision() {
    // Alpha 1 times the authored factor falls below the cutoff. After stock
    // rounding, both factor and cutoff are 500000 and the fragment is kept.
    let asset = load_glb(
        &textured(&json!({"alphaMode":"MASK","alphaCutoff":0.500_000_001,
            "pbrMetallicRoughness":{"baseColorFactor":[1,1,1,0.5]}})),
        GltfOptions::default(),
    )
    .unwrap();
    assert_eq!(asset.stock_primitive(0, 0).unwrap_err().slot, "alphaCutoff");
    let (_, p, raw) = asset.instances().next().unwrap();
    let (_, _, losses) = p
        .clone()
        .into_stock_with_losses(raw, asset.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::MaskCoverage]);
}

#[test]
fn stock_occlusion_compares_strength_in_millionths() {
    check_stock_precision(
        json!({"occlusionTexture":{"index":0,"strength":0.999_999_94}}),
        json!({"occlusionTexture":{"index":0,"strength":0.999_998}}),
        StockLoss::OcclusionStrength {
            slot: "occlusionTexture.strength",
        },
    );
}

#[test]
fn stock_ior_compares_the_default_in_millionths() {
    check_stock_precision(
        json!({"extensions":{"KHR_materials_ior":{"ior":1.500_000_119_209_289_6}}}),
        json!({"extensions":{"KHR_materials_ior":{"ior":1.500_002}}}),
        StockLoss::Extension {
            slot: "KHR_materials_ior",
        },
    );
}

#[test]
fn stock_emission_compares_grey_channels_in_millionths() {
    let textured_loss = StockLoss::TexturedEmission {
        slot: "emissiveTexture",
    };
    let colored_loss = StockLoss::ColoredEmission {
        slot: "emissiveFactor",
    };
    for (blue, expected) in [
        (0.999_999_94, &[textured_loss][..]),
        (0.999_998, &[colored_loss, textured_loss][..]),
    ] {
        let asset = load_glb(
            &textured(&json!({"emissiveFactor":[1,1,blue], "emissiveTexture":{"index":0}})),
            GltfOptions::default(),
        )
        .unwrap();
        let error = asset.stock_primitive(0, 0).unwrap_err();
        assert_eq!(error.slot, expected[0].slot());
        let (_, primitive, raw) = asset.instances().next().unwrap();
        let (_, _, losses) = primitive
            .clone()
            .into_stock_with_losses(raw, asset.white_texture)
            .unwrap();
        assert_eq!(losses, expected, "{blue}");
    }
}

fn check_stock_precision(inside: serde_json::Value, outside: serde_json::Value, loss: StockLoss) {
    for (material, expected) in [(inside, &[][..]), (outside, std::slice::from_ref(&loss))] {
        let asset = load_glb(&textured(&material), GltfOptions::default()).unwrap();
        let strict = asset.stock_primitive(0, 0);
        if expected.is_empty() {
            strict.unwrap();
        } else {
            assert_eq!(strict.unwrap_err().slot, loss.slot());
        }
        let (_, primitive, raw) = asset.instances().next().unwrap();
        let (_, _, losses) = primitive
            .clone()
            .into_stock_with_losses(raw, asset.white_texture)
            .unwrap();
        assert_eq!(losses, expected, "{material}");
    }
}

#[test]
fn stock_major_normal_scale_rounds_and_checks_range_before_narrowing() {
    for (scale, expected) in [
        (4.999_999_99e-7, 0),
        (5.000_000_01e-7, 1),
        (4.000_000_01, 4_000_000),
    ] {
        let source = super::stock_and_tangents::with_tangents(
            &textured(&json!({"normalTexture":{"index":0,"scale":scale}})),
            [1.0, 0.0, 0.0, 1.0],
        );
        let asset = load_glb(&source, GltfOptions::default()).unwrap();
        let strict = asset.stock_primitive(0, 0);
        if expected == 1 {
            assert_eq!(strict.unwrap().1.normal_scale_micro(), 1);
        } else {
            assert_eq!(strict.unwrap_err().slot, "normalTexture.scale");
        }
        let (_, p, raw) = asset.instances().next().unwrap();
        let (_, stock, losses) = p
            .clone()
            .into_stock_with_losses(raw, asset.white_texture)
            .unwrap();
        assert_eq!(stock.normal_scale_micro(), expected);
        let expected_loss = match expected {
            0 => &[StockLoss::NormalScaleRoundsToZero][..],
            1 => &[],
            _ => &[StockLoss::ClampedNormalScale],
        };
        assert_eq!(losses, expected_loss);
    }
}

#[test]
fn stock_major_default_equivalence_rounds_authored_factors() {
    check_stock_precision(
        json!({"extensions":{"KHR_materials_ior":{"ior":1.500_000_49}}}),
        json!({"extensions":{"KHR_materials_ior":{"ior":1.500_000_51}}}),
        StockLoss::Extension {
            slot: "KHR_materials_ior",
        },
    );
    check_stock_precision(
        json!({"occlusionTexture":{"index":0,"strength":0.999_999_51}}),
        json!({"occlusionTexture":{"index":0,"strength":0.999_999_49}}),
        StockLoss::OcclusionStrength {
            slot: "occlusionTexture.strength",
        },
    );
    check_stock_precision(
        json!({"extensions":{"KHR_materials_transmission":{"transmissionFactor":4.999_999_99e-7}}}),
        json!({"extensions":{"KHR_materials_transmission":{"transmissionFactor":5.000_000_01e-7}}}),
        StockLoss::Extension {
            slot: "KHR_materials_transmission",
        },
    );
}

#[test]
fn stock_major_occlusion_rounded_to_zero_disables_binding() {
    for strength in [1e-7, 4.999_999_99e-7] {
        let source = textured(&json!({"occlusionTexture":{"index":0,"strength":strength}}));
        let asset = load_glb(&source, GltfOptions::default()).unwrap();
        assert_eq!(
            asset.stock_primitive(0, 0).unwrap().1.ambient_occlusion(),
            None
        );
    }
}

#[test]
fn followup_uv_affine_map_rounds_only_at_scene_precision() {
    let source = super::stock_and_tangents::textured(&serde_json::json!({
        "pbrMetallicRoughness":{"baseColorTexture":{"index":0,"extensions":{
            "KHR_texture_transform":{"scale":[1.0_f32 + f32::EPSILON, 1.0], "offset":[-3_145_729, 0]}
        }}}
    }));
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let mut primitive = primitive.clone();
    primitive.uv0.as_mut().unwrap()[0][0] = 3_145_729.0;
    let (mesh, _) = primitive.into_stock(material, asset.white_texture).unwrap();
    assert_eq!(mesh.lods()[0].vertices()[0].texcoord_micro, [375_000, 0]);
}
