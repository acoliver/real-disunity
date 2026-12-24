//! Public CPU builders for reusable meshes, textures, and PBR materials.

mod geometry;
mod material;

pub use geometry::mesh;
pub use material::{material, resources, rgba8_texture};

/// Supported generated primitive kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Box,
    Sphere,
    Cylinder,
    BevelBox,
}

/// A generated primitive with positive full extents in millimeters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Primitive {
    pub kind: Kind,
    pub size: [i32; 3],
}

/// An owned row-major RGBA8 image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Texture {
    pub size: [u32; 2],
    pub bytes: Vec<u8>,
}

/// A reusable opaque PBR material authored in linear micro-units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Material {
    pub rgb: u32,
    pub roughness: u32,
    pub metalness: u32,
    pub emission: u32,
    pub albedo: Option<Texture>,
    pub surface: Option<Texture>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SceneTexture, TextureColorSpace, TextureHandle};

    #[test]
    fn rejects_rgba_texture_payloads_that_do_not_match_the_extent() {
        let error = rgba8_texture(
            &Texture {
                size: [2, 1],
                bytes: vec![255; 7],
            },
            TextureColorSpace::Srgb,
        )
        .unwrap_err();

        assert!(error.to_string().contains("byte"));
    }

    #[test]
    fn converts_valid_rgba_texture_without_changing_pixels() {
        let source = Texture {
            size: [1, 1],
            bytes: vec![1, 2, 3, 4],
        };
        let SceneTexture::Texels { bytes, .. } =
            rgba8_texture(&source, TextureColorSpace::Linear).unwrap()
        else {
            panic!("RGBA8 texture is stored as texels");
        };
        assert_eq!(bytes.as_ref(), source.bytes);
    }

    #[test]
    fn creates_a_material_using_requested_channels_and_handles() {
        let result = material(
            &Material {
                rgb: 0x808080,
                roughness: 400_000,
                metalness: 200_000,
                emission: 0,
                albedo: None,
                surface: None,
            },
            TextureHandle::from_raw(0),
            None,
        )
        .unwrap();
        assert_eq!(result.albedo(), TextureHandle::from_raw(0));
        assert_eq!(result.roughness_micro(), 400_000);
        assert_eq!(result.metalness_micro(), 200_000);
    }
}
