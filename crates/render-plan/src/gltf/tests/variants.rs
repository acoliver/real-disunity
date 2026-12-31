use serde_json::{Value, json};

use super::{hardening::edit_glb, stock_and_tangents::textured, *};

const EXTENSION: &str = "KHR_materials_variants";

fn variant_glb(names: Value, mappings: Value) -> Vec<u8> {
    let source = triangle_glb();
    edit_glb(&source, |doc, _| {
        doc["extensionsUsed"] = json!([EXTENSION]);
        doc["materials"] = json!([{"name":"Base"}, {"name":"Bronze"}, {"name":"Jade"}]);
        doc["extensions"][EXTENSION]["variants"] = names;
        doc["meshes"][0]["primitives"][0]["extensions"][EXTENSION]["mappings"] = mappings;
    })
}

fn sparse_glb() -> Vec<u8> {
    let source = variant_glb(
        json!([{"name":"bronze"}, {"name":"glass"}, {"name":"jade"}]),
        json!([{"material":1,"variants":[0,2]}]),
    );
    edit_glb(&source, |doc, _| {
        let primitives = &mut doc["meshes"][0]["primitives"];
        primitives[0]["material"] = json!(0);
        let mut second = json!({"attributes":{"POSITION":0}});
        second["extensions"][EXTENSION]["mappings"] = json!([
            {"material":1,"variants":[1]}, {"material":2,"variants":[2]}
        ]);
        primitives.as_array_mut().unwrap().push(second);
    })
}

fn invalid_with_field(bytes: &[u8], field: &str) {
    let error = load_glb(bytes, GltfOptions::default()).err();
    assert!(
        matches!(&error, Some(GltfError::Invalid(message)) if message.contains(field)),
        "expected Invalid mentioning {field}, got {error:?}"
    );
}

#[test]
fn accepts_required_variant_extension_and_preserves_its_declaration() {
    let bytes = edit_glb(&sparse_glb(), |doc, _| {
        doc["extensionsRequired"] = json!([EXTENSION]);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).expect("required variants load");
    assert_eq!(asset.required_extensions(), &[EXTENSION]);
    assert_eq!(asset.into_parts().required_extensions(), &[EXTENSION]);
}

fn assert_retained(edit: impl FnOnce(&mut Value), field: &str) {
    let bytes = sparse_glb();
    let changed = edit_glb(&bytes, |doc, _| edit(doc));
    let a = load_glb(&bytes, GltfOptions::default()).expect("sparse mappings load");
    let b = load_glb(&changed, GltfOptions::default()).expect("isolated change loads");
    assert_eq!(a.json_item_count(), b.json_item_count());
    assert!(
        format!("{a:?}") != format!("{b:?}"),
        "load_glb discarded {field}"
    );
    assert!(
        format!("{:?}", a.into_parts()) != format!("{:?}", b.into_parts()),
        "into_parts discarded {field}"
    );
}

#[test]
fn optional_names_keep_file_order_through_ownership_transfer() {
    assert_retained(
        |doc| {
            doc["extensions"][EXTENSION]["variants"]
                .as_array_mut()
                .unwrap()
                .swap(0, 1);
        },
        "variant name order",
    );
}

#[test]
fn optional_mappings_preserve_the_selected_material_on_each_primitive() {
    assert_retained(
        |doc| {
            doc["meshes"][0]["primitives"][1]["extensions"][EXTENSION]["mappings"][1]["material"] =
                json!(0);
        },
        "primitive 1 material for variant 2",
    );
}

#[test]
fn optional_mappings_preserve_each_variant_bound_to_one_material() {
    assert_retained(
        |doc| {
            doc["meshes"][0]["primitives"][0]["extensions"][EXTENSION]["mappings"][0]["variants"]
                [1] = json!(1);
        },
        "primitive 0 second variant reference",
    );
}

#[test]
fn ordinary_traversal_uses_explicit_and_implicit_fallbacks() {
    let asset = load_glb(&sparse_glb(), GltfOptions::default()).unwrap();
    let mut instances = asset.scene_instances(0).unwrap();
    let (_, first, base) = instances.next().unwrap();
    assert_eq!(first.material, Some(0));
    assert_eq!(base.name.as_deref(), Some("Base"));
    let (_, second, default) = instances.next().unwrap();
    assert_eq!(second.material, None);
    assert!(std::ptr::eq(default, asset.material(None).unwrap()));
    assert!(instances.next().is_none());
}

#[test]
fn rejects_empty_variant_table_and_missing_or_non_string_names() {
    let mappings = json!([{"material":1,"variants":[0]}]);
    for names in [json!([{}]), json!([{"name":7}])] {
        invalid_with_field(&variant_glb(names, mappings.clone()), "name");
    }
    invalid_with_field(&variant_glb(json!([]), mappings), "variants");
}

#[test]
fn rejects_empty_mapping_and_variant_lists() {
    let names = json!([{"name":"bronze"}]);
    invalid_with_field(&variant_glb(names.clone(), json!([])), "mappings");
    invalid_with_field(
        &variant_glb(names, json!([{"material":1,"variants":[]}])),
        "variants",
    );
}

#[test]
fn rejects_invalid_material_references_in_optional_mappings() {
    for material in [json!(3), json!(-1), json!(0.5), json!(4_294_967_296_u64)] {
        let bytes = variant_glb(
            json!([{"name":"bronze"}]),
            json!([{"material":material,"variants":[0]}]),
        );
        invalid_with_field(&bytes, "material");
    }
}

#[test]
fn rejects_invalid_variant_references_in_optional_mappings() {
    for variant in [json!(1), json!(-1), json!(0.5), json!(4_294_967_296_u64)] {
        let bytes = variant_glb(
            json!([{"name":"bronze"}]),
            json!([{"material":1,"variants":[variant]}]),
        );
        invalid_with_field(&bytes, "variants");
    }
}

#[test]
fn rejects_duplicate_variant_bindings_on_one_primitive() {
    for mappings in [
        json!([{"material":1,"variants":[0]}, {"material":2,"variants":[0]}]),
        json!([{"material":1,"variants":[0,0]}]),
    ] {
        invalid_with_field(
            &variant_glb(json!([{"name":"bronze"}]), mappings),
            "variant",
        );
    }
}

fn mapped_normal_glb() -> Vec<u8> {
    let source = textured(&json!({}));
    edit_glb(&source, |doc, _| {
        doc["extensionsUsed"] = json!([EXTENSION]);
        doc["extensions"][EXTENSION]["variants"] = json!([{"name":"normal"}]);
        doc["materials"].as_array_mut().unwrap().push(json!({
            "name":"Mapped", "normalTexture":{"index":0,"texCoord":2}
        }));
        doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_2"] = json!(2);
        doc["meshes"][0]["primitives"][0]["extensions"][EXTENSION]["mappings"] = json!([
            {"material":1,"variants":[0]}
        ]);
    })
}

#[test]
fn mapped_material_alone_keeps_its_higher_uv_set() {
    let asset = load_glb(&mapped_normal_glb(), GltfOptions::default()).expect("mapped UV loads");
    let primitive = &asset.meshes()[0].primitives[0];
    let uv = primitive
        .uv_set(2)
        .expect("mapped normalTexture needs TEXCOORD_2");
    assert_eq!(uv[1].map(f32::to_bits), [1., 0.].map(f32::to_bits));
    let parts = asset.into_parts();
    assert_eq!(parts.meshes[0].primitives[0].uv_set(2).unwrap().len(), 4);
}

#[test]
fn mapped_normal_texture_bakes_sparse_quantized_uvs_without_changing_uv0() {
    let bytes = edit_glb(&mapped_normal_glb(), |doc, bin| {
        let names = [EXTENSION, "KHR_mesh_quantization"];
        doc["extensionsUsed"] = json!(names);
        doc["extensionsRequired"] = json!(names);
        let start = bin.len();
        // The first UV is patched from (0, 0) to (-2, 0), completing the rectangle.
        bin.extend(
            [0_i16, 0, 0, 0, 0, 1, -2, 1]
                .into_iter()
                .flat_map(i16::to_le_bytes),
        );
        bin.extend([0, 0, 0, 0]);
        bin.extend([-2_i16, 0].into_iter().flat_map(i16::to_le_bytes));
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        let views = doc["bufferViews"].as_array_mut().unwrap();
        let base = views.len();
        views.extend([
            json!({"buffer":0,"byteOffset":start,"byteLength":16}),
            json!({"buffer":0,"byteOffset":start+16,"byteLength":1}),
            json!({"buffer":0,"byteOffset":start+20,"byteLength":4}),
        ]);
        let accessors = doc["accessors"].as_array_mut().unwrap();
        let index = accessors.len();
        accessors.push(json!({
            "bufferView":base,"componentType":5122,"type":"VEC2","count":4,
            "sparse":{"count":1,"indices":{"bufferView":base+1,"componentType":5121},
                      "values":{"bufferView":base+2}}
        }));
        doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_2"] = json!(index);
    });
    let mut parts = load_glb(&bytes, GltfOptions::default())
        .unwrap()
        .into_parts();
    let p = parts.meshes.pop().unwrap().primitives.pop().unwrap();
    assert_eq!(p.uv_set(0).unwrap()[0].map(f32::to_bits), [0_u32; 2]);
    assert_eq!(
        p.uv_set(2).unwrap()[0].map(f32::to_bits),
        [-2.0, 0.0].map(f32::to_bits)
    );
    let material = p.material_for_variant(Some(0)).unwrap();
    let (mesh, _, _) = p
        .into_stock_with_losses(&parts.materials[material], parts.white_texture)
        .unwrap();
    let first = &mesh.lods()[0].vertices()[0];
    assert_eq!(first.texcoord_micro, [-2_000_000, 0]);
    assert!(first.tangent_micro.is_some());
}

#[test]
fn rejects_missing_higher_uv_set_used_only_by_a_mapped_material() {
    let bytes = mapped_normal_glb();
    let missing = edit_glb(&bytes, |doc, _| {
        doc["meshes"][0]["primitives"][0]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("TEXCOORD_2");
    });
    let error = load_glb(&missing, GltfOptions::default()).err();
    assert!(
        matches!(&error, Some(GltfError::Invalid(message))
        if message.contains("TEXCOORD_2") && message.contains("normalTexture")),
        "expected missing normalTexture TEXCOORD_2, got {error:?}"
    );
}

#[test]
fn variant_table_limit_precedes_decoding_the_extra_record() {
    use std::fmt::Write as _;

    let mut names = String::new();
    for i in 0..8_192 {
        write!(names, r#"{{"name":"finish-{i}"}},"#).unwrap();
    }
    let json = [
        r#"{"asset":{"version":"2.0"},"extensionsUsed":["KHR_materials_variants"],"#,
        r#""extensions":{"KHR_materials_varian\u0074s":{"variants":["#,
        &names,
        "null]}}}",
    ]
    .concat();
    let error = load_glb(&glb(json.as_bytes(), &[]), GltfOptions::default()).err();
    assert!(
        matches!(
            &error,
            Some(GltfError::Limit {
                resource: "variants",
                limit: 8_192
            })
        ),
        "expected variant table limit, got {error:?}"
    );
}

#[test]
fn selection_is_per_primitive_and_survives_ownership_transfer() {
    let bytes = sparse_glb();
    let mut options = GltfOptions::default();
    options.limits.max_variants = 2;
    assert!(matches!(
        load_glb(&bytes, options),
        Err(GltfError::Limit {
            resource: "variants",
            limit: 2
        })
    ));
    options.limits.max_variants = 3;
    options.limits.max_variant_bindings = 3;
    assert!(matches!(
        load_glb(&bytes, options),
        Err(GltfError::Limit {
            resource: "variant bindings",
            limit: 3
        })
    ));
    options.limits.max_variant_bindings = 4;
    let asset = load_glb(&bytes, options).unwrap();
    assert_eq!(asset.variants(), &["bronze", "glass", "jade"]);
    let primitives = &asset.meshes()[0].primitives;
    assert_eq!(primitives[0].variant_mappings(), &[(0, 1), (2, 1)]);
    assert_eq!(primitives[1].variant_mappings(), &[(1, 1), (2, 2)]);
    for (variant, expected) in [
        (None, [Some(0), None]),
        (Some(0), [Some(1), None]),
        (Some(1), [Some(0), Some(1)]),
        (Some(2), [Some(1), Some(2)]),
        (Some(3), [Some(0), None]),
    ] {
        for (primitive, index) in primitives.iter().zip(expected) {
            let selected = primitive.material_for_variant(variant);
            assert_eq!(selected, index);
            assert!(asset.material(selected).is_some());
        }
    }
    let parts = asset.into_parts();
    assert_eq!(parts.variants(), &["bronze", "glass", "jade"]);
    let index = parts.meshes[0].primitives[1]
        .material_for_variant(Some(2))
        .unwrap();
    assert_eq!(parts.materials[index].name.as_deref(), Some("Jade"));
}

#[test]
fn selected_normal_material_uses_its_own_uvs_for_stock_frames() {
    let mut parts = load_glb(&mapped_normal_glb(), GltfOptions::default())
        .unwrap()
        .into_parts();
    let primitive = parts.meshes.pop().unwrap().primitives.pop().unwrap();
    let index = primitive.material_for_variant(Some(0)).unwrap();
    let (mesh, _, losses) = primitive
        .into_stock_with_losses(&parts.materials[index], parts.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::GeneratedTangents]);
    let vertex = &mesh.lods()[0].vertices()[1];
    assert_eq!(vertex.texcoord_micro, [1_000_000, 0]);
    assert!(vertex.tangent_micro.is_some());
}
