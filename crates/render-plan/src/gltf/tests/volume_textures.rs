use serde_json::{Value, json};

use super::{hardening::edit_glb, stock_and_tangents::textured, *};
use crate::TextureColorSpace;

fn source(info: &Value) -> Vec<u8> {
    let bytes = textured(&json!({
        "pbrMetallicRoughness":{"baseColorTexture":{"index":0}},
        "extensions":{"KHR_materials_volume":{
            "thicknessFactor":1.25,
            "thicknessTexture":info,
            "attenuationDistance":3.5,
            "attenuationColor":[0.5,0.75,1.0]
        }}
    }));
    edit_glb(&bytes, |doc, _| {
        doc["extensionsUsed"] = json!(["KHR_materials_volume", "KHR_texture_transform"]);
    })
}

fn thickness(asset: &GltfAsset) -> GltfTextureBinding {
    asset.materials()[0]
        .extensions
        .bindings()
        .find(|(slot, _)| *slot == "thicknessTexture")
        .expect("volume retains its thickness texture")
        .1
}

#[test]
fn thickness_uses_linear_data_when_the_same_image_is_also_base_color() {
    let bytes = source(&json!({"index":0}));
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let color = asset.materials()[0].base_color.unwrap().texture;
    let data = thickness(&asset).texture;
    assert_ne!(color, data);
    assert_eq!(asset.textures().len(), 2);
    for (handle, expected) in [
        (color, TextureColorSpace::Srgb),
        (data, TextureColorSpace::Linear),
    ] {
        assert!(matches!(
            &asset.textures()[handle.raw() as usize],
            SceneTexture::Texels { color_space, .. } if *color_space == expected
        ));
    }
}

#[test]
fn undecoded_thickness_shares_the_image_byte_budget_with_base_color() {
    let bytes = source(&json!({"index":0}));
    let png = png_fixture();
    let options = GltfOptions {
        images: GltfImages::Undecoded,
        limits: GltfLimits {
            max_texture_bytes: png.len(),
            ..GltfLimits::default()
        },
        ..GltfOptions::default()
    };
    let asset = load_glb(&bytes, options).unwrap();
    assert_eq!(asset.undecoded_textures().len(), 2);
    let handle = thickness(&asset).texture;
    let GltfUndecodedTexture::Image(image) = &asset.undecoded_textures()[handle.raw() as usize]
    else {
        panic!("expected an embedded thickness image");
    };
    assert_eq!(image.color_space(), TextureColorSpace::Linear);
    assert_eq!(image.bytes(), png);
    let mut short = options;
    short.limits.max_texture_bytes -= 1;
    assert!(matches!(
        load_glb(&bytes, short),
        Err(GltfError::Limit {
            resource: "undecoded image bytes",
            ..
        })
    ));
}

#[test]
fn transformed_thickness_retains_the_effective_higher_uv_set() {
    let bytes = source(&json!({"index":0,"texCoord":7,"extensions":{
        "KHR_texture_transform":{"texCoord":2,"offset":[0.25,0.5],"scale":[2,3]}
    }}));
    let bytes = edit_glb(&bytes, |doc, _| {
        doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_2"] = json!(3);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let binding = thickness(&asset);
    assert_eq!(binding.effective_tex_coord(), 2);
    let uv = asset.meshes()[0].primitives[0].uv_set(2).unwrap()[1];
    assert_eq!(
        binding.transform.unwrap().transform_uv(uv.into()),
        glam::Vec2::new(0.25, 3.5)
    );
}

#[test]
fn thickness_rejects_a_missing_transform_override_even_with_valid_base_uvs() {
    let bytes = source(&json!({"index":0,"texCoord":1,"extensions":{
        "KHR_texture_transform":{"texCoord":2}
    }}));
    let error = load_glb(&bytes, GltfOptions::default()).unwrap_err();
    assert!(
        matches!(&error, GltfError::Invalid(reason)
        if reason.contains("thicknessTexture") && reason.contains("TEXCOORD_2")),
        "{error}"
    );
}

#[test]
fn invalid_thickness_reference_precedes_base_color_png_decoding() {
    let bytes = source(&json!({"index":1}));
    let damaged = edit_glb(&bytes, |doc, bin| {
        let start = doc["bufferViews"][6]["byteOffset"].as_u64().unwrap();
        bin[usize::try_from(start).unwrap()..].fill(0);
    });
    let error = load_glb(&damaged, GltfOptions::default()).unwrap_err();
    assert!(
        matches!(&error, GltfError::Invalid(reason) if reason.contains("thicknessTexture")),
        "{error}"
    );
}

#[test]
fn malformed_thickness_bindings_and_transforms_are_invalid() {
    for info in [
        json!([]),
        json!({}),
        json!({"index":0,"texCoord":-1}),
        json!({"index":0,"extensions":{"KHR_texture_transform":{"offset":[0]}}}),
        json!({"index":0,"extensions":{"KHR_texture_transform":{"texCoord":-1}}}),
        json!({"index":0,"extensions":{"KHR_texture_transform":{"rotation":1e40}}}),
    ] {
        let error = load_glb(&source(&info), GltfOptions::default()).unwrap_err();
        assert!(matches!(error, GltfError::Invalid(_)), "{info}: {error}");
    }
}
