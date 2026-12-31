use serde_json::json;

use super::{hardening::edit_glb, *};

fn indexed_quad(mode: u32, indices: [u16; 4]) -> Vec<u8> {
    edit_glb(&quad(5123, json!({}), &[]), |doc, bin| {
        let primitive = &mut doc["meshes"][0]["primitives"][0];
        primitive["mode"] = json!(mode);
        // Strict stock conversion rejects the quad's non-white vertex colours.
        primitive["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("COLOR_0");
        doc["accessors"][5]["count"] = json!(4);
        for (slot, index) in bin[144..152].chunks_exact_mut(2).zip(indices) {
            slot.copy_from_slice(&index.to_le_bytes());
        }
    })
}

#[test]
fn indexed_strip_keeps_the_front_face_on_odd_triangles() {
    check_indexed(5, [0, 1, 3, 2], [0, 1, 3, 3, 1, 2]);
}

#[test]
fn indexed_fan_pivots_about_the_first_index() {
    check_indexed(6, [2, 3, 0, 1], [2, 3, 0, 2, 0, 1]);
}

fn check_indexed(mode: u32, input: [u16; 4], expected: [u32; 6]) {
    let asset = load_glb(&indexed_quad(mode, input), GltfOptions::default()).unwrap();
    let (mesh, _) = asset.stock_primitive(0, 0).unwrap();
    let lod = &mesh.lods()[0];
    assert_eq!(lod.indices(), expected);
    assert_eq!(lod.vertices().len(), 4);
    assert_eq!(lod.vertices()[2].texcoord_micro, [1_000_000, 1_000_000]);
    assert_eq!(lod.vertices()[2].normal_micro, [0, 0, 1_000_000]);
}

#[test]
fn implicit_strip_expands_before_flat_normals() {
    // The quad's perimeter order makes the strip's second triangle face backwards.
    check_flat(5, -1_000_000, [1_000_000, 1_000_000]);
}

#[test]
fn implicit_fan_expands_before_flat_normals() {
    check_flat(6, 1_000_000, [0, 0]);
}

fn check_flat(mode: u32, second_normal: i64, fourth_uv: [i64; 2]) {
    let bytes = edit_glb(&quad(5123, json!({}), &[]), |doc, _| {
        let primitive = &mut doc["meshes"][0]["primitives"][0];
        primitive["mode"] = json!(mode);
        primitive.as_object_mut().unwrap().remove("indices");
        primitive["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("NORMAL");
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let lod = &asset.meshes()[0].primitives[0].mesh().lods()[0];
    assert_eq!(lod.indices(), [0, 1, 2, 3, 4, 5]);
    assert_eq!(lod.vertices().len(), 6);
    assert_eq!(lod.vertices()[0].normal_micro, [0, 0, 1_000_000]);
    assert_eq!(lod.vertices()[3].normal_micro, [0, 0, second_normal]);
    assert_eq!(lod.vertices()[3].texcoord_micro, fourth_uv);
}

#[test]
fn expanded_triangle_modes_share_the_aggregate_index_limit() {
    let source = indexed_quad(5, [0, 1, 3, 2]);
    let bytes = edit_glb(&source, |doc, _| {
        let primitives = doc["meshes"][0]["primitives"].as_array_mut().unwrap();
        let mut fan = primitives[0].clone();
        fan["mode"] = json!(6);
        primitives.push(fan);
    });
    let load = |max_indices| {
        load_glb(
            &bytes,
            GltfOptions {
                limits: GltfLimits {
                    max_indices,
                    ..GltfLimits::default()
                },
                ..GltfOptions::default()
            },
        )
    };
    load(12).unwrap();
    assert!(matches!(
        load(11),
        Err(GltfError::Limit {
            resource: "indices",
            limit: 11
        })
    ));
}
