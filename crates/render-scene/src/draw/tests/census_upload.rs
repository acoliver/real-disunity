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

/// The bytes the census counts under `owner`.
fn owner_bytes(census: &worldrunner_render_gpu::census::MemoryCensus, owner: &str) -> u64 {
    census
        .snapshot()
        .owners()
        .iter()
        .filter(|(name, _)| name == owner)
        .map(|(_, bytes)| bytes)
        .sum()
}

fn posed_gpu(context: &crate::device::GpuContext) -> SceneGpu {
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(crate::offscreen::OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    upload_scene(
        context.device(),
        context.submission(),
        &skinning::posed(0),
        &pipelines,
    )
    .unwrap()
}

#[test]
fn the_skin_palette_is_counted_until_the_scene_drops() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census();
    let before = owner_bytes(census, "scene skin palette");
    let gpu = posed_gpu(&context);
    let bytes = gpu.objects.skin_palette().unwrap().size();
    assert_eq!(owner_bytes(census, "scene skin palette") - before, bytes);
    drop(gpu);
    assert_eq!(owner_bytes(census, "scene skin palette"), before);
}

#[test]
fn a_lent_skin_palette_is_counted_until_the_last_holder_drops() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census();
    let before = owner_bytes(census, "scene skin palette");
    let gpu = posed_gpu(&context);
    let bytes = gpu.objects.skin_palette().unwrap().size();
    let lent = gpu.game_meshes();
    drop(gpu);
    assert_eq!(owner_bytes(census, "scene skin palette") - before, bytes);
    drop(lent);
    assert_eq!(owner_bytes(census, "scene skin palette"), before);
}

fn decal_gpu(context: &crate::device::GpuContext) -> SceneGpu {
    gpu_with_decals(context, vec![decals::decal()])
}

fn gpu_with_decals(
    context: &crate::device::GpuContext,
    placements: Vec<worldrunner_render_plan::SceneDecal>,
) -> SceneGpu {
    let scene = decals::source(false, false)
        .with_decals(placements)
        .unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(crate::offscreen::OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap()
}

#[test]
fn decal_channel_arrays_are_counted_until_the_scene_drops() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census();
    let arrays =
        || ["decal shape array", "empty decal array"].map(|owner| owner_bytes(census, owner));
    let before = arrays();
    // The array every frame slot binds until its first draw with a decal.
    let undecorated = gpu_with_decals(&context, Vec::new());
    let startup = arrays();
    drop(undecorated);
    assert_eq!(arrays(), before);

    let gpu = decal_gpu(&context);
    let uploaded = arrays();
    let expected: u64 = gpu
        .decals
        .palette_textures()
        .iter()
        .map(worldrunner_render_gpu::census::texture_bytes)
        .sum();
    assert!(
        uploaded[0] > startup[0],
        "the decal's shape array is counted at upload"
    );
    assert_eq!(
        uploaded.iter().sum::<u64>() - startup.iter().sum::<u64>(),
        expected
    );
    gpu.decals.prepare(&frame_from(pose()), &gpu.frame_buffer);
    assert_eq!(arrays(), uploaded, "drawing a decal allocates no array");
    drop(gpu);
    assert_eq!(arrays(), before);
}

#[test]
fn the_buffers_of_the_empty_decal_groups_are_counted_until_the_scene_drops() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census();
    let before = owner_bytes(census, "previous frame");
    let gpu = decal_gpu(&context);
    // Each frame slot has one previous-frame block for its decals and one in its empty group.
    let expected = 2 * gpu.frame_slots.len() * crate::frame::temporal::PREVIOUS_FRAME_BYTES;
    assert_eq!(
        owner_bytes(census, "previous frame") - before,
        expected as u64
    );
    drop(gpu);
    assert_eq!(owner_bytes(census, "previous frame"), before);
}

#[test]
fn refusing_decal_shape_array_replacement_preserves_the_previous_state() {
    use worldrunner_render_gpu::{census::ResourceClass, texture::UploadError};

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = decals::source(false, false);
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(crate::offscreen::OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let census = context.submission().census();
    let before = census.snapshot();
    let previous = gpu.decals.placements();
    census.set_capacity(u64::try_from(before.total()).unwrap());

    let refused = gpu.decals.replace(vec![(77, decals::decal())]);
    assert!(matches!(
        refused,
        Err(DrawError::Upload(UploadError::Memory(refusal)))
            if refusal.owner == "decal shape array"
                && refusal.class == ResourceClass::Texture
                && refusal.bytes == 4
                && refusal.free == 0
    ));
    assert_eq!(gpu.decals.placements(), previous);
    assert_eq!(census.snapshot(), before);
}

#[test]
fn full_scene_material_uniforms_refuse_before_any_upload() {
    use worldrunner_render_gpu::census::ResourceClass;

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = decals::source(false, false);
    let prepared = super::super::PreparedScene::new(&scene).unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(crate::offscreen::OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let census = context.submission().census();
    let before = census.snapshot();
    let resident = prepared
        .resident_allocations()
        .merged()
        .gpu_bytes(&context.device().limits())
        .unwrap();
    let material_count = u64::try_from(scene.resources().materials().len()).unwrap();
    assert!(material_count > 0);
    let material_uniforms =
        material_count * u64::try_from(crate::pipeline::MATERIAL_UNIFORM_BYTES).unwrap();
    let requested = resident + material_uniforms;
    census.set_capacity(u64::try_from(before.total()).unwrap() + requested - 1);

    let refusal = match SceneGpu::upload(
        context.device(),
        context.submission(),
        prepared,
        &pipelines,
        None,
    ) {
        Err(DrawError::Memory(refusal)) => refusal,
        Err(error) => panic!("expected a memory refusal, got {error:?}"),
        Ok(_) => panic!("a scene one byte over the free room was uploaded"),
    };

    assert_eq!(refusal.owner, "scene upload");
    assert_eq!(refusal.class, ResourceClass::Mesh);
    assert_eq!((refusal.bytes, refusal.free), (requested, requested - 1));
    assert_eq!(census.snapshot(), before);
}
