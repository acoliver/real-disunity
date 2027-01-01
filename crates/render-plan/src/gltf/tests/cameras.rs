use serde_json::{Value, json};

use super::{hardening::edit_glb, *};

fn camera_glb() -> Vec<u8> {
    edit_glb(&triangle_glb(), |doc, _| {
        doc["cameras"] = json!([
            {"name":"View", "type":"perspective", "perspective":{"yfov":0.75, "znear":0.25}},
            {"type":"orthographic", "orthographic":{"xmag":3, "ymag":2, "znear":0, "zfar":64}}
        ]);
        doc["nodes"] = json!([
            {"mesh":0, "children":[1,2], "translation":[1,2,3]},
            {"camera":1, "translation":[0,0,1]},
            {"camera":0},
            {"camera":1}
        ]);
        doc["scenes"][0]["nodes"] = json!([0, 3]);
    })
}

// Only one scalar changes. Keeping the JSON item count fixed prevents the
// scanner statistics from distinguishing two otherwise identical assets.
fn assert_camera_change_survives(edit: impl FnOnce(&mut Value)) {
    let bytes = camera_glb();
    let changed = edit_glb(&bytes, |doc, _| edit(doc));
    let original = load_glb(&bytes, GltfOptions::default()).unwrap();
    let changed = load_glb(&changed, GltfOptions::default()).unwrap();
    assert_eq!(original.json_item_count(), changed.json_item_count());
    let distinct_assets = format!("{original:?}") != format!("{changed:?}");
    let distinct_parts =
        format!("{:?}", original.into_parts()) != format!("{:?}", changed.into_parts());
    assert!(distinct_assets, "load_glb discarded the camera change");
    assert!(distinct_parts, "into_parts discarded the camera change");
}

#[test]
fn perspective_field_of_view_survives_an_omitted_far_plane() {
    assert_camera_change_survives(|doc| doc["cameras"][0]["perspective"]["yfov"] = json!(1.25));
}

#[test]
fn orthographic_magnification_survives_a_zero_near_plane() {
    assert_camera_change_survives(|doc| doc["cameras"][1]["orthographic"]["xmag"] = json!(4));
}

#[test]
fn changing_one_shared_camera_binding_survives_scene_import() {
    let bytes = camera_glb();
    let mut options = GltfOptions::default();
    options.limits.max_cameras = 1;
    assert!(matches!(
        load_glb(&bytes, options),
        Err(GltfError::Limit {
            resource: "cameras",
            limit: 1
        })
    ));
    options.limits.max_cameras = 2;
    let parts = load_glb(&bytes, options).unwrap().into_parts();
    assert_eq!(parts.nodes()[1].parent, Some(0));
    assert_eq!(
        parts.scene_nodes(0).unwrap().collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
    assert_eq!(
        parts.worlds()[1].w_axis.to_array().map(f32::to_bits),
        [1.0, 2.0, 4.0, 1.0].map(f32::to_bits)
    );
    assert_camera_change_survives(|doc| doc["nodes"][1]["camera"] = json!(0));
}

fn assert_invalid_projection(index: usize, kind: &str, field: &str, value: f64) {
    let bytes = edit_glb(&camera_glb(), |doc, _| {
        doc["cameras"][index][kind][field] = json!(value);
    });
    let Err(error) = load_glb(&bytes, GltfOptions::default()) else {
        panic!("accepted {kind}.{field} = {value}");
    };
    assert!(
        matches!(&error, GltfError::Invalid(reason) if reason.contains(&format!("camera {index}")) && reason.contains(field)),
        "{kind}.{field} = {value}: {error}"
    );
}

#[test]
fn perspective_rejects_invalid_planes_and_angles() {
    for (field, value) in [
        ("znear", 0.0),
        ("zfar", 0.25),
        ("aspectRatio", 0.0),
        ("yfov", 0.0),
        ("yfov", 4.0),
    ] {
        assert_invalid_projection(0, "perspective", field, value);
    }
}

#[test]
fn orthographic_rejects_an_empty_depth_or_image_extent() {
    for (field, value) in [("zfar", 0.0), ("znear", -1.0), ("xmag", 0.0), ("ymag", 0.0)] {
        assert_invalid_projection(1, "orthographic", field, value);
    }
}

#[test]
fn camera_lengths_must_remain_finite_in_the_selected_space() {
    let bytes = edit_glb(&camera_glb(), |doc, _| {
        doc["cameras"][0]["perspective"]["zfar"] = json!(1.0e36);
    });
    load_glb(&bytes, GltfOptions::default()).unwrap();
    let options = GltfOptions {
        space: GltfSpace::EngineScene,
        ..GltfOptions::default()
    };
    assert!(matches!(
        load_glb(&bytes, options),
        Err(GltfError::Invalid(reason)) if reason.contains("camera 0") && reason.contains("zfar")
    ));
}

// The same camera fixture has two camera definitions and three uses.
fn assert_camera_tables(space: GltfSpace, unit: f32, eye: [f32; 4]) {
    let options = GltfOptions {
        space,
        ..GltfOptions::default()
    };
    let asset = load_glb(&camera_glb(), options).unwrap();
    let expected = [
        GltfCamera {
            name: Some("View".into()),
            projection: GltfProjection::Perspective {
                yfov: 0.75,
                aspect_ratio: None,
                znear: 0.25 * unit,
                zfar: None,
            },
        },
        GltfCamera {
            name: None,
            projection: GltfProjection::Orthographic {
                xmag: 3.0 * unit,
                ymag: 2.0 * unit,
                znear: 0.0,
                zfar: 64.0 * unit,
            },
        },
    ];
    assert_eq!(asset.cameras(), expected);
    let bindings = [None, Some(1), Some(0), Some(1)];
    assert!(asset.nodes().iter().map(|node| node.camera).eq(bindings));
    assert_eq!(asset.nodes()[0].mesh, Some(0));
    let parts = asset.into_parts();
    assert_eq!(parts.space, space);
    assert_eq!(parts.cameras(), expected);
    assert!(parts.nodes().iter().map(|node| node.camera).eq(bindings));
    assert_eq!(
        parts.worlds()[1].w_axis.to_array().map(f32::to_bits),
        eye.map(f32::to_bits)
    );
}

#[test]
fn camera_tables_follow_the_space_of_their_owning_nodes() {
    assert_camera_tables(GltfSpace::Authored, 1.0, [1.0, 2.0, 4.0, 1.0]);
    assert_camera_tables(
        GltfSpace::EngineScene,
        1000.0,
        [1000.0, -4000.0, 2000.0, 1.0],
    );
    let bytes = edit_glb(&camera_glb(), |doc, _| {
        doc["nodes"][0]["camera"] = json!(0);
        doc["nodes"][1]["camera"] = json!(0);
        doc["nodes"][3]["camera"] = json!(0);
        doc["cameras"][0]["perspective"]["aspectRatio"] = json!(1.5);
        doc["cameras"][0]["perspective"]["zfar"] = json!(32);
    });
    let options = GltfOptions {
        space: GltfSpace::EngineScene,
        ..GltfOptions::default()
    };
    let parts = load_glb(&bytes, options).unwrap().into_parts();
    assert_eq!(parts.nodes()[0].mesh, Some(0));
    assert_eq!(parts.nodes()[0].camera, Some(0));
    assert_eq!(parts.cameras().len(), 2, "unreferenced definition lost");
    assert_eq!(
        parts.cameras()[0].projection,
        GltfProjection::Perspective {
            yfov: 0.75,
            aspect_ratio: Some(1.5),
            znear: 250.0,
            zfar: Some(32000.0),
        }
    );
}
