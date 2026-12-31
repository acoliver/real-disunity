use num_traits::ToPrimitive;

use super::*;

mod cameras;
mod combined;
mod emissive_strength;
mod file_contracts;
mod hardening;
mod image_budgets;
mod instancing;
mod jpeg_contracts;
mod json_limits;
mod lights;
mod material_factors;
mod morph;
mod node_and_geometry;
mod png_chunks;
mod quantization;
mod sparse;
mod stock_and_tangents;
mod stock_losses;
mod stock_material_contracts;
mod tangent_grouping;
mod tangent_handedness;
mod tangent_weighting;
mod triangle_modes;
mod undecoded_images;
mod variants;
mod volume;
mod volume_textures;

fn assert_unsupported(result: Result<GltfAsset, GltfError>, feature: &str) {
    let err = result.unwrap_err();
    assert!(
        matches!(&err, GltfError::Unsupported(reason) if reason.contains(feature)),
        "{feature}: {err}"
    );
}

fn assert_mutation_does_not_panic(
    load: impl FnOnce() -> Result<GltfAsset, GltfError> + std::panic::UnwindSafe,
    trial: std::fmt::Arguments<'_>,
) {
    let outcome = std::panic::catch_unwind(load);
    assert!(outcome.is_ok(), "loader panicked: {trial}");
    assert!(
        !matches!(outcome, Ok(Err(GltfError::JpegDecoderPanic { .. }))),
        "JPEG decoder panic was contained: {trial}"
    );
}

fn triangle_glb() -> Vec<u8> {
    let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let binary: Vec<u8> = positions.into_iter().flat_map(f32::to_le_bytes).collect();
    let json = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#;
    glb(json, &binary)
}

fn glb(json: &[u8], binary: &[u8]) -> Vec<u8> {
    let json_len = (json.len() + 3) & !3;
    let bin_len = (binary.len() + 3) & !3;
    let total = 12 + 8 + json_len + 8 + bin_len;
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(&0x4654_6c67_u32.to_le_bytes());
    glb.extend_from_slice(&2_u32.to_le_bytes());
    glb.extend_from_slice(&(u32::try_from(total).unwrap()).to_le_bytes());
    glb.extend_from_slice(&(u32::try_from(json_len).unwrap()).to_le_bytes());
    glb.extend_from_slice(&0x4e4f_534a_u32.to_le_bytes());
    glb.extend_from_slice(json);
    glb.resize(glb.len() + json_len - json.len(), b' ');
    glb.extend_from_slice(&(u32::try_from(bin_len).unwrap()).to_le_bytes());
    glb.extend_from_slice(&0x004e_4942_u32.to_le_bytes());
    glb.extend_from_slice(binary);
    glb.resize(total, 0);
    glb
}

#[test]
fn loads_triangle_from_embedded_glb() {
    let asset = load_glb(&triangle_glb(), GltfOptions::default()).expect("triangle GLB loads");
    assert_eq!(asset.meshes().len(), 1);
    assert_eq!(
        asset.meshes()[0].primitives[0].mesh.lods()[0]
            .vertices()
            .len(),
        3
    );
    assert_eq!(asset.nodes()[0].mesh, Some(0));
}

#[test]
fn engine_space_maps_glb_up_to_engine_up_and_preserves_winding() {
    let asset = load_glb(
        &triangle_glb(),
        GltfOptions {
            space: GltfSpace::EngineScene,
            ..GltfOptions::default()
        },
    )
    .expect("triangle loads");
    let primitive = &asset.meshes()[0].primitives[0];
    let lod = &primitive.mesh.lods()[0];
    let points = lod
        .indices()
        .iter()
        .map(|&i| {
            Vec3::from_array(
                lod.vertices()[i as usize]
                    .position_millimeters
                    .map(|n| n.to_f32().unwrap()),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(points[2], Vec3::Z * 1000.0);
    assert_eq!(
        (points[1] - points[0])
            .cross(points[2] - points[0])
            .normalize(),
        Vec3::NEG_Y
    );
    assert_eq!(primitive.bounds, ([0.0; 3], [1000.0, 0.0, 1000.0]));
}

#[test]
fn indexed_quad_preserves_normalized_attributes_and_parent_placement() {
    for index_type in [5121, 5123, 5125] {
        let asset = load_glb(
            &quad(index_type, serde_json::json!({}), &[]),
            GltfOptions::default(),
        )
        .unwrap();
        let (child, node) = asset.node_named("child").unwrap();
        assert_eq!(node.parent, Some(1));
        let world = asset.world_transform(child).unwrap();
        assert_eq!(world.transform_point3(Vec3::X), Vec3::new(3., 2., 3.));
        let (_, panel) = asset.mesh_named("panel").unwrap();
        let (instance, primitive, _) = asset.instances().next().unwrap();
        assert!(std::ptr::eq(primitive, &raw const panel.primitives[0]));
        assert_eq!(instance, world);
        let lod = &primitive.mesh.lods()[0];
        assert_eq!(lod.indices(), [0, 1, 2, 0, 2, 3]);
        assert_eq!(lod.vertices()[2].texcoord_micro, [1_000_000, 1_000_000]);
        assert_eq!(lod.vertices()[2].normal_micro, [0, 0, 1_000_000]);
        assert_eq!(
            primitive.uv1().unwrap()[1].map(f32::to_bits),
            [0.0, 1.0].map(f32::to_bits)
        );
        assert_eq!(
            primitive.colors().unwrap()[0].map(f32::to_bits),
            [1.0, 128.0 / 255.0, 0.0, 1.0].map(f32::to_bits)
        );
    }
    let asset = load_glb(
        &quad(5123, serde_json::json!({}), &[]),
        GltfOptions {
            space: GltfSpace::EngineScene,
            ..GltfOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        asset
            .world_transform(0)
            .unwrap()
            .transform_point3(Vec3::X * 1000.),
        Vec3::new(3000., -3000., 2000.)
    );
}

fn quad(index_type: u32, mut extra: serde_json::Value, image: &[u8]) -> Vec<u8> {
    use serde_json::json;
    let mut binary: Vec<u8> = [
        0f32, 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0., 0., 0., 1., 0., 0., 1., 0., 0., 1., 0.,
        0., 1.,
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect();
    binary.extend(
        [0u16, 0, 65535, 0, 65535, 65535, 0, 65535]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    binary.extend([0u8, 0, 0, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 0]);
    binary.extend([255u8, 128, 0, 255].repeat(4));
    let indices = [0u32, 1, 2, 0, 2, 3];
    if index_type == 5121 {
        binary.extend(indices.map(|i| u8::try_from(i).unwrap()));
    } else if index_type == 5123 {
        binary.extend(
            indices
                .into_iter()
                .flat_map(|i| u16::try_from(i).unwrap().to_le_bytes()),
        );
    } else {
        binary.extend(indices.into_iter().flat_map(u32::to_le_bytes));
    }
    let index_len = binary.len() - 144;
    let image_start = binary.len();
    binary.extend_from_slice(image);
    let mut document = json!({
        "asset":{"version":"2.0"}, "buffers":[{"byteLength":binary.len()}],
        "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":48}, {"buffer":0,"byteOffset":48,"byteLength":48},
            {"buffer":0,"byteOffset":96,"byteLength":16}, {"buffer":0,"byteOffset":112,"byteLength":16,"byteStride":4},
            {"buffer":0,"byteOffset":128,"byteLength":16}, {"buffer":0,"byteOffset":144,"byteLength":index_len}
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
        document["bufferViews"]
            .as_array_mut()
            .unwrap()
            .push(json!({"buffer":0,"byteOffset":image_start,"byteLength":image.len()}));
        document["meshes"][0]["primitives"][0]["material"] = json!(0);
    }
    document
        .as_object_mut()
        .unwrap()
        .extend(std::mem::take(extra.as_object_mut().unwrap()));
    glb(document.to_string().as_bytes(), &binary)
}

#[test]
fn rejects_required_draco_before_generic_document_validation() {
    let error = load_glb(&quad(5123, serde_json::json!({"extensionsUsed":["KHR_draco_mesh_compression"],"extensionsRequired":["KHR_draco_mesh_compression"]}), &[]), GltfOptions::default()).unwrap_err();
    assert!(matches!(error, GltfError::Unsupported(name) if name == "KHR_draco_mesh_compression"));
}

#[test]
fn rejects_node_cycles_and_multiple_parents() {
    for nodes in [
        serde_json::json!([{"children":[1]}, {"children":[0]}]),
        serde_json::json!([{"children":[1]}, {}, {"children":[1]}]),
    ] {
        let error = load_glb(
            &quad(5123, serde_json::json!({"nodes":nodes}), &[]),
            GltfOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(error, GltfError::Invalid(_)));
    }
}

#[test]
fn generates_tangents_for_the_normal_texture_uv_set() {
    let extra = serde_json::json!({"materials":[{"normalTexture":{"index":0,"texCoord":1}}],"textures":[{"source":0}],"images":[{"mimeType":"image/png","bufferView":6}]});
    let asset = load_glb(
        &quad(5123, extra, &png_fixture_with_alpha([0, 64, 128, 255])),
        GltfOptions::default(),
    )
    .unwrap();
    let vertices = asset.meshes()[0].primitives[0].mesh.lods()[0].vertices();
    assert!(
        vertices
            .iter()
            .all(|v| v.tangent_micro == Some([0, 1_000_000, 0, 1_000_000]))
    );
}

fn png_fixture() -> Vec<u8> {
    png_fixture_with_alpha([255; 4])
}

fn png_fixture_with_alpha([a, b, c, d]: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
    encoder.set_color(png::ColorType::Rgba);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&[0, 0, 0, a, 255, 255, 255, b, 0, 0, 0, c, 255, 255, 255, d])
        .unwrap();
    bytes
}

#[test]
fn embedded_png_has_semantic_color_space_mips_and_content_deduplication() {
    use crate::{SceneTexture, TextureColorSpace};
    let extra = serde_json::json!({
        "images":[{"mimeType":"image/png","bufferView":6},{"mimeType":"image/png","bufferView":6}],
        "textures":[{"source":0},{"source":1}],
        "materials":[
            {"name":"Example","alphaMode":"MASK","alphaCutoff":0.25,"doubleSided":true,
             "normalTexture":{"index":0,"scale":0.75}, "occlusionTexture":{"index":1,"strength":0.5},
             "emissiveTexture":{"index":1}, "emissiveFactor":[0.5,0.25,1.0],
             "pbrMetallicRoughness":{"baseColorTexture":{"index":0},"baseColorFactor":[0.5,0.25,1.0,0.75],
                 "metallicRoughnessTexture":{"index":1},"metallicFactor":0.5,"roughnessFactor":0.25}},
            {"alphaMode":"BLEND"}, {}
        ]
    });
    let asset = load_glb(
        &quad(5123, extra, &png_fixture_with_alpha([0, 64, 128, 255])),
        GltfOptions::default(),
    )
    .unwrap();
    let (_, primitive, mat) = asset.instances().next().unwrap();
    assert_eq!(primitive.material, Some(0));
    assert_eq!(mat.name.as_deref(), Some("Example"));
    assert_eq!(mat.alpha_mode, GltfAlphaMode::Mask { cutoff: 0.25 });
    assert_eq!(asset.materials()[1].alpha_mode, GltfAlphaMode::Blend);
    assert!(mat.double_sided);
    let (_, scene, losses) = primitive
        .clone()
        .into_stock_with_losses(mat, asset.white_texture)
        .unwrap();
    assert_eq!(
        losses,
        [
            StockLoss::BackFaceTangents,
            StockLoss::OcclusionStrength {
                slot: "occlusionTexture.strength",
            },
            StockLoss::VertexColors { slot: "COLOR_0" },
            StockLoss::TexturedEmission {
                slot: "emissiveTexture"
            },
            StockLoss::GeneratedTangents,
        ]
    );
    let blend = primitive
        .clone()
        .into_stock(&asset.materials()[1], asset.white_texture)
        .unwrap_err();
    assert_eq!(blend.slot, "alphaMode");
    let blend: StockConversionError = primitive
        .clone()
        .into_stock_with_losses(&asset.materials()[1], asset.white_texture)
        .unwrap_err();
    assert_eq!(blend.slot, "alphaMode");
    assert_eq!(blend.reason, "blend has no stock material");
    assert_eq!(scene.roughness_micro(), 250_000);
    assert_eq!(scene.metalness_micro(), 500_000);
    assert_eq!(scene.normal_scale_micro(), 750_000);
    assert_eq!(scene.alpha_factor_micro(), 750_000);
    assert_eq!(
        scene.features().unwrap().tint.channels(),
        [500_000, 250_000, 1_000_000]
    );
    assert_eq!(mat.occlusion_strength.to_bits(), 0.5_f32.to_bits());
    assert_eq!(
        mat.emissive_factor.map(f32::to_bits),
        [0.5, 0.25, 1.0].map(f32::to_bits)
    );
    assert_eq!(
        mat.base_color.unwrap().texture,
        mat.emissive.unwrap().texture
    );
    assert_eq!(
        mat.normal.unwrap().texture,
        mat.metallic_roughness.unwrap().texture
    );
    assert_eq!(asset.textures().len(), 3); // sRGB, linear, and opaque white for the untextured material
    for (handle, expected_space, mip_color) in [
        (scene.albedo(), TextureColorSpace::Srgb, 188),
        (scene.normal().unwrap(), TextureColorSpace::Linear, 128),
    ] {
        let SceneTexture::Texels {
            bytes,
            width,
            height,
            mips,
            color_space,
            ..
        } = &asset.textures()[handle.raw() as usize]
        else {
            panic!("expected decoded texels")
        };
        assert_eq!(
            (*width, *height, *mips, *color_space),
            (2, 2, 2, expected_space)
        );
        assert_eq!(&bytes[16..], [mip_color, mip_color, mip_color, 112]);
    }
}

#[test]
fn material_extensions_keep_values_and_texture_coordinate_override() {
    let extra = serde_json::json!({
        "extensionsUsed":["KHR_texture_transform","KHR_materials_clearcoat","KHR_materials_sheen","KHR_materials_specular","KHR_materials_transmission","KHR_materials_ior","KHR_materials_emissive_strength"],
        "extensionsRequired":["KHR_texture_transform","KHR_materials_clearcoat"],
        "images":[{"mimeType":"image/png","bufferView":6}],"textures":[{"source":0}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0,"extensions":{"KHR_texture_transform":{"offset":[0.25,0.5],"rotation":0.0,"scale":[2.0,3.0],"texCoord":1}}}},
            "extensions":{
                "KHR_materials_clearcoat":{"clearcoatFactor":0.75,"clearcoatRoughnessFactor":0.25,"clearcoatTexture":{"index":0}},
                "KHR_materials_sheen":{"sheenColorFactor":[0.25,0.5,0.75],"sheenRoughnessFactor":0.5},
                "KHR_materials_specular":{"specularFactor":0.5,"specularColorFactor":[0.5,0.75,1.0]},
                "KHR_materials_transmission":{"transmissionFactor":0.75},
                "KHR_materials_ior":{"ior":1.25},"KHR_materials_emissive_strength":{"emissiveStrength":3.0}
            }}]
    });
    let asset = load_glb(&quad(5125, extra, &png_fixture()), GltfOptions::default()).unwrap();
    let material = &asset.materials()[0];
    let binding = material.base_color.unwrap();
    assert_eq!(binding.effective_tex_coord(), 1);
    let transform = binding.transform.unwrap();
    assert_eq!(
        transform.transform_uv(glam::Vec2::new(0.5, 0.5)),
        glam::Vec2::new(1.25, 2.0)
    );
    let extensions = &material.extensions;
    let coat = extensions.clearcoat.as_ref().unwrap();
    assert_eq!((coat.factor, coat.roughness), (0.75, 0.25));
    assert!(coat.texture.is_some());
    assert_eq!(
        extensions.sheen.as_ref().unwrap().color.map(f32::to_bits),
        [0.25, 0.5, 0.75].map(f32::to_bits)
    );
    assert_eq!(
        extensions.specular.as_ref().unwrap().factor.to_bits(),
        0.5_f32.to_bits()
    );
    assert_eq!(
        extensions.transmission.as_ref().unwrap().factor.to_bits(),
        0.75_f32.to_bits()
    );
    assert_eq!(extensions.ior, Some(1.25));
    assert_eq!(extensions.emissive_strength, Some(3.0));
}

#[test]
fn rejects_embedded_ktx2_and_bad_png() {
    for mime in ["image/ktx2", "image/png"] {
        let extra = serde_json::json!({"images":[{"mimeType":mime,"bufferView":6}],"textures":[{"source":0}],"materials":[{}]});
        let error =
            load_glb(&quad(5123, extra, &[0, 0, 0, 0]), GltfOptions::default()).unwrap_err();
        if mime == "image/ktx2" {
            assert!(matches!(error, GltfError::Unsupported(name) if name.contains("KTX2")));
        } else {
            assert!(matches!(error, GltfError::Image { index: 0, .. }));
        }
    }
}

#[test]
fn embedded_grayscale_jpeg_loads_as_opaque_srgb_rgba() {
    let extra = serde_json::json!({
        "images":[{"mimeType":"image/jpeg","bufferView":6}],
        "textures":[{"source":0}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}]
    });
    let bytes = quad(5123, extra, include_bytes!("test-gray.jpg"));
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let [
        crate::SceneTexture::Texels {
            width: 2,
            height: 2,
            mips: 2,
            color_space: crate::TextureColorSpace::Srgb,
            bytes,
            ..
        },
    ] = asset.textures()
    else {
        panic!("expected one 2x2 sRGB texture with two levels");
    };
    assert_eq!(bytes.as_ref(), [128, 128, 128, 255].repeat(5));
}

#[test]
fn scenes_keep_default_roots_and_instances_without_losing_orphans() {
    use serde_json::json;
    let bytes = hardening::edit_glb(&triangle_glb(), |doc, _| {
        doc["nodes"] = json!([{"children":[2]}, {"mesh":0,"translation":[4,0,0]},
            {"mesh":0,"translation":[2,0,0]}, {"mesh":0,"translation":[8,0,0]}]);
        doc["scenes"] = json!([{"name":"other","nodes":[1]}, {"name":"selected","nodes":[0]}]);
        doc["scene"] = json!(1);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(asset.default_scene(), Some(1));
    assert_eq!(asset.scenes()[1].name.as_deref(), Some("selected"));
    assert_eq!(asset.scenes()[1].roots, [0]);
    assert_eq!(asset.instances().count(), 3);
    assert_eq!(
        asset
            .scene_instances(1)
            .unwrap()
            .map(|(world, _, _)| world.w_axis.truncate())
            .collect::<Vec<_>>(),
        [Vec3::X * 2.0]
    );
    assert_eq!(asset.scene_instances(0).unwrap().count(), 1);
    assert!(asset.scene_instances(2).is_none());
    let parts = asset.into_parts();
    assert_eq!(parts.default_scene(), Some(1));
    assert_eq!(parts.scenes()[1].roots, [0]);
    assert_eq!(parts.scene_nodes(1).unwrap().collect::<Vec<_>>(), [0, 2]);
    assert!(parts.scene_nodes(2).is_none());
}
