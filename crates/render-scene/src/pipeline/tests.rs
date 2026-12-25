//! Behavioural claims about deriving pipeline state from governed materials.

use super::{MATERIAL_UNIFORM_BYTES, MaterialUniform, PipelineKey};
use crate::shader;
use std::collections::BTreeSet;
use worldrunner_render_plan::{SceneAlphaMode, SceneMaterial, SceneMaterialParts, TextureHandle};

const COMMON_CUTOFF_MICRO: u32 = 501_961;

/// A second authored cutoff, appearing on 57 slots.
const SECOND_CUTOFF_MICRO: u32 = 392_157;

fn material(alpha_mode: SceneAlphaMode, double_sided: bool) -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 1_000_000,
        alpha_mode,
        double_sided,
    })
    .expect("the fixture material carries in-range scalars")
}

#[test]
fn alpha_factor_validates_and_preserves_default_uniform_bytes() {
    let base = material(SceneAlphaMode::Opaque, false);
    assert_eq!(base.alpha_factor_micro(), 1_000_000);
    assert!(base.with_alpha_factor(1_000_001).is_err());
    assert!(base.with_alpha_factor(u32::MAX).is_err());
    let stock = MaterialUniform::from_material(&base).to_bytes();
    assert_eq!(&stock[320..336], &[0; 16]);
    let unit = base.with_alpha_factor(1_000_000).unwrap();
    assert_eq!(stock, MaterialUniform::from_material(&unit).to_bytes());
    for (micro, expected) in [(0, 0.0_f32), (500_000, 0.5)] {
        let material = base.with_alpha_factor(micro).unwrap();
        let bytes = MaterialUniform::from_material(&material).to_bytes();
        assert_eq!(&bytes[..320], &stock[..320]);
        assert_eq!(&bytes[328..], &stock[328..]);
        assert_eq!(&bytes[320..324], &expected.to_le_bytes());
        assert_eq!(&bytes[324..328], &1.0_f32.to_le_bytes());
    }
}

#[test]
fn the_cutoff_value_does_not_change_the_pipeline() {
    let common = PipelineKey::from_material(&material(
        SceneAlphaMode::Mask {
            cutoff_micro: COMMON_CUTOFF_MICRO,
        },
        true,
    ));
    let second = PipelineKey::from_material(&material(
        SceneAlphaMode::Mask {
            cutoff_micro: SECOND_CUTOFF_MICRO,
        },
        true,
    ));
    assert_eq!(common, second);
}

#[test]
fn an_opaque_material_reports_no_cutoff() {
    let uniform = MaterialUniform::from_material(&material(SceneAlphaMode::Opaque, false));
    assert_eq!(uniform.alpha_cutoff_micro, 0);
}

#[test]
fn every_reachable_material_maps_into_the_prebuilt_pipeline_set() {
    // Pipelines are built eagerly, so the set must be exhaustive: a material
    // that mapped outside it would fail at draw time, in the middle of a
    // frame, rather than at startup.
    let all: BTreeSet<PipelineKey> = PipelineKey::ALL.into_iter().collect();
    assert_eq!(
        all.len(),
        32,
        "the sampling, coverage and raster variants are distinct"
    );
    for double_sided in [false, true] {
        for alpha_mode in [
            SceneAlphaMode::Opaque,
            SceneAlphaMode::Mask {
                cutoff_micro: COMMON_CUTOFF_MICRO,
            },
        ] {
            let key = PipelineKey::from_material(&material(alpha_mode, double_sided));
            assert!(all.contains(&key), "{key:?} must be prebuilt");
        }
    }
}

#[test]
fn every_key_indexes_a_slot_of_its_own() {
    // Callers hold the four pipelines in an array built by mapping over `ALL`,
    // so this arithmetic and that order are two descriptions of one layout.
    // Nothing downstream can catch them parting: every pipeline accepts every
    // material's buffers, so a misindexed draw is not an error, just a wrong
    // picture.
    for (position, key) in PipelineKey::ALL.iter().enumerate() {
        assert_eq!(key.index(), position, "{key:?} must index its own slot");
    }

    let slots: BTreeSet<usize> = PipelineKey::ALL.iter().map(|key| key.index()).collect();
    assert_eq!(
        slots.len(),
        PipelineKey::ALL.len(),
        "no two states may collapse onto one slot"
    );
}

#[test]
fn a_material_declares_which_optional_channels_it_binds() {
    // An unbound texture slot samples as opaque black. Without a presence flag
    // an absent ambient-occlusion map would darken the surface to nothing,
    // which reads as a lighting bug rather than a missing texture.
    let bare = MaterialUniform::from_material(&material(SceneAlphaMode::Opaque, false));
    assert_eq!(bare.texture_flags, 0);

    let full = MaterialUniform::from_material(&fully_textured());
    assert_eq!(
        full.texture_flags,
        shader::FLAG_NORMAL
            | shader::FLAG_ROUGH_METAL
            | shader::FLAG_AMBIENT_OCCLUSION
            | shader::FLAG_SELF_ILLUMINATION
    );
}

#[test]
fn each_optional_channel_sets_only_its_own_flag() {
    let mut parts = bare_parts();
    parts.roughness_metallic = Some(TextureHandle::from_raw(7));
    let material = SceneMaterial::new(parts).expect("the fixture material is valid");
    let uniform = MaterialUniform::from_material(&material);
    assert_eq!(
        uniform.texture_flags,
        shader::FLAG_ROUGH_METAL,
        "binding one channel must not imply any other"
    );
}

#[test]
fn the_uniform_encodes_the_layout_the_shader_declares() {
    // The shader reads four 4-byte fields in this order. Encoding is by hand
    // because the workspace forbids unsafe, so nothing checks this but a test.
    let material = SceneMaterial::new(SceneMaterialParts {
        alpha_mode: SceneAlphaMode::Mask {
            cutoff_micro: COMMON_CUTOFF_MICRO,
        },
        roughness_micro: 250_000,
        metalness_micro: 500_000,
        ..bare_parts()
    })
    .expect("the fixture material is valid");
    let bytes = MaterialUniform::from_material(&material).to_bytes();
    assert_eq!(bytes.len(), MATERIAL_UNIFORM_BYTES);
    assert!(
        (f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) - 0.501_961).abs() < 1e-6,
        "the cutoff must arrive as a unit fraction, not micro units"
    );
    assert!((f32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) - 0.25).abs() < 1e-6);
    assert!((f32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) - 0.5).abs() < 1e-6);
    assert_eq!(
        u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
        0
    );
}

fn bare_parts() -> SceneMaterialParts {
    SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 1_000_000,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    }
}

fn fully_textured() -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        normal: Some(TextureHandle::from_raw(1)),
        roughness_metallic: Some(TextureHandle::from_raw(2)),
        ambient_occlusion: Some(TextureHandle::from_raw(3)),
        self_illumination: Some(TextureHandle::from_raw(4)),
        ..bare_parts()
    })
    .expect("the fixture material is valid")
}

#[test]
fn normal_parameters_are_validated_and_encoded_without_changing_stock_prefix() {
    use worldrunner_render_plan::{SceneNormalEncoding, SceneNormalY};
    let base = material(SceneAlphaMode::Opaque, false);
    assert_eq!(base.normal_encoding(), SceneNormalEncoding::TwoChannelXy);
    assert_eq!(base.normal_y(), SceneNormalY::Up);
    assert!(base.with_normal_scale(4_000_001).is_err());
    let stock = MaterialUniform::from_material(&base).to_bytes();
    for micro in [0, 1_000_000, 2_000_000, 4_000_000] {
        let changed = base
            .with_normal_scale(micro)
            .unwrap()
            .with_normal_encoding(SceneNormalEncoding::Rgb, SceneNormalY::Down);
        let bytes = MaterialUniform::from_material(&changed).to_bytes();
        assert_eq!(&bytes[..72], &stock[..72]);
        assert_eq!(&bytes[76..80], &3_u32.to_le_bytes());
        assert_eq!(
            &bytes[72..76],
            &f32::from(u16::try_from(micro / 1_000_000).unwrap()).to_le_bytes()
        );
    }
}

#[path = "coverage_tests.rs"]
mod coverage_tests;

#[test]
fn ordinary_flat_and_relief_materials_select_their_sampling_family() {
    use worldrunner_render_plan::{SceneImpostor, SceneImpostorLayout};
    for alpha in [
        SceneAlphaMode::Opaque,
        SceneAlphaMode::Mask {
            cutoff_micro: COMMON_CUTOFF_MICRO,
        },
    ] {
        let base = material(alpha, true);
        let atlas =
            SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [1, 1], 0, false).unwrap();
        let ordinary = PipelineKey::from_material(&base);
        let flat = PipelineKey::from_material(&base.with_impostor(atlas));
        let relief = PipelineKey::from_material(
            &base.with_impostor(atlas.with_relief(TextureHandle::from_raw(1), 100).unwrap()),
        );
        assert!(!ordinary.sampling.is_impostor());
        assert!(flat.sampling.is_impostor());
        assert!(relief.sampling.is_impostor());
        assert!(!flat.relief);
        assert!(relief.relief);
        assert_ne!(ordinary.index(), flat.index());
        assert_ne!(flat.index(), relief.index());
    }
}

#[test]
fn emission_color_uniform_reuses_padding_and_distinguishes_black_from_absent() {
    use worldrunner_render_plan::SceneEmissionColor;

    let base = material(SceneAlphaMode::Opaque, false);
    let neutral = MaterialUniform::from_material(&base).to_bytes();
    assert_eq!(neutral.len(), 576);
    assert_eq!(&neutral[12..16], &[0; 4]);
    assert_eq!(&neutral[500..512], &[0; 12]);
    for (micro, linear) in [
        ([9_161_128, 0, 0], [9.161_128_f32, 0.0, 0.0]),
        ([2_500_000, 625_000, 0], [2.5_f32, 0.625, 0.0]),
        ([0; 3], [0.0; 3]),
    ] {
        let colored = base.with_emission_color(SceneEmissionColor::new(micro).unwrap());
        let mut expected = neutral;
        expected[12..16].copy_from_slice(&16_u32.to_le_bytes());
        for (slot, value) in expected[500..512].chunks_exact_mut(4).zip(linear) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(
            MaterialUniform::from_material(&colored).to_bytes(),
            expected
        );
    }
}

#[test]
fn emission_color_presence_ignores_the_stray_texture_flag() {
    let mut uniform = MaterialUniform::from_material(&material(SceneAlphaMode::Opaque, false));
    uniform.texture_flags = shader::FLAG_SELF_ILLUMINATION;
    let neutral = uniform.to_bytes();
    assert_eq!(neutral.len(), 576);
    assert_eq!(&neutral[12..16], &[8, 0, 0, 0]);
    uniform.texture_flags |= shader::FLAG_EMISSION_COLOR;
    assert_eq!(uniform.to_bytes(), neutral);

    uniform.texture_flags &= !shader::FLAG_EMISSION_COLOR;
    uniform.emission_color =
        Some(worldrunner_render_plan::SceneEmissionColor::new([0; 3]).unwrap());
    let mut explicit_black = neutral;
    explicit_black[12] |= 16;
    assert_eq!(uniform.to_bytes(), explicit_black);
}

#[test]
fn emission_color_uniform_keeps_literal_selector_and_flag_words() {
    use worldrunner_render_plan::{
        SceneEmissionColor, SceneImpostor, SceneImpostorChannels, SceneImpostorLayout,
        SceneMaterialChannels, TextureChannel,
    };
    let atlas = SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [1, 1], 0, false)
        .unwrap()
        .with_channels(SceneImpostorChannels::RoughTranslucencyEmissionOcclusion)
        .with_material_channels(SceneMaterialChannels {
            roughness: TextureChannel::A,
            metalness: TextureChannel::R,
            ambient_occlusion: TextureChannel::B,
            self_illumination: TextureChannel::G,
        })
        .unwrap();
    let base = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: Some(TextureHandle::from_raw(1)),
        ambient_occlusion: Some(TextureHandle::from_raw(2)),
        self_illumination: Some(TextureHandle::from_raw(3)),
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .unwrap()
    .with_channels(SceneMaterialChannels {
        self_illumination: TextureChannel::A,
        ..SceneMaterialChannels::default()
    })
    .unwrap()
    .with_impostor(atlas);
    let colored =
        base.with_emission_color(SceneEmissionColor::new([2_500_000, 625_000, 1_000_000]).unwrap());
    let mesh_selectors = [0; 48];
    let packed_selectors = [
        [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        [255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    ]
    .concat();
    for (material, flags, emission_slot) in [
        (
            base,
            [14, 0, 0, 0],
            [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ),
        (
            colored,
            [30, 0, 0, 0],
            [3, 0, 0, 0, 0, 0, 32, 64, 0, 0, 32, 63, 0, 0, 128, 63],
        ),
    ] {
        let bytes = MaterialUniform::from_material(&material).to_bytes();
        assert_eq!(&bytes[12..16], &flags);
        assert_eq!(&bytes[448..496], &mesh_selectors);
        assert_eq!(&bytes[496..512], &emission_slot);
        assert_eq!(&bytes[512..576], &packed_selectors);
    }
}

#[test]
fn lambert_shading_sets_only_the_specular_disabled_bit() {
    use worldrunner_render_plan::SceneSurfaceShading;
    let base = material(SceneAlphaMode::Opaque, false);
    let stock = MaterialUniform::from_material(&base).to_bytes();
    let lambert = base.with_surface_shading(SceneSurfaceShading::LambertWithoutSpecular);
    let bytes = MaterialUniform::from_material(&lambert).to_bytes();
    let mut expected = stock;
    expected[12] = stock[12] | 32;
    assert_eq!(bytes, expected);
}

#[test]
fn specular_disabled_bit_is_owned_by_shading() {
    use worldrunner_render_plan::SceneSurfaceShading;
    let mut uniform = MaterialUniform::from_material(&material(SceneAlphaMode::Opaque, false));
    uniform.texture_flags = shader::FLAG_SELF_ILLUMINATION;
    let standard = uniform.to_bytes();
    assert_eq!(&standard[12..16], &[8, 0, 0, 0]);
    uniform.texture_flags |= shader::FLAG_SPECULAR_DISABLED;
    assert_eq!(uniform.to_bytes(), standard);

    uniform.texture_flags &= !shader::FLAG_SPECULAR_DISABLED;
    uniform.surface_shading = SceneSurfaceShading::LambertWithoutSpecular;
    let mut lambert = standard;
    lambert[12] |= 32;
    assert_eq!(uniform.to_bytes(), lambert);
}

#[test]
fn burley_shading_sets_only_the_burley_bit_and_owns_it() {
    use worldrunner_render_plan::SceneSurfaceShading;
    let base = material(SceneAlphaMode::Opaque, false);
    let stock = MaterialUniform::from_material(&base).to_bytes();
    let burley = base.with_surface_shading(SceneSurfaceShading::Burley);
    let bytes = MaterialUniform::from_material(&burley).to_bytes();
    let mut expected = stock;
    expected[12] = stock[12] | 128;
    assert_eq!(bytes, expected);
    assert_eq!(
        PipelineKey::from_material(&base),
        PipelineKey::from_material(&burley)
    );

    let mut uniform = MaterialUniform::from_material(&base);
    uniform.texture_flags = shader::FLAG_SELF_ILLUMINATION | shader::FLAG_BURLEY_DIFFUSE;
    assert_eq!(&uniform.to_bytes()[12..16], &[8, 0, 0, 0]);
    // Burley composes with a material's own specular level.
    let level = burley.with_specular_micro(320_000).unwrap();
    let flags = u32::from_le_bytes(
        MaterialUniform::from_material(&level).to_bytes()[12..16]
            .try_into()
            .unwrap(),
    );
    assert_eq!(
        flags,
        u32::from(stock[12])
            | shader::FLAG_BURLEY_DIFFUSE
            | shader::FLAG_DIELECTRIC_SPECULAR
            | (320_000 << shader::SPECULAR_SHIFT)
    );
}

#[test]
fn plain_lambert_shading_sets_only_the_lambert_bit_and_owns_it() {
    use worldrunner_render_plan::SceneSurfaceShading;
    let base = material(SceneAlphaMode::Opaque, false);
    let stock = MaterialUniform::from_material(&base).to_bytes();
    let lambert = base.with_surface_shading(SceneSurfaceShading::Lambert);
    let bytes = MaterialUniform::from_material(&lambert).to_bytes();
    let mut expected = stock;
    expected[13] = stock[13] | 1;
    assert_eq!(bytes, expected);
    assert_eq!(
        PipelineKey::from_material(&base),
        PipelineKey::from_material(&lambert)
    );

    let mut uniform = MaterialUniform::from_material(&base);
    uniform.texture_flags = shader::FLAG_SELF_ILLUMINATION | shader::FLAG_LAMBERT_DIFFUSE;
    assert_eq!(&uniform.to_bytes()[12..16], &[8, 0, 0, 0]);
    // Lambert composes with a material's own specular level.
    let level = lambert.with_specular_micro(320_000).unwrap();
    let flags = u32::from_le_bytes(
        MaterialUniform::from_material(&level).to_bytes()[12..16]
            .try_into()
            .unwrap(),
    );
    assert_eq!(
        flags,
        u32::from(stock[12])
            | (u32::from(stock[13]) << 8)
            | shader::FLAG_LAMBERT_DIFFUSE
            | shader::FLAG_DIELECTRIC_SPECULAR
            | (320_000 << shader::SPECULAR_SHIFT)
    );
}

#[test]
fn lambert_shading_keeps_the_pipeline_key() {
    use worldrunner_render_plan::SceneSurfaceShading;
    for alpha_mode in [
        SceneAlphaMode::Opaque,
        SceneAlphaMode::Mask {
            cutoff_micro: COMMON_CUTOFF_MICRO,
        },
        SceneAlphaMode::Blend(worldrunner_render_plan::SceneBlend::new(
            worldrunner_render_plan::SceneBlendKind::Straight,
        )),
    ] {
        for double_sided in [false, true] {
            let base = material(alpha_mode, double_sided);
            assert_eq!(
                PipelineKey::from_material(&base),
                PipelineKey::from_material(
                    &base.with_surface_shading(SceneSurfaceShading::LambertWithoutSpecular)
                ),
                "{alpha_mode:?} double_sided={double_sided}"
            );
        }
    }
}

#[test]
fn default_specular_keeps_the_stock_uniform_bytes() {
    let base = material(SceneAlphaMode::Opaque, false);
    let stock = MaterialUniform::from_material(&base).to_bytes();
    let explicit = base
        .with_specular_micro(worldrunner_render_plan::SceneMaterial::DEFAULT_SPECULAR_MICRO)
        .unwrap();
    assert_eq!(MaterialUniform::from_material(&explicit).to_bytes(), stock);
}

#[test]
fn specular_level_sets_its_bit_and_rides_above_the_texture_flags() {
    let base = material(SceneAlphaMode::Opaque, false);
    let stock = MaterialUniform::from_material(&base).to_bytes();
    let stock_flags = u32::from_le_bytes(stock[12..16].try_into().unwrap());
    for micro in [0_u32, 200_000, 320_000, 1_000_000] {
        let bytes =
            MaterialUniform::from_material(&base.with_specular_micro(micro).unwrap()).to_bytes();
        let mut expected = stock;
        let flags =
            stock_flags | shader::FLAG_DIELECTRIC_SPECULAR | (micro << shader::SPECULAR_SHIFT);
        expected[12..16].copy_from_slice(&flags.to_le_bytes());
        assert_eq!(bytes, expected, "specular {micro}");
        let read = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        assert_eq!(read >> shader::SPECULAR_SHIFT, micro);
    }
}

#[test]
fn specular_bits_are_owned_by_the_material_level() {
    let mut uniform = MaterialUniform::from_material(&material(SceneAlphaMode::Opaque, false));
    uniform.texture_flags = shader::FLAG_SELF_ILLUMINATION;
    let standard = uniform.to_bytes();
    uniform.texture_flags |= shader::FLAG_DIELECTRIC_SPECULAR | (123 << shader::SPECULAR_SHIFT);
    assert_eq!(uniform.to_bytes(), standard);
}

#[test]
fn specular_level_keeps_the_pipeline_key() {
    for alpha_mode in [
        SceneAlphaMode::Opaque,
        SceneAlphaMode::Blend(worldrunner_render_plan::SceneBlend::new(
            worldrunner_render_plan::SceneBlendKind::Straight,
        )),
    ] {
        let base = material(alpha_mode, false);
        assert_eq!(
            PipelineKey::from_material(&base),
            PipelineKey::from_material(&base.with_specular_micro(320_000).unwrap()),
            "{alpha_mode:?}"
        );
    }
}
