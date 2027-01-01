use super::{hardening::textured_quad, *};
use crate::{SceneTexture, TextureColorSpace};

fn undecoded() -> GltfOptions {
    GltfOptions {
        images: GltfImages::Undecoded,
        ..GltfOptions::default()
    }
}

/// Two copies of one image, each used as colour and as data, and an untextured material.
fn shared_image(image: &[u8]) -> Vec<u8> {
    let extra = serde_json::json!({
        "images":[{"mimeType":"image/png","bufferView":6},{"mimeType":"image/png","bufferView":6}],
        "textures":[{"source":0},{"source":1}],
        "materials":[
            {"normalTexture":{"index":0},"emissiveTexture":{"index":1},
             "pbrMetallicRoughness":{"baseColorTexture":{"index":0},"metallicRoughnessTexture":{"index":1}}},
            {}
        ]
    });
    quad(5123, extra, image)
}

fn image(texture: &GltfUndecodedTexture) -> &GltfUndecodedImage {
    let GltfUndecodedTexture::Image(image) = texture else {
        panic!("expected an image, not the white texel");
    };
    image
}

#[test]
fn default_options_decode_every_image() {
    let asset = load_glb(&shared_image(&png_fixture()), GltfOptions::default()).unwrap();
    assert!(asset.undecoded_textures().is_empty());
    assert_eq!(asset.textures().len(), 3);
}

#[test]
fn an_image_used_as_colour_and_data_is_returned_once_for_each() {
    let png = png_fixture_with_alpha([0, 64, 128, 255]);
    let asset = load_glb(&shared_image(&png), undecoded()).unwrap();
    assert!(asset.textures().is_empty());
    assert_eq!(asset.undecoded_textures().len(), 3);

    let material = &asset.materials()[0];
    let handle = |binding: Option<GltfTextureBinding>| binding.unwrap().texture;
    let color = handle(material.base_color);
    let data = handle(material.normal);
    assert_eq!(color, handle(material.emissive));
    assert_eq!(data, handle(material.metallic_roughness));
    // Metallic-roughness, which uses the second image, loads before the normal map.
    for (handle, index, space) in [
        (color, 0, TextureColorSpace::Srgb),
        (data, 1, TextureColorSpace::Linear),
    ] {
        let image = image(&asset.undecoded_textures()[handle.raw() as usize]);
        assert_eq!((image.index(), image.color_space()), (index, space));
        assert_eq!(image.bytes(), png);
    }
}

#[test]
fn decoding_later_gives_the_textures_of_a_decoded_load() {
    let png = shared_image(&png_fixture_with_alpha([0, 64, 128, 255]));
    let jpeg = textured_quad("image/jpeg", include_bytes!("../test-color.jpg"));
    for bytes in [png, jpeg] {
        let decoded = load_glb(&bytes, GltfOptions::default()).unwrap();
        let later = load_glb(&bytes, undecoded()).unwrap();
        let decode = |handle: TextureHandle| {
            later.undecoded_textures()[handle.raw() as usize]
                .decode(GltfLimits::default())
                .unwrap()
        };
        let mut compared = 0;
        for (now, later) in decoded.materials().iter().zip(later.materials()) {
            for ((slot, now), (later_slot, later)) in now.bindings().zip(later.bindings()) {
                assert_eq!(slot, later_slot);
                assert_eq!(
                    decoded.textures()[now.texture.raw() as usize],
                    decode(later.texture)
                );
                compared += 1;
            }
        }
        assert!(compared > 0);

        let (decoded, later) = (decoded.into_parts(), later.clone().into_parts());
        assert_eq!(
            decoded.white_texture.is_some(),
            later.white_texture.is_some()
        );
        if let (Some(now), Some(later)) = (decoded.white_texture, later.white_texture) {
            let white: &SceneTexture = &decoded.textures[now.raw() as usize];
            assert_eq!(*white, decode(later));
        }
    }
}

#[test]
fn damaged_pixels_are_reported_when_the_image_is_decoded() {
    let mut png = png_fixture();
    let data = png.windows(4).position(|tag| tag == b"IDAT").unwrap();
    png[data + 6] ^= 0xff;
    let bytes = textured_quad("image/png", &png);
    assert!(matches!(
        load_glb(&bytes, GltfOptions::default()),
        Err(GltfError::Image { index: 0, .. })
    ));
    let asset = load_glb(&bytes, undecoded()).unwrap();
    assert!(matches!(
        asset.undecoded_textures()[0].decode(GltfLimits::default()),
        Err(GltfError::Image { index: 0, .. })
    ));
}

#[test]
fn unusable_images_are_refused_without_decoding_even_when_no_material_uses_them() {
    for materials in [
        serde_json::json!([{"normalTexture":{"index":0}}]),
        serde_json::json!([{}]),
    ] {
        let load = |mime: &str| {
            let extra = serde_json::json!({
                "images":[{"mimeType":mime,"bufferView":6}],
                "textures":[{"source":0}],
                "materials":materials
            });
            load_glb(&quad(5123, extra, &[0; 4]), undecoded())
        };
        assert_unsupported(load("image/ktx2"), "KTX2");
        for mime in ["image/png", "image/jpeg"] {
            assert!(matches!(load(mime), Err(GltfError::Image { index: 0, .. })));
        }
    }
}

#[test]
fn an_image_no_material_uses_is_not_returned() {
    let extra = serde_json::json!({
        "images":[{"mimeType":"image/png","bufferView":6}],
        "textures":[{"source":0}],
        "materials":[{}]
    });
    let asset = load_glb(&quad(5123, extra, &png_fixture()), undecoded()).unwrap();
    assert!(matches!(
        asset.undecoded_textures(),
        [GltfUndecodedTexture::White]
    ));
}

#[test]
fn stored_bytes_are_charged_once_per_distinct_image() {
    let png = png_fixture();
    let load = |max_texture_bytes| {
        load_glb(
            &shared_image(&png),
            GltfOptions {
                limits: GltfLimits {
                    max_texture_bytes,
                    ..GltfLimits::default()
                },
                ..undecoded()
            },
        )
    };
    assert!(load(png.len()).is_ok());
    assert!(matches!(
        load(png.len() - 1),
        Err(GltfError::Limit {
            resource: "undecoded image bytes",
            ..
        })
    ));
}
