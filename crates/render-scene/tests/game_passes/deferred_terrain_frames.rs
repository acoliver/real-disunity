//! The deferred terrain game's frames against the stock forward frames of the same scene and
//! camera: the frames are compared pixel by pixel and written beside each other.
use super::deferred_terrain::{DeferredTerrain, Seen, Shared};
use super::fixture::{Rig, SIZE, sloped_terrain_scene, streamed_terrain_scene, view};
use super::frame_diff::{Difference, difference, write_side_by_side};
use super::shadowed::effects_with;
use std::sync::Arc;
use worldrunner_render_plan::{
    MaterialHandle, RenderScene, SceneAlphaMode, SceneAtmosphere, SceneCamera, SceneEffects,
    SceneFogDensity, SceneFogDensityPolicy, SceneGeometry, SceneHeightFog, SceneMaterial,
    SceneMaterialParts, SceneParts, SceneResources, SceneTerrain, SceneTerrainAppearance,
    SceneTerrainParts, SceneTerrainSurface, SceneTexture, TerrainLodPolicy, TerrainStreamingPolicy,
    TexelFormat, TextureColorSpace, TextureHandle,
};
use worldrunner_render_scene::compositor::{GamePasses, SampledMatch};
use worldrunner_render_scene::{CameraPose, SceneView, Viewport};

/// Renders three frames, so the streamed selection refines past its root, and returns the last.
fn three_frames(rig: &mut Rig) -> Vec<[u8; 4]> {
    let mut image = Vec::new();
    for _ in 0..3 {
        image = rig.render().unwrap();
    }
    image
}

/// How the game's frame of a scene compares with the stock frame, and what the game saw.
struct Compared {
    difference: Difference,
    game: Vec<[u8; 4]>,
}

/// Renders `scene` from `camera` under `effects`, once with the stock terrain and once with the
/// deferred terrain game, and compares the third frames.
fn compare(
    name: &str,
    scene: &RenderScene,
    (camera, effects): (&SceneView, &SceneEffects),
) -> Compared {
    let mut stock = Rig::new(scene, SIZE, |_| {});
    stock.light(camera, effects);
    let seen = Shared::default();
    let factory = Arc::new(DeferredTerrain::new(seen.clone()));
    let mut game = Rig::new(scene, SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    });
    game.light(camera, effects);
    let stock_image = three_frames(&mut stock);
    let game_image = three_frames(&mut game);
    assert_eq!(
        game.gpu.statistics().passes.terrain.calls,
        0,
        "{name}: no stock terrain draw"
    );
    let found = difference(&stock_image, &game_image);
    let path = write_side_by_side(name, &stock_image, &game_image);
    println!(
        "{name}: {} of {} pixels differ, by at most {} codes; stock | game | 8x difference in {}",
        found.differing,
        stock_image.len(),
        found.max,
        path.display()
    );
    let seen: Seen = std::mem::take(&mut *seen.lock().unwrap());
    assert!(
        seen.chunks.iter().all(|&chunks| chunks > 0),
        "{name}: {:?}",
        seen.chunks
    );
    assert_eq!(seen.lighting_builds, 1, "{name}: the lighting draw is kept");
    assert_eq!(seen.matches, vec![SampledMatch::Current; 2], "{name}");
    Compared {
        difference: found,
        game: game_image,
    }
}

/// Whether a pixel is lit: neither black nor clipped white.
fn lit(pixel: [u8; 4]) -> bool {
    pixel[..3].iter().any(|&code| code > 0) && pixel[..3].iter().any(|&code| code < 255)
}

fn assert_identical(compared: &Compared) {
    let found = &compared.difference;
    assert_eq!(
        (found.differing, found.max),
        (0, 0),
        "the game's frame is the stock frame"
    );
}

#[test]
fn the_game_lights_the_lent_terrain_from_its_own_g_buffer_as_the_stock_pass_does() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let compared = compare(
        "deferred_terrain",
        &streamed_terrain_scene(),
        (&view(SIZE), &effects_with(None)),
    );
    let centre = Rig::pixel(&compared.game, SIZE[0] as usize / 2, SIZE[1] as usize / 2);
    assert!(lit(centre), "the terrain is lit: {centre:?}");
    assert_identical(&compared);
}

/// From the south-west and above, looking down onto the slope, which rises east, so the depth
/// of the terrain differs from pixel to pixel.
fn oblique(size: [u32; 2]) -> SceneView {
    SceneView::new(
        CameraPose {
            eye_millimeters: [-3_000, -4_500, 3_500],
            target_millimeters: [0, 0, 600],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 20_000,
        },
        Viewport {
            width: size[0],
            height: size[1],
        },
    )
    .unwrap()
}

/// The shadowed fixture's sun and ambient with a height fog thick enough that the colour of
/// each terrain pixel depends on its distance from the camera and its height, so the lighting
/// pass's position rebuilt from depth shows in every pixel.
fn fogged() -> SceneEffects {
    effects_with(None)
        .with_atmosphere(SceneAtmosphere {
            celestial_composition: worldrunner_render_plan::SceneCelestialComposition::Inherit,
            celestial_exposure_micro: None,
            background_depth_policy:
                worldrunner_render_plan::SceneBackgroundDepthPolicy::ConstantDistance,
            scattering: None,
            horizon_radiance_micro: [200_000; 3],
            zenith_radiance_micro: [200_000; 3],
            gradient_exponent_micro: 1_000_000,
            sun_angular_radius_millidegrees: 0,
            fog: Some(SceneHeightFog {
                density_policy: SceneFogDensityPolicy::BeyondStart,
                density: SceneFogDensity::new(0.15).unwrap(),
                falloff_micro_per_meter: 400_000,
                base_height_millimeters: 0,
                start_distance_millimeters: 0,
                radiance_micro: [600_000, 700_000, 900_000],
            }),
            discs: vec![],
            meshes: vec![],
            background_distance_millimeters: 1_000_000,
        })
        .unwrap()
}

#[test]
fn the_game_lights_a_fogged_slope_under_a_perspective_camera_as_the_stock_pass_does() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let compared = compare(
        "deferred_terrain_slope",
        &sloped_terrain_scene(),
        (&oblique(SIZE), &fogged()),
    );
    let shades: std::collections::BTreeSet<[u8; 4]> = compared
        .game
        .iter()
        .copied()
        .filter(|pixel| lit(*pixel))
        .collect();
    assert!(
        shades.len() >= 16,
        "the fog varies the terrain from pixel to pixel: {} shades",
        shades.len()
    );
    assert_identical(&compared);
}

/// A 4×4 linear map whose texel at column `x`, row `y` is `texel(x, y)`.
fn map(texel: impl Fn(u8, u8) -> [u8; 4]) -> SceneTexture {
    let bytes: Vec<u8> = (0..4)
        .flat_map(|y| (0..4).map(move |x| (x, y)))
        .flat_map(|(x, y)| texel(x, y))
        .collect();
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 4,
        height: 4,
        mips: 1,
        bytes: bytes.into(),
    }
}

/// A material of the maps at `first`, `first + 1` and `first + 2`.
fn mapped_material(first: u32) -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(first),
        normal: Some(TextureHandle::from_raw(first + 1)),
        roughness_metallic: Some(TextureHandle::from_raw(first + 2)),
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .unwrap()
}

/// [`sloped_terrain_scene`]'s slope with two surfaces, split along the diagonal from the
/// south-east to the north-west corner. Each has its own albedo, normal and roughness-metalness
/// maps with a pattern across their 4×4 texels; the second is tinted, rotated by 30 degrees and
/// blurred over 400 mm into the first.
fn two_surface_scene() -> RenderScene {
    let textures = vec![
        map(|x, y| [200 - 30 * x, 150 + 20 * y, 90, 255]),
        map(|x, y| [128 + 20 * x, 128 - 15 * y, 255, 255]),
        map(|x, y| [0, 120 + 30 * x, 20 * y, 255]),
        map(|x, y| [70 + 40 * ((x + y) % 2), 140, 200 - 25 * y, 255]),
        map(|x, y| [128 - 18 * y, 128 + 22 * x, 255, 255]),
        map(|x, y| [0, 230 - 35 * y, 40 * x, 255]),
    ];
    let surfaces = vec![
        SceneTerrainSurface::new(MaterialHandle::from_raw(0), SceneTerrainAppearance::NEUTRAL),
        SceneTerrainSurface::new(
            MaterialHandle::from_raw(1),
            SceneTerrainAppearance {
                layered: None,
                blur_radius_millimeters: 400,
                tint_percent: [90, 100, 120],
                rotation_arcminutes: 1_800,
            },
        ),
    ];
    let terrain = SceneTerrain::new(SceneTerrainParts {
        columns: 5,
        rows: 5,
        origin_east_millimeters: -2000,
        origin_north_millimeters: -2000,
        sample_spacing_millimeters: 1000,
        heights_millimeters: (0..25).map(|sample| (sample % 5) * 300).collect(),
        surface_indices: (0..25)
            .map(|sample| u8::from(sample % 5 + sample / 5 >= 5))
            .collect(),
        surfaces,
        lod_policy: TerrainLodPolicy::FullResolution,
    })
    .unwrap()
    .with_streaming_policy(Some(TerrainStreamingPolicy::new(2, 9, 4, 1000).unwrap()));
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, vec![mapped_material(0), mapped_material(3)])
            .unwrap(),
        geometry: SceneGeometry::new(Vec::new(), Vec::new()).unwrap(),
        terrain: Some(terrain),
        effects: None,
    })
    .unwrap()
}

#[test]
fn the_game_blends_two_mapped_surfaces_as_the_stock_terrain_does() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let compared = compare(
        "deferred_terrain_surfaces",
        &two_surface_scene(),
        (&oblique(SIZE), &effects_with(None)),
    );
    let shades: std::collections::BTreeSet<[u8; 4]> = compared
        .game
        .iter()
        .copied()
        .filter(|pixel| lit(*pixel))
        .collect();
    assert!(
        shades.len() >= 64,
        "the maps and the blend vary the terrain from pixel to pixel: {} shades",
        shades.len()
    );
    assert_identical(&compared);
}
