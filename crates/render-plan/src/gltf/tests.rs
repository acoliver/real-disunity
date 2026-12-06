use super::*;

fn triangle_glb() -> Vec<u8> {
    let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let binary: Vec<u8> = positions.into_iter().flat_map(f32::to_le_bytes).collect();
    let json = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#;
    glb(json, &binary)
}

pub(super) fn glb(json: &[u8], binary: &[u8]) -> Vec<u8> {
    let json_len = (json.len() + 3) & !3;
    let bin_len = (binary.len() + 3) & !3;
    let total = 12 + 8 + json_len + 8 + bin_len;
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(&0x4654_6c67_u32.to_le_bytes());
    glb.extend_from_slice(&2_u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json_len as u32).to_le_bytes());
    glb.extend_from_slice(&0x4e4f_534a_u32.to_le_bytes());
    glb.extend_from_slice(json);
    glb.resize(glb.len() + json_len - json.len(), b' ');
    glb.extend_from_slice(&(bin_len as u32).to_le_bytes());
    glb.extend_from_slice(&0x004e_4942_u32.to_le_bytes());
    glb.extend_from_slice(binary);
    glb.resize(total, 0);
    glb
}

#[test]
fn loads_triangle_from_embedded_glb() {
    let asset = load_glb(&triangle_glb(), GltfOptions::default()).expect("triangle GLB loads");
    assert_eq!(asset.meshes().len(), 1);
    assert_eq!(asset.meshes()[0].primitives[0].mesh.lods()[0].vertices().len(), 3);
    assert_eq!(asset.nodes()[0].mesh, Some(0));
}

#[test]
fn engine_space_maps_glb_up_to_engine_up_and_preserves_winding() {
    let asset = load_glb(&triangle_glb(), GltfOptions { space: GltfSpace::EngineScene }).expect("triangle loads");
    let primitive = &asset.meshes()[0].primitives[0];
    let lod = &primitive.mesh.lods()[0];
    let points = lod.indices().iter().map(|&i| Vec3::from_array(lod.vertices()[i as usize].position_millimeters.map(|n| n as f32))).collect::<Vec<_>>();
    assert_eq!(points[2], Vec3::Z * 1000.0);
    assert_eq!((points[1] - points[0]).cross(points[2] - points[0]).normalize(), Vec3::NEG_Y);
    assert_eq!(primitive.bounds, ([0.0; 3], [1000.0, 0.0, 1000.0]));
}

#[test]
fn indexed_quad_preserves_normalized_attributes_and_parent_placement() {
    for index_type in [5123, 5125] {
        let asset = load_glb(&quad(index_type, serde_json::json!({}), &[]), GltfOptions::default()).unwrap();
        let (child, node) = asset.node_named("child").unwrap();
        assert_eq!(node.parent, Some(1));
        let world = asset.world_transform(child).unwrap();
        assert_eq!(world.transform_point3(Vec3::X), Vec3::new(3., 2., 3.));
        let (_, panel) = asset.mesh_named("panel").unwrap();
        let (instance, primitive, _) = asset.instances().next().unwrap();
        assert!(std::ptr::eq(primitive, &panel.primitives[0]));
        assert_eq!(instance, world);
        let lod = &primitive.mesh.lods()[0];
        assert_eq!(lod.indices(), [0, 1, 2, 0, 2, 3]);
        assert_eq!(lod.vertices()[2].texcoord_micro, [1_000_000, 1_000_000]);
        assert_eq!(lod.vertices()[2].normal_micro, [0, 0, 1_000_000]);
        assert_eq!(primitive.uv1.as_deref().unwrap()[1], [1.0, 0.0]);
        assert_eq!(primitive.colors.as_deref().unwrap()[0], [1.0, 128.0 / 255.0, 0.0, 1.0]);
    }
    let asset = load_glb(&quad(5123, serde_json::json!({}), &[]), GltfOptions { space: GltfSpace::EngineScene }).unwrap();
    assert_eq!(asset.world_transform(0).unwrap().transform_point3(Vec3::X * 1000.), Vec3::new(3000., -3000., 2000.));
}

pub(super) fn quad(index_type: u32, extra: serde_json::Value, image: &[u8]) -> Vec<u8> {
    use serde_json::json;
    let mut binary: Vec<u8> = [0f32,0.,0., 1.,0.,0., 1.,1.,0., 0.,1.,0., 0.,0.,1., 0.,0.,1., 0.,0.,1., 0.,0.,1.].into_iter().flat_map(f32::to_le_bytes).collect();
    binary.extend([0u16,0, 65535,0, 65535,65535, 0,65535].into_iter().flat_map(u16::to_le_bytes));
    binary.extend([0u8,0, 255,0, 255,255, 0,255]);
    binary.extend([255u8,128,0,255].repeat(4));
    let indices = [0u32,1,2,0,2,3];
    if index_type == 5123 {
        binary.extend(indices.into_iter().flat_map(|i| (i as u16).to_le_bytes()));
    } else {
        binary.extend(indices.into_iter().flat_map(u32::to_le_bytes));
    }
    let index_len = binary.len() - 136;
    let image_start = binary.len();
    binary.extend_from_slice(image);
    let mut document = json!({
        "asset":{"version":"2.0"}, "buffers":[{"byteLength":binary.len()}],
        "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":48}, {"buffer":0,"byteOffset":48,"byteLength":48},
            {"buffer":0,"byteOffset":96,"byteLength":16}, {"buffer":0,"byteOffset":112,"byteLength":8},
            {"buffer":0,"byteOffset":120,"byteLength":16}, {"buffer":0,"byteOffset":136,"byteLength":index_len}
        ],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5126,"count":4,"type":"VEC3"},
            {"bufferView":2,"componentType":5123,"normalized":true,"count":4,"type":"VEC2"},
            {"bufferView":3,"componentType":5121,"normalized":true,"count":4,"type":"VEC2"},
            {"bufferView":4,"componentType":5121,"normalized":true,"count":4,"type":"VEC4"},
            {"bufferView":5,"componentType":index_type,"count":6,"type":"SCALAR"}
        ],
        "meshes":[{"name":"panel","primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2,"TEXCOORD_1":3,"COLOR_0":4},"indices":5}]}],
        "nodes":[{"name":"child","mesh":0,"translation":[2,0,0]}, {"name":"root","children":[0],"translation":[0,2,3]}],
        "scenes":[{"nodes":[1]}],"scene":0
    });
    if !image.is_empty() {
        document["bufferViews"].as_array_mut().unwrap().push(json!({"buffer":0,"byteOffset":image_start,"byteLength":image.len()}));
        document["meshes"][0]["primitives"][0]["material"] = json!(0);
    }
    document.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    glb(document.to_string().as_bytes(), &binary)
}

#[test]
fn rejects_required_draco_before_generic_document_validation() {
    let error = load_glb(&quad(5123, serde_json::json!({"extensionsUsed":["KHR_draco_mesh_compression"],"extensionsRequired":["KHR_draco_mesh_compression"]}), &[]), GltfOptions::default()).unwrap_err();
    assert!(matches!(error, GltfError::Unsupported(name) if name == "KHR_draco_mesh_compression"));
}

#[test]
fn rejects_node_cycles_and_multiple_parents() {
    for nodes in [serde_json::json!([{"children":[1]}, {"children":[0]}]), serde_json::json!([{"children":[1]}, {}, {"children":[1]}])] {
        let error = load_glb(&quad(5123, serde_json::json!({"nodes":nodes}), &[]), GltfOptions::default()).unwrap_err();
        assert!(matches!(error, GltfError::Invalid(_)));
    }
}

#[test]
fn generates_tangents_for_the_normal_texture_uv_set() {
    let extra = serde_json::json!({"materials":[{"normalTexture":{"index":0,"texCoord":1}}],"textures":[{"source":0}],"images":[{"mimeType":"image/png","bufferView":6}]});
    let asset = load_glb(&quad(5123, extra, &[0, 0, 0, 0]), GltfOptions::default()).unwrap();
    let vertices = asset.meshes()[0].primitives[0].mesh.lods()[0].vertices();
    assert!(vertices.iter().all(|v| v.tangent_micro == Some([1_000_000, 0, 0, 1_000_000])));
}
