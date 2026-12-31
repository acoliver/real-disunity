use serde_json::{Value, json};

use super::*;

const EXT: &str = "KHR_lights_punctual";

fn lights_glb(edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    hardening::edit_glb(&triangle_glb(), |doc, _| {
        doc["extensionsUsed"] = json!([EXT]);
        doc["extensions"][EXT]["lights"] = json!([
            {"name":"sun","type":"directional","color":[0.5,0.75,1],"intensity":2},
            {"name":"bulb","type":"point","range":12,"intensity":35},
            {"name":"key","type":"spot","range":8,"spot":{"innerConeAngle":0.2,"outerConeAngle":0.7}}
        ]);
        doc["nodes"] = json!([
            {"mesh":0,"translation":[2,3,4],"children":[1,2]},
            {"translation":[1,0,0]},
            {"translation":[0,2,0]}
        ]);
        for (node, light) in [0, 1, 1].into_iter().enumerate() {
            doc["nodes"][node]["extensions"][EXT] = json!({"light":light});
        }
        edit(doc);
    })
}

#[test]
fn required_lights_load_and_keep_the_declaration_through_into_parts() {
    let bytes = lights_glb(|doc| doc["extensionsRequired"] = json!([EXT]));
    let asset = load_glb(&bytes, GltfOptions::default()).expect("required punctual lights load");
    assert_eq!(asset.required_extensions(), &[EXT]);
    assert_eq!(asset.into_parts().required_extensions(), &[EXT]);
}

// Compare two imports differing in one value without depending on Debug's layout.
fn assert_retained(base: &GltfAsset, changed: &[u8], field: &str) {
    let asset = load_glb(changed, GltfOptions::default()).unwrap();
    assert_eq!(asset.json_item_count(), base.json_item_count());
    assert!(
        format!("{base:?}") != format!("{asset:?}"),
        "load_glb discarded {field}"
    );
    assert!(
        format!("{:?}", base.clone().into_parts()) != format!("{:?}", asset.into_parts()),
        "into_parts discarded {field}"
    );
}

#[test]
fn shared_light_binding_survives_on_meshless_children_at_distinct_poses() {
    let asset = load_glb(&lights_glb(|_| {}), GltfOptions::default()).unwrap();
    assert_eq!(asset.scene_nodes(0).unwrap().collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!(asset.nodes()[0].mesh, Some(0));
    for (node, position) in [(1, [3., 3., 4.]), (2, [2., 5., 4.])] {
        assert_eq!(asset.nodes()[node].mesh, None);
        let world = asset.world_transform(node).unwrap();
        assert_eq!(
            world
                .transform_point3(Vec3::ZERO)
                .to_array()
                .map(f32::to_bits),
            position.map(f32::to_bits)
        );
    }
    let changed = lights_glb(|doc| doc["nodes"][1]["extensions"][EXT]["light"] = json!(2));
    assert_retained(&asset, &changed, "node 1 light binding");
}

#[test]
fn optional_light_values_survive_same_count_single_field_edits() {
    let base = load_glb(&lights_glb(|_| {}), GltfOptions::default()).unwrap();
    for (path, value) in [
        ("/0/color/0", json!(0.25)),
        ("/1/intensity", json!(4)),
        ("/1/range", json!(11)),
        ("/2/spot/innerConeAngle", json!(0.1)),
        ("/2/spot/outerConeAngle", json!(0.6)),
    ] {
        let changed = lights_glb(|doc| {
            *doc["extensions"][EXT]["lights"].pointer_mut(path).unwrap() = value;
        });
        assert_retained(&base, &changed, path);
    }
}

#[test]
fn into_parts_preserves_file_order_even_for_unreferenced_lights() {
    let base = load_glb(&lights_glb(|_| {}), GltfOptions::default()).unwrap();
    let swapped = lights_glb(|doc| {
        doc["extensions"][EXT]["lights"]
            .as_array_mut()
            .unwrap()
            .swap(1, 2);
    });
    let other = load_glb(&swapped, GltfOptions::default()).unwrap();
    assert_eq!(base.json_item_count(), other.json_item_count());
    assert!(
        format!("{:?}", base.into_parts()) != format!("{:?}", other.into_parts()),
        "owned parts lost the authored order of the point and spot definitions"
    );
}

fn assert_invalid(bytes: &[u8], space: GltfSpace, entry: &str, field: &str) {
    let error = load_glb(
        bytes,
        GltfOptions {
            space,
            ..GltfOptions::default()
        },
    )
    .err();
    assert!(
        matches!(&error, Some(GltfError::Invalid(reason)) if reason.contains(entry) && reason.contains(field)),
        "expected Invalid for {entry} {field}, got {error:?}"
    );
}

#[test]
fn rejects_invalid_node_light_references_with_node_and_field() {
    for light in [json!(3), json!(-1), json!(4_294_967_296_i64), json!(0.5)] {
        let bytes = lights_glb(|doc| doc["nodes"][1]["extensions"][EXT]["light"] = light);
        assert_invalid(&bytes, GltfSpace::Authored, "node 1", "light");
    }
}

#[test]
fn rejects_invalid_light_domains_unknown_kinds_and_malformed_records() {
    for (light, field) in [
        (json!({"type":"point","intensity":-1}), "intensity"),
        (json!({"type":"point","intensity":1e39}), "intensity"),
        (json!({"type":"point","range":0}), "range"),
        (json!({"type":"point","range":-2}), "range"),
        (json!({"type":"point","color":[-0.1,1,1]}), "color"),
        (json!({"type":"point","color":[1,1,1.1]}), "color"),
        (json!({"type":"point","color":[1,1]}), "color"),
        (
            json!({"type":"spot","spot":{"outerConeAngle":0}}),
            "outerConeAngle",
        ),
        (
            json!({"type":"spot","spot":{"innerConeAngle":-0.1}}),
            "innerConeAngle",
        ),
        (
            json!({"type":"spot","spot":{"innerConeAngle":0.8,"outerConeAngle":0.4}}),
            "outerConeAngle",
        ),
        (
            json!({"type":"spot","spot":{"outerConeAngle":1.6}}),
            "outerConeAngle",
        ),
        (json!({"type":"area","intensity":1}), "type"),
        (json!({"type":"point","color":"white"}), "color"),
    ] {
        let bytes = lights_glb(|doc| doc["extensions"][EXT]["lights"][0] = light);
        assert_invalid(&bytes, GltfSpace::Authored, "light 0", field);
    }
}

#[test]
fn engine_scene_rejects_light_range_overflow_without_changing_authored_load() {
    let bytes = lights_glb(|doc| doc["extensions"][EXT]["lights"][1]["range"] = json!(1e38));
    load_glb(&bytes, GltfOptions::default()).expect("range fits in metres");
    assert_invalid(&bytes, GltfSpace::EngineScene, "light 1", "range");
}

#[test]
fn light_table_limit_applies_before_decoding_unreferenced_records() {
    // Escape part of the key so the scanner and the JSON reader must agree.
    let records = r#"{"type":"point"},"#.repeat(8_192);
    let json = [
        r#"{"asset":{"version":"2.0"},"extensionsUsed":["KHR_lights_punctual"],"#,
        r#""extensions":{"KHR_lights_punctua\u006c":{"lights":["#,
        &records,
        "null]}}}",
    ]
    .concat();
    let error = load_glb(&glb(json.as_bytes(), &[]), GltfOptions::default()).err();
    assert!(
        matches!(
            &error,
            Some(GltfError::Limit {
                resource: "lights",
                limit: 8_192,
            })
        ),
        "expected light table limit, got {error:?}"
    );
}

fn expected_lights(unit: f32) -> [GltfLight; 3] {
    [
        GltfLight {
            name: Some("sun".into()),
            color: [0.5, 0.75, 1.0],
            intensity: 2.0,
            range: None,
            kind: GltfLightKind::Directional,
        },
        GltfLight {
            name: Some("bulb".into()),
            color: [1.0; 3],
            intensity: 35.0,
            range: Some(12.0 * unit),
            kind: GltfLightKind::Point,
        },
        GltfLight {
            name: Some("key".into()),
            color: [1.0; 3],
            intensity: 1.0,
            range: Some(8.0 * unit),
            kind: GltfLightKind::Spot {
                inner_cone_angle: 0.2,
                outer_cone_angle: 0.7,
            },
        },
    ]
}

#[test]
fn light_tables_and_shared_poses_follow_the_selected_space_through_into_parts() {
    let bytes = lights_glb(|_| {});
    for (space, unit, position) in [
        (GltfSpace::Authored, 1.0, [3., 3., 4.]),
        (GltfSpace::EngineScene, 1000.0, [3000., -4000., 3000.]),
    ] {
        let mut options = GltfOptions {
            space,
            ..GltfOptions::default()
        };
        options.limits.max_lights = 2;
        assert!(matches!(
            load_glb(&bytes, options),
            Err(GltfError::Limit {
                resource: "lights",
                limit: 2
            })
        ));
        options.limits.max_lights = 3;
        let asset = load_glb(&bytes, options).unwrap();
        assert_eq!(asset.lights(), expected_lights(unit));
        let bindings = |nodes: &[GltfNode]| nodes.iter().map(|node| node.light).collect::<Vec<_>>();
        assert_eq!(bindings(asset.nodes()), [Some(0), Some(1), Some(1)]);
        let parts = asset.into_parts();
        assert_eq!(parts.lights(), expected_lights(unit));
        assert_eq!(bindings(parts.nodes()), [Some(0), Some(1), Some(1)]);
        assert_eq!(
            parts.worlds()[1]
                .transform_point3(Vec3::ZERO)
                .to_array()
                .map(f32::to_bits),
            position.map(f32::to_bits)
        );
    }
    let bytes = lights_glb(|doc| {
        doc["extensions"][EXT]["lights"][2] = json!({"type":"spot","spot":{}});
        doc["nodes"][0]
            .as_object_mut()
            .unwrap()
            .remove("extensions");
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(asset.nodes()[0].light, None);
    assert_eq!(
        asset.lights()[2],
        GltfLight {
            name: None,
            color: [1.; 3],
            intensity: 1.,
            range: None,
            kind: GltfLightKind::Spot {
                inner_cone_angle: 0.,
                outer_cone_angle: std::f32::consts::FRAC_PI_4
            },
        }
    );
}
