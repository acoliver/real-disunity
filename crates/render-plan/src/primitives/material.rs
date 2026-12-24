use super::{Material, Texture};
use crate::{
    SceneAlphaMode, SceneEmissionColor, SceneMaterial, SceneMaterialParts, SceneResources,
    SceneTexture, SceneValidationError, TexelFormat, TextureColorSpace, TextureHandle,
};

/// Validates and copies an RGBA8 image as a scene texture.
pub fn rgba8_texture(
    source: &Texture,
    color_space: TextureColorSpace,
) -> Result<SceneTexture, SceneValidationError> {
    let texture = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space,
        width: source.size[0],
        height: source.size[1],
        mips: 1,
        bytes: source.bytes.clone().into_boxed_slice(),
    };
    texture.validate()?;
    Ok(texture)
}

/// Builds a renderer material from public PBR channels and resident texture handles.
pub fn material(
    source: &Material,
    albedo: TextureHandle,
    surface: Option<TextureHandle>,
) -> Result<SceneMaterial, SceneValidationError> {
    if source.rgb > 0x00ff_ffff {
        return Err(SceneValidationError::UnsupportedInput {
            part: "material rgb must be 0xRRGGBB",
        });
    }
    let mut result = SceneMaterial::new(SceneMaterialParts {
        albedo,
        normal: None,
        roughness_metallic: surface,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: source.roughness,
        metalness_micro: source.metalness,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })?;
    if source.emission != 0 {
        result = result.with_emission_color(SceneEmissionColor::new(emission_color(source))?);
    }
    Ok(result)
}

fn emission_color(source: &Material) -> [u32; 3] {
    let color = [
        (source.rgb >> 16) & 255,
        (source.rgb >> 8) & 255,
        source.rgb & 255,
    ];
    let linear = color.map(|channel| {
        let srgb = f64::from(channel) / 255.0;
        let linear = if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        };
        linear * f64::from(source.emission)
    });
    glam::DVec3::from_array(linear)
        .round()
        .as_uvec3()
        .to_array()
}

/// Builds the shared texture and material tables in the caller's index order.
pub fn resources(sources: &[Material]) -> Result<SceneResources, SceneValidationError> {
    let mut textures = Vec::new();
    let mut materials = Vec::with_capacity(sources.len());
    for source in sources {
        let [_, r, g, b] = source.rgb.to_be_bytes();
        let solid = Texture {
            size: [1, 1],
            bytes: vec![r, g, b, 255],
        };
        let mut register = |image: &Texture, space| {
            let index = u32::try_from(textures.len()).map_err(|_| {
                SceneValidationError::UnsupportedInput {
                    part: "too many textures",
                }
            })?;
            textures.push(rgba8_texture(image, space)?);
            Ok::<_, SceneValidationError>(TextureHandle::from_raw(index))
        };
        let albedo = register(
            source.albedo.as_ref().unwrap_or(&solid),
            TextureColorSpace::Srgb,
        )?;
        let surface = source
            .surface
            .as_ref()
            .map(|image| register(image, TextureColorSpace::Linear))
            .transpose()?;
        materials.push(material(source, albedo, surface)?);
    }
    SceneResources::new(textures, materials)
}
