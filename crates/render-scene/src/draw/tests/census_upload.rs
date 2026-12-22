use super::*;
use worldrunner_render_plan::{
    SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights, SceneTint,
};

fn census_scene() -> RenderScene {
    let base = decals::source(false, false);
    let mut atmosphere = crate::sky::scene_tests::atmosphere(0);
    atmosphere.scattering = Some(worldrunner_render_plan::SceneScattering {
        observer_altitude_millimeters: None,
        compose_celestial: true,
        planet_radius_meters: 6_360_000,
        atmosphere_radius_meters: 6_420_000,
        molecular_scattering_pico_per_meter: [5_800_000, 13_500_000, 33_100_000],
        aerosol_scattering_pico_per_meter: [2_000_000; 3],
        molecular_height_meters: 8000,
        aerosol_height_meters: 1200,
        anisotropy_micro: 760_000,
        solar_radiance_micro: 20_000_000,
        sky_exposure_micro: 1_000_000,
        solar_diameter_microradians: 530_000,
        peak_radiance_micro: 100_000_000,
        model: worldrunner_render_plan::SceneScatteringModel::ElevationColumn20,
        lookup_rows: 128,
        format: worldrunner_render_plan::SceneScatteringFormat::Float16,
    });
    let effects = SceneEffects::new(effect_parts())
        .unwrap()
        .with_atmosphere(atmosphere)
        .unwrap();
    let lights = SceneLocalLights::new(vec![
        SceneLocalLight::new(SceneLocalLightParts {
            kind: SceneLocalLightKind::Point,
            position_millimeters: [0; 3],
            color: SceneTint::WHITE,
            intensity_micro: 1_000_000,
            range_millimeters: 1000,
            decay_micro: 1_000_000,
            specular_scale_micro: 1_000_000,
            layer_mask: u32::MAX,
        })
        .unwrap(),
    ])
    .unwrap();
    base.with_resources(
        base.resources().clone(),
        base.geometry().clone(),
        Some(effects),
    )
    .unwrap()
    .with_decals(vec![decals::decal()])
    .unwrap()
    .with_local_lights(lights)
    .unwrap()
}

#[test]
fn scene_upload_census_counts_sky_scattering_decals_and_local_lights() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = census_scene();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(crate::offscreen::OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let _gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let snapshot = context.submission().census().snapshot();
    let owners = snapshot.owners();
    for expected in [
        "sky parameters",
        "atmospheric column integrals",
        "decal volumes",
        "local light records and spatial bins",
    ] {
        assert!(
            owners.iter().any(|(owner, _)| owner == expected),
            "census owners {owners:?} do not include {expected}"
        );
    }
}
