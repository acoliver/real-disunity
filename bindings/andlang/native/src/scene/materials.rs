use std::collections::{BTreeSet, HashMap};

use crate::Shape;
use worldrunner::scene::plan::{
    MaterialHandle, SceneAlphaMode, SceneEmissionColor, SceneMaterial, SceneMaterialParts,
    SceneResources, SceneTexture, TexelFormat, TextureColorSpace, TextureHandle,
};

const MARBLE_SIZE: u32 = 128;
const FULL_CIRCLE: f64 = std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct MaterialKey {
    rgb: u32,
    finish: i32,
}

impl MaterialKey {
    pub fn for_shape(shape: &Shape) -> Self {
        Self {
            rgb: shape.rgb,
            finish: shape.finish,
        }
    }
}

pub(super) struct MaterialCatalog {
    pub resources: SceneResources,
    pub handles: HashMap<MaterialKey, MaterialHandle>,
}

pub(super) fn build(shapes: &[Shape]) -> Result<MaterialCatalog, String> {
    let keys: BTreeSet<_> = shapes.iter().map(MaterialKey::for_shape).collect();
    let mut textures = Vec::with_capacity(keys.len());
    let mut materials = Vec::with_capacity(keys.len());
    let mut handles = HashMap::with_capacity(keys.len());
    for key in keys {
        validate_key(key)?;
        let albedo_index = table_index(textures.len(), "texture")?;
        let material_index = table_index(materials.len(), "material")?;
        let albedo = TextureHandle::from_raw(albedo_index);
        textures.push(albedo_texture(key));
        let roughness_metallic = if key.finish == 3 {
            let surface_index = table_index(textures.len(), "texture")?;
            textures.push(marble_surface_texture());
            Some(TextureHandle::from_raw(surface_index))
        } else {
            None
        };
        materials.push(material(key, albedo, roughness_metallic)?);
        handles.insert(key, MaterialHandle::from_raw(material_index));
    }
    let resources = SceneResources::new(textures, materials).map_err(|error| error.to_string())?;
    Ok(MaterialCatalog { resources, handles })
}

fn validate_key(key: MaterialKey) -> Result<(), String> {
    if key.rgb > 0x00ff_ffff {
        return Err(format!("sRGB color {:#x} exceeds 0xRRGGBB", key.rgb));
    }
    if !(0..=4).contains(&key.finish) {
        return Err(format!("unknown material finish {}", key.finish));
    }
    Ok(())
}

fn table_index(index: usize, name: &str) -> Result<u32, String> {
    u32::try_from(index).map_err(|_| format!("too many scene {name} resources"))
}

fn albedo_texture(key: MaterialKey) -> SceneTexture {
    let size = if key.finish == 3 { MARBLE_SIZE } else { 1 };
    let mut bytes = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let color = if key.finish == 3 {
                marble_color(key.rgb, x, y, size)
            } else {
                color_channels(key.rgb)
            };
            bytes.extend_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: size,
        height: size,
        mips: 1,
        bytes: bytes.into_boxed_slice(),
    }
}

fn color_channels(rgb: u32) -> [u8; 3] {
    [
        ((rgb >> 16) & 255) as u8,
        ((rgb >> 8) & 255) as u8,
        (rgb & 255) as u8,
    ]
}

fn marble_pattern(u: f64, v: f64) -> (f64, f64) {
    let warp = (FULL_CIRCLE * (u * 2.0 + v * 3.0)).sin() * 0.16
        + (FULL_CIRCLE * (u * 3.0 - v * 2.0)).sin() * 0.06;
    let strata = u * 2.0 + v * 4.0 + warp;
    let vein = (-((FULL_CIRCLE * strata).sin().abs()) * 16.0).exp();
    let cloud = 0.5 + (FULL_CIRCLE * (u + v * 2.0)).sin() * 0.2;
    (vein, cloud)
}

fn marble_color(rgb: u32, x: u32, y: u32, size: u32) -> [u8; 3] {
    let u = f64::from(x) / f64::from(size);
    let v = f64::from(y) / f64::from(size);
    let (vein, cloud) = marble_pattern(u, v);
    let grain = ((u * 83.0 + v * 47.0).sin() + (u * 31.0 - v * 67.0).cos()) * 0.004;
    let shade = 0.88 + cloud * 0.22 + grain;
    color_channels(rgb).map(|channel| {
        let base = f64::from(channel);
        let pale_vein = base + (255.0 - base) * 0.22;
        (base * shade + (pale_vein - base) * vein * shade)
            .round()
            .clamp(0.0, 255.0) as u8
    })
}

fn marble_surface_texture() -> SceneTexture {
    let mut bytes = Vec::with_capacity((MARBLE_SIZE * MARBLE_SIZE * 4) as usize);
    for y in 0..MARBLE_SIZE {
        for x in 0..MARBLE_SIZE {
            let u = f64::from(x) / f64::from(MARBLE_SIZE);
            let v = f64::from(y) / f64::from(MARBLE_SIZE);
            let (vein, cloud) = marble_pattern(u, v);
            let roughness = (0.88 + cloud * 0.16 + vein * 0.12) * 255.0;
            bytes.extend_from_slice(&[255, roughness.round().clamp(0.0, 255.0) as u8, 0, 255]);
        }
    }
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: MARBLE_SIZE,
        height: MARBLE_SIZE,
        mips: 1,
        bytes: bytes.into_boxed_slice(),
    }
}

fn material(
    key: MaterialKey,
    albedo: TextureHandle,
    roughness_metallic: Option<TextureHandle>,
) -> Result<SceneMaterial, String> {
    let (roughness, metalness) = match key.finish {
        0 => (820_000, 0),
        1 => (360_000, 0),
        2 => (320_000, 720_000),
        3 => (300_000, 0),
        4 => (380_000, 0),
        _ => unreachable!("finish is validated before material construction"),
    };
    let parts = SceneMaterialParts {
        albedo,
        normal: None,
        roughness_metallic,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: roughness,
        metalness_micro: metalness,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    };
    let material = SceneMaterial::new(parts).map_err(|error| error.to_string())?;
    if key.finish == 4 {
        let emission =
            SceneEmissionColor::new(emission_color(key.rgb)).map_err(|error| error.to_string())?;
        return Ok(material.with_emission_color(emission));
    }
    Ok(material)
}

fn emission_color(rgb: u32) -> [u32; 3] {
    color_channels(rgb).map(|channel| {
        let srgb = f64::from(channel) / 255.0;
        let linear = if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        };
        (linear * 1_450_000.0).round() as u32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marble_veins_are_visibly_lighter_than_the_base_color() {
        let base = color_channels(0x124020);
        let brightest_green = (0..MARBLE_SIZE)
            .flat_map(|y| {
                (0..MARBLE_SIZE).map(move |x| marble_color(0x124020, x, y, MARBLE_SIZE)[1])
            })
            .max()
            .unwrap();

        assert!(
            f64::from(brightest_green) >= f64::from(base[1]) * 1.3,
            "marble veining should lift the base color into visible light veins"
        );
    }

    #[test]
    fn marble_surface_map_varies_roughness_without_metallic_response() {
        let SceneTexture::Texels { bytes, .. } = marble_surface_texture() else {
            panic!("generated marble surface is a texel texture");
        };
        let roughness = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[1])
            .collect::<BTreeSet<_>>();

        assert!(
            roughness.len() >= 16,
            "marble roughness should vary across the surface"
        );
        assert!(
            bytes.as_chunks::<4>().0.iter().all(|pixel| pixel[2] == 0),
            "stone should remain dielectric"
        );
    }

    #[test]
    fn metallic_finish_keeps_a_satin_reflection_response() {
        let material = material(
            MaterialKey {
                rgb: 0xb08d57,
                finish: 2,
            },
            TextureHandle::from_raw(0),
            None,
        )
        .unwrap();

        assert!((300_000..=350_000).contains(&material.roughness_micro()));
        assert!((650_000..=800_000).contains(&material.metalness_micro()));
    }
}
