use super::{
    prepare,
    tests::{engine_options, extend_fixture},
};
use serde_json::{Value, json};
use std::sync::Arc;
use worldrunner::gltf::{GltfAssetParts, load_glb};
use worldrunner::scene::plan::{SceneTexture, TextureColorSpace, TextureHandle};

fn png(tag: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let pixels = [tag, 149, 211, 255].repeat(4);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&pixels)
        .unwrap();
    bytes
}

fn fixture(edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut binary = [0.0_f32, 0.0, 1.0, 0.0, 0.0, 1.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let mut views = vec![
        json!({"buffer":0,"byteLength":36}),
        json!({"buffer":0,"byteOffset":36,"byteLength":24}),
    ];
    let mut images = Vec::new();
    let mut textures = Vec::new();
    for tag in 0..7 {
        let image = png(tag);
        binary.resize(binary.len().next_multiple_of(4), 0);
        images.push(json!({"bufferView":views.len(),"mimeType":"image/png"}));
        textures.push(json!({"source":tag}));
        views.push(json!({"buffer":0,"byteOffset":36+binary.len(),"byteLength":image.len()}));
        binary.extend_from_slice(&image);
    }
    extend_fixture(&binary, |doc| {
        doc["buffers"][0]["byteLength"] = json!(36 + binary.len());
        doc["bufferViews"] = Value::Array(views);
        doc["images"] = Value::Array(images);
        doc["textures"] = Value::Array(textures);
        doc["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView":1,"componentType":5126,"count":3,"type":"VEC2"
        }));
        add_scenes(doc);
        edit(doc);
    })
}

fn add_scenes(doc: &mut Value) {
    // The first scene alone uses image 0. Image 5 belongs to a discarded
    // volume effect on the visible material. Image 6 has no references.
    doc["extensionsUsed"] = json!(["KHR_materials_volume"]);
    doc["materials"] = json!([{
        "pbrMetallicRoughness":{"baseColorTexture":{"index":0}}
    },{
        "pbrMetallicRoughness":{
            "baseColorTexture":{"index":1},"metallicRoughnessTexture":{"index":2},
            "roughnessFactor":0.25
        },
        "normalTexture":{"index":1,"scale":0.5},"occlusionTexture":{"index":3},
        "emissiveTexture":{"index":4},"emissiveFactor":[0.5,0.25,1.0],
        "extensions":{"KHR_materials_volume":{
            "thicknessFactor":1.0,"thicknessTexture":{"index":5}
        }}
    }]);
    // Reusing POSITION as a delta doubles the triangle at weight one.
    let attributes = json!({"POSITION":0,"TEXCOORD_0":1});
    doc["meshes"] = json!([
        {"primitives":[{"attributes":attributes,"material":0}]},
        {"primitives":[{"attributes":attributes,"material":1,"targets":[{"POSITION":0}]}]}
    ]);
    doc["nodes"] = json!([
        {"mesh":0}, {"mesh":1}, {"mesh":1,"weights":[1.0],"translation":[2,0,0]},
        {"mesh":1,"weights":[1.0],"translation":[4,0,0]}
    ]);
    doc["scenes"] = json!([{"nodes":[0]},{"nodes":[1,2,3]}]);
}

pub(super) fn parts(edit: impl FnOnce(&mut Value)) -> GltfAssetParts {
    load_glb(&fixture(edit), engine_options())
        .unwrap()
        .into_parts()
}

pub(super) fn texels(
    table: &[SceneTexture],
    handle: TextureHandle,
) -> (&Arc<[u8]>, TextureColorSpace) {
    let SceneTexture::Texels {
        bytes, color_space, ..
    } = &table[handle.raw() as usize]
    else {
        panic!("expected decoded texels");
    };
    (bytes, *color_space)
}

#[test]
fn repeated_poses_share_live_mips_in_all_five_stock_slots() {
    let asset = parts(|_| {});
    let source = &asset.materials[1];
    let original = [
        source.base_color,
        source.normal,
        source.metallic_roughness,
        source.occlusion,
        source.emissive,
    ]
    .map(|binding| {
        let (bytes, space) = texels(&asset.textures, binding.unwrap().texture);
        (Arc::downgrade(bytes), space)
    });
    assert_eq!(original[0].1, TextureColorSpace::Srgb);
    assert_eq!(original[1].1, TextureColorSpace::Linear);
    assert!(!original[0].0.ptr_eq(&original[1].0));
    let (scene, _) = prepare(asset).unwrap();
    let resources = scene.resources();
    assert_eq!(resources.materials().len(), 1);
    let mat = &resources.materials()[0];
    assert_eq!(mat.normal_scale_micro(), 500_000);
    assert_eq!(mat.roughness_micro(), 250_000);
    assert!(mat.emission_color().is_some());
    let slots = [
        mat.albedo(),
        mat.normal().unwrap(),
        mat.roughness_metallic().unwrap(),
        mat.ambient_occlusion().unwrap(),
        mat.self_illumination().unwrap(),
    ];
    for (slot, (allocation, space)) in slots.into_iter().zip(original) {
        let (bytes, actual_space) = texels(resources.textures(), slot);
        assert_eq!(actual_space, space);
        assert_eq!(bytes.len(), 20);
        assert!(Arc::ptr_eq(bytes, &allocation.upgrade().unwrap()));
    }
    assert_eq!(resources.textures().len(), 5);
}

#[test]
fn equal_overrides_share_one_mesh_and_keep_the_default_geometry_distinct() {
    let (scene, _) = prepare(parts(|_| {})).unwrap();
    let objects = scene.geometry().objects();
    let meshes = scene.geometry().meshes();
    assert_eq!(objects.len(), 3);
    assert_eq!(meshes.len(), 2);
    assert_eq!(objects[1].mesh(), objects[2].mesh());
    assert_ne!(objects[0].mesh(), objects[1].mesh());
    for (object, (position, extent)) in objects.iter().zip([(0, 1000), (2000, 2000), (4000, 2000)])
    {
        assert_eq!(object.transform().position_millimeters, [position, 0, 0]);
        assert_eq!(object.material(), objects[0].material());
        let mesh = &meshes[object.mesh().raw() as usize];
        assert_eq!(mesh.lods()[0].bounds_millimeters().1, [extent, 0, extent]);
    }
}

#[test]
fn white_fallback_releases_other_scenes_and_inactive_payloads() {
    let asset = parts(|doc| {
        doc["materials"][1] = json!({"occlusionTexture":{"index":3,"strength":0.0}});
    });
    let white = texels(&asset.textures, asset.white_texture.unwrap()).0;
    let original = Arc::downgrade(white);
    let unused = asset
        .textures
        .iter()
        .filter_map(|texture| match texture {
            SceneTexture::Texels { bytes, .. } if !Arc::ptr_eq(bytes, white) => {
                Some(Arc::downgrade(bytes))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(unused.len(), 7);
    let (scene, _) = prepare(asset).unwrap();
    let resources = scene.resources();
    let mat = &resources.materials()[0];
    assert!(mat.ambient_occlusion().is_none());
    let (bytes, _) = texels(resources.textures(), mat.albedo());
    assert!(Arc::ptr_eq(bytes, &original.upgrade().unwrap()));
    assert!(
        unused
            .iter()
            .all(|allocation| allocation.upgrade().is_none())
    );
    assert_eq!(resources.textures().len(), 1);
}

#[test]
fn unreachable_images_still_count_toward_limits_and_require_valid_payloads() {
    let mut options = engine_options();
    // Seven images plus the second colour space of image 1, each 16 + 4 bytes.
    options.limits.max_texture_bytes = 159;
    assert!(load_glb(&fixture(|_| {}), options).is_err());
    let mut asset = parts(|_| {});
    let other = asset.materials[0].base_color.unwrap().texture;
    let SceneTexture::Texels { width, .. } = &mut asset.textures[other.raw() as usize] else {
        panic!("expected decoded texels");
    };
    *width = 0;
    assert!(prepare(asset).is_err());
}
