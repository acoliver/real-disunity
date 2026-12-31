use super::{parse_args, prepare_variant, sharing};
use serde_json::{Value, json};
use std::{ffi::OsString, sync::Arc};
use worldrunner::gltf::GltfAssetParts;

fn arguments(values: &[&str]) -> impl Iterator<Item = OsString> {
    values.iter().copied().map(OsString::from)
}

#[test]
fn parse_args_keeps_legacy_paths_and_accepts_a_zero_based_variant() {
    let (input, output, variant) = parse_args(arguments(&["asset.glb", "capture.png"])).unwrap();
    assert_eq!(input, "asset.glb");
    assert_eq!(output, "capture.png");
    assert_eq!(variant, None);
    for (arg, expected) in [("0", 0), ("1", 1)] {
        let (input, output, variant) =
            parse_args(arguments(&["asset.glb", "capture.png", arg])).unwrap();
        assert_eq!(input, "asset.glb");
        assert_eq!(output, "capture.png");
        assert_eq!(variant, Some(expected));
    }
}

#[test]
fn parse_args_rejects_malformed_extra_and_overflow_variant_arguments() {
    assert!(parse_args(arguments(&["asset.glb"])).is_err());
    assert!(parse_args(arguments(&["asset.glb", "capture.png", "0", "extra"])).is_err());
    for invalid in ["", "-1", "+1", "1x", "18446744073709551616"] {
        let args = ["asset.glb", "capture.png", invalid];
        assert!(
            parse_args(arguments(&args)).is_err(),
            "accepted {invalid:?}"
        );
    }
}

fn variant_parts(edit: impl FnOnce(&mut Value)) -> GltfAssetParts {
    sharing::parts(|doc| {
        doc["extensionsUsed"] = json!(["KHR_materials_volume", "KHR_materials_variants"]);
        doc["extensions"]["KHR_materials_variants"] = json!({
            "variants":[{"name":"zinc"},{"name":"bronze"}]
        });
        let primitives = &mut doc["meshes"][1]["primitives"];
        primitives[0]["extensions"]["KHR_materials_variants"] = json!({
            "mappings":[{"material":0,"variants":[1]}]
        });
        edit(primitives);
    })
}

#[test]
fn variant_selection_reports_missing_and_out_of_range_tables() {
    for (parts, index) in [(sharing::parts(|_| {}), 0), (variant_parts(|_| {}), 2)] {
        let error = prepare_variant(parts, Some(index))
            .err()
            .expect("invalid variant must fail during CPU preparation");
        assert!(error.to_string().to_lowercase().contains("variant"));
    }
}

fn mixed_materials(primitives: &mut Value) {
    // Keep the same morph targets on every primitive. Only the first maps to bronze.
    let mut explicit = primitives[0].clone();
    explicit.as_object_mut().unwrap().remove("extensions");
    let mut bronze = explicit.clone();
    bronze["material"] = json!(0);
    let mut implicit = explicit.clone();
    implicit.as_object_mut().unwrap().remove("material");
    primitives
        .as_array_mut()
        .unwrap()
        .extend([bronze, explicit, implicit]);
}

#[test]
fn variant_mapping_is_per_primitive_and_materials_deduplicate_by_resolution() {
    for variant in [None, Some(0), Some(1)] {
        let (scene, _) = prepare_variant(variant_parts(mixed_materials), variant).unwrap();
        let objects = scene.geometry().objects();
        assert_eq!(objects.len(), 12);
        assert_eq!(scene.resources().materials().len(), 3);
        for group in objects.chunks_exact(4) {
            let [mapped, bronze, base, implicit] = std::array::from_fn(|i| group[i].material());
            assert_ne!(bronze, base);
            assert_ne!(implicit, bronze);
            assert_ne!(implicit, base);
            assert_eq!(mapped, if variant == Some(1) { bronze } else { base });
        }
    }
}

#[test]
fn selected_variant_texture_replaces_base_backing() {
    let asset = variant_parts(|_| {});
    let base = asset.materials[1].base_color.unwrap().texture;
    let selected = asset.materials[0].base_color.unwrap().texture;
    let base_backing = Arc::downgrade(sharing::texels(&asset.textures, base).0);
    let (bytes, space) = sharing::texels(&asset.textures, selected);
    let selected_backing = Arc::downgrade(bytes);

    let (scene, _) = prepare_variant(asset, Some(1)).unwrap();
    let resources = scene.resources();
    assert_eq!(resources.materials().len(), 1);
    assert_eq!(resources.textures().len(), 1);
    let (bytes, actual_space) =
        sharing::texels(resources.textures(), resources.materials()[0].albedo());
    assert_eq!(space, actual_space);
    assert!(Arc::ptr_eq(bytes, &selected_backing.upgrade().unwrap()));
    assert!(base_backing.upgrade().is_none());
}

#[test]
fn repeated_variant_morph_poses_share_geometry() {
    let (scene, _) = prepare_variant(variant_parts(|_| {}), Some(1)).unwrap();
    let objects = scene.geometry().objects();
    assert_eq!(objects.len(), 3);
    assert_eq!(scene.geometry().meshes().len(), 2);
    assert_eq!(objects[1].mesh(), objects[2].mesh());
    assert_ne!(objects[0].mesh(), objects[1].mesh());
    assert!(
        objects
            .iter()
            .all(|object| object.material() == objects[0].material())
    );
}
