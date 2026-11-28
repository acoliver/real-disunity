//! The deferred terrain game's frames against the stock forward frames of the same scene and
//! camera: the frames are compared pixel by pixel and written beside each other.
use super::deferred_terrain::{DeferredTerrain, Seen, Shared};
use super::fixture::{Rig, SIZE, sloped_terrain_scene, streamed_terrain_scene, view};
use super::frame_diff::{Difference, difference, write_side_by_side};
use super::shadowed::effects_with;
use std::sync::Arc;
use worldrunner_render_plan::{
    RenderScene, SceneAtmosphere, SceneCamera, SceneEffects, SceneFogDensity,
    SceneFogDensityPolicy, SceneHeightFog,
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
    let factory = Arc::new(DeferredTerrain::for_scene(scene, seen.clone()));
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
