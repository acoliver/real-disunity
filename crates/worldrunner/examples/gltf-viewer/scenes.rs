use super::{
    tests::{engine_options, extend_fixture},
    *,
};
use serde_json::json;
use std::sync::Arc;
use worldrunner::gltf::load_glb;

fn arguments(values: &[&str]) -> impl Iterator<Item = OsString> {
    ["asset.glb", "capture.png"]
        .iter()
        .chain(values)
        .map(OsString::from)
}

const fn select(scene: usize, variant: Option<usize>) -> Selection {
    Selection {
        variant,
        scene: Some(scene),
    }
}

#[test]
fn parse_options_accepts_a_scene_with_or_without_a_variant() {
    let cases: [(&[&str], Selection); 3] = [
        (&[], Selection::default()),
        (&["--scene", "0"], select(0, None)),
        (&["1", "--scene", "2"], select(2, Some(1))),
    ];
    for (values, expected) in cases {
        let (input, output, selection) = parse_options(arguments(values)).unwrap();
        assert_eq!(input, "asset.glb");
        assert_eq!(output, "capture.png");
        assert_eq!(selection, expected);
    }
}

#[test]
fn parse_options_rejects_invalid_scene_arguments() {
    for values in [
        &["--scene"][..],
        &["0", "--scene"],
        &["--scene", ""],
        &["--scene", "-1"],
        &["--scene", "+1"],
        &["--scene", "1x"],
        &["--scene", "18446744073709551616"],
        &["--scene", "0", "1"],
        &["--scene", "0", "--scene", "1"],
        &["0", "1", "--scene", "0"],
        &["0", "--unknown", "0"],
    ] {
        assert!(
            parse_options(arguments(values)).is_err(),
            "accepted {values:?}"
        );
    }
}

#[test]
fn explicit_scene_rejects_missing_tables_and_out_of_range_indices() {
    let no_scenes = sharing::parts(|doc| {
        let root = doc.as_object_mut().unwrap();
        root.remove("scene");
        root.remove("scenes");
    });
    for (parts, scene) in [(no_scenes, 0), (sharing::parts(|_| {}), 2)] {
        let error = prepare_selected(parts, select(scene, None))
            .err()
            .expect("invalid scene must fail during CPU preparation");
        assert!(error.to_string().to_lowercase().contains("scene"));
    }
}

#[test]
fn explicit_scene_overrides_the_default_for_framing_and_live_textures() {
    let asset = sharing::parts(|_| {});
    assert_eq!(asset.default_scene(), Some(1));
    let backing = |material: usize| {
        let texture = asset.materials[material].base_color.unwrap().texture;
        Arc::downgrade(sharing::texels(&asset.textures, texture).0)
    };
    let (selected, unselected) = (backing(0), backing(1));
    let placements = asset.scene_mesh_placements(0).unwrap().collect::<Vec<_>>();
    let expected = frame_asset(&asset, &placements).unwrap();

    let (scene, view) = prepare_selected(asset, select(0, None)).unwrap();
    assert_eq!(view, expected);
    assert_eq!(scene.geometry().objects().len(), 1);
    assert_eq!(scene.geometry().meshes().len(), 1);
    let resources = scene.resources();
    assert_eq!(resources.textures().len(), 1);
    let (bytes, _) = sharing::texels(resources.textures(), resources.materials()[0].albedo());
    assert!(Arc::ptr_eq(bytes, &selected.upgrade().unwrap()));
    assert!(unselected.upgrade().is_none());
}

#[test]
fn explicit_scene_combines_with_a_variant_and_shares_geometry() {
    let asset = sharing::parts(|doc| {
        doc["scene"] = json!(0);
        doc["extensionsUsed"] = json!(["KHR_materials_volume", "KHR_materials_variants"]);
        doc["extensions"]["KHR_materials_variants"] = json!({
            "variants": [{"name": "zinc"}, {"name": "bronze"}]
        });
        doc["meshes"][1]["primitives"][0]["extensions"]["KHR_materials_variants"] = json!({
            "mappings": [{"material": 0, "variants": [1]}]
        });
    });
    let (scene, _) = prepare_selected(asset, select(1, Some(1))).unwrap();
    let objects = scene.geometry().objects();
    assert_eq!(objects.len(), 3);
    assert_eq!(scene.geometry().meshes().len(), 2);
    assert_eq!(objects[1].mesh(), objects[2].mesh());
    assert_ne!(objects[0].mesh(), objects[1].mesh());
    assert_eq!(scene.resources().materials().len(), 1);
    assert_eq!(scene.resources().textures().len(), 1);
}

/// Scene 1 exceeds the primitive placement limit; scene 0 places one node.
fn crowded_parts(default_scene: usize) -> GltfAssetParts {
    let count = MAX_PLACEMENTS / 2 + 1;
    let bytes = extend_fixture(&vec![0; count * 12], |doc| {
        doc["scene"] = json!(default_scene);
        doc["extensionsUsed"] = json!(["EXT_mesh_gpu_instancing"]);
        doc["nodes"][2]["extensions"] = json!({
            "EXT_mesh_gpu_instancing": {"attributes": {"TRANSLATION": 1}}
        });
        doc["buffers"][0]["byteLength"] = json!(36 + count * 12);
        doc["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer": 0, "byteOffset": 36, "byteLength": count * 12
        }));
        doc["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView": 1, "componentType": 5126, "count": count, "type": "VEC3"
        }));
        let primitives = doc["meshes"][0]["primitives"].as_array_mut().unwrap();
        primitives.push(primitives[0].clone());
    });
    load_glb(&bytes, engine_options()).unwrap().into_parts()
}

#[test]
fn placement_limit_counts_only_the_explicit_scene() {
    let (scene, _) = prepare_selected(crowded_parts(1), select(0, None)).unwrap();
    let objects = scene.geometry().objects();
    assert_eq!(objects.len(), 2);
    assert!(
        objects
            .iter()
            .all(|object| object.transform().position_millimeters == [4000, 0, 0])
    );

    let error = prepare_selected(crowded_parts(0), select(1, None))
        .err()
        .expect("the selected scene exceeds the placement limit");
    assert_eq!(
        error.to_string(),
        "GLB exceeds viewer limit of 100000 primitive placements"
    );
}
