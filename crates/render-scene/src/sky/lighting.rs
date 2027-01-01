//! Celestial contribution selections specialize the existing material pipeline.
use crate::shader::rewrite::ShaderRewrite;
use worldrunner_render_plan::SceneCelestialLighting;

const NAMES: [&str; 3] = [
    "CELESTIAL_DIRECT_DIFFUSE",
    "CELESTIAL_ENVIRONMENT",
    "CELESTIAL_EMISSION",
];

/// How a celestial body's colour is composed, chosen by the scene's lighting model.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Composition {
    pub physical: bool,
    pub separate: bool,
    pub object_exposure: bool,
}

/// The specular options and winding the celestial bodies of one frame draw with.
#[derive(Clone, Copy)]
pub(crate) struct Raster {
    pub options: [u32; 7],
    pub front_face: wgpu::FrontFace,
}

pub(crate) fn constants(
    options: [u32; 7],
    lighting: SceneCelestialLighting,
) -> Vec<(&'static str, f64)> {
    let mut constants = crate::renderer::specular_constants(options).to_vec();
    if lighting != SceneCelestialLighting::NEUTRAL {
        constants.extend(
            NAMES
                .into_iter()
                .zip(lighting.contributions_micro())
                .map(|(name, value)| (name, f64::from(value) / 1e6)),
        );
    }
    constants
}

pub(crate) fn source(source: String, lighting: SceneCelestialLighting) -> String {
    if lighting == SceneCelestialLighting::NEUTRAL {
        return source;
    }
    let replacements = [
        (
            "let diffuse = scene_direct_diffuse(diffuse_colour, fresnel, diffuse_model, vec4<f32>(normal_dot_view, normal_dot_light, view_dot_half, clamp(roughness_in, 0.0, 1.0)));",
            "let diffuse = scene_direct_diffuse(diffuse_colour, fresnel, diffuse_model, vec4<f32>(normal_dot_view, normal_dot_light, view_dot_half, clamp(roughness_in, 0.0, 1.0))) * CELESTIAL_DIRECT_DIFFUSE;",
            1,
        ),
        (
            "let irradiance = scene_diffuse_environment(normal, frame.ambient_ground.rgb, frame.ambient_sky.rgb);",
            "let irradiance = scene_diffuse_environment(normal, frame.ambient_ground.rgb, frame.ambient_sky.rgb) * CELESTIAL_ENVIRONMENT;",
            1,
        ),
        (
            "let lambert_brdf = scene_lambert_brdf(lambert_colour);",
            "let lambert_brdf = scene_lambert_brdf(lambert_colour) * CELESTIAL_DIRECT_DIFFUSE;",
            1,
        ),
        (
            "let lambert_irradiance = scene_diffuse_environment(normal, frame.ambient_ground.rgb, frame.ambient_sky.rgb);",
            "let lambert_irradiance = scene_diffuse_environment(normal, frame.ambient_ground.rgb, frame.ambient_sky.rgb) * CELESTIAL_ENVIRONMENT;",
            1,
        ),
        (
            "colour += scene_emission_radiance(albedo_sample.rgb, emission, packed_emission);",
            "colour += scene_emission_radiance(albedo_sample.rgb, emission, packed_emission) * CELESTIAL_EMISSION;",
            2,
        ),
    ];
    let mut source = source;
    for (old, new, count) in replacements {
        source = source.anchored("sky::lighting::source", count, old, new);
    }
    for name in NAMES {
        source.push_str("\noverride ");
        source.push_str(name);
        source.push_str(": f32 = 1.0;\n");
    }
    source
}

pub(crate) fn composition_source(source: String, composition: Composition) -> String {
    let Composition {
        physical,
        separate,
        object_exposure,
    } = composition;
    if separate {
        source.anchored("sky::lighting::composition_source", 2, "return vec4<f32>(apply_exposure(apply_height_fog(colour, input.world_position)), albedo_sample.a);",
            "return vec4<f32>(scene_limit_hdr_colour(colour * scene_surface_transmission(input.world_position) * albedo_sample.a), albedo_sample.a);")
    } else if physical {
        source.anchored("sky::lighting::composition_source", 2, "return vec4<f32>(apply_exposure(apply_height_fog(colour, input.world_position)), albedo_sample.a);",
            "return vec4<f32>(scene_limit_hdr_colour(colour), albedo_sample.a);")
    } else if object_exposure {
        source.anchored("sky::lighting::composition_source", 2, "return vec4<f32>(apply_exposure(apply_height_fog(colour, input.world_position)), albedo_sample.a);",
            "return vec4<f32>(scene_limit_hdr_colour(apply_height_fog(colour, input.world_position)), albedo_sample.a);")
    } else {
        source
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_source_and_constants_are_identical() {
        let original = crate::shader::ENVIRONMENT_WGSL.to_owned();
        assert_eq!(
            source(original.clone(), SceneCelestialLighting::NEUTRAL),
            original
        );
        assert_eq!(
            constants([0; 7], SceneCelestialLighting::NEUTRAL),
            crate::renderer::specular_constants([0; 7])
        );
    }
    #[test]
    fn selected_contributions_validate_as_wgsl() {
        let lighting = SceneCelestialLighting::new(500_000, 2_000_000, 3_000_000).unwrap();
        let modified = source(crate::shader::ENVIRONMENT_WGSL.to_owned(), lighting);
        assert_eq!(
            modified
                .matches("colour += scene_emission_radiance(albedo_sample.rgb, emission, packed_emission) * CELESTIAL_EMISSION;")
                .count(),
            2,
        );
        assert_eq!(
            modified
                .matches("let lambert_brdf = scene_lambert_brdf(lambert_colour) * CELESTIAL_DIRECT_DIFFUSE;")
                .count(),
            1,
        );
        assert_eq!(
            modified
                .matches("let lambert_irradiance = scene_diffuse_environment(normal, frame.ambient_ground.rgb, frame.ambient_sky.rgb) * CELESTIAL_ENVIRONMENT;")
                .count(),
            1,
        );
        // The stock and Lambert uses of each scale, plus its override declaration.
        assert_eq!(modified.matches("CELESTIAL_DIRECT_DIFFUSE").count(), 3);
        assert_eq!(modified.matches("CELESTIAL_ENVIRONMENT").count(), 3);
        let module = naga::front::wgsl::parse_str(&modified).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
        assert_eq!(
            &constants([0; 7], lighting)[7..],
            &[(NAMES[0], 0.5), (NAMES[1], 2.0), (NAMES[2], 3.0)]
        );
    }
}
