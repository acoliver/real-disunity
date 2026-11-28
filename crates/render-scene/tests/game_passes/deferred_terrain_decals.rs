//! The deferred terrain game projecting the scene's decals onto its G-buffer through the stock
//! frame group: one decal that only the terrain receives, on the slope, with its own albedo,
//! roughness and metalness, compared with the stock forward frame pixel by pixel.
use super::deferred_terrain::{DeferredTerrain, Seen, Shared};
use super::fixture::{Rig, SIZE, sloped_terrain_scene, view};
use super::frame_diff::{difference, write_side_by_side};
use super::shadowed::effects_with;
use std::sync::Arc;
use worldrunner_render_plan::{
    MaterialHandle, RenderScene, SceneAlphaMode, SceneDecal, SceneDecalAxis,
    SceneDecalColorModifier, SceneDecalMapping, SceneDecalReceivers, SceneDecalWriteMask,
    SceneMaterial, SceneMaterialParts, SceneResources, SceneRotation, SceneTexture, SceneTransform,
    TexelFormat, TextureColorSpace, TextureHandle,
};
use worldrunner_render_scene::compositor::GamePasses;

/// Streaming refines over several frames, so the frames are compared after the last of them.
const FRAMES: usize = 3;

/// [`sloped_terrain_scene`] with one decal across the middle of the slope: a 2.4 m by 1.6 m
/// box, fading over its outer fifth, that projects a red-orange, rough-metal material straight
/// down onto the terrain and onto nothing else.
fn decal_scene() -> RenderScene {
    let base = sloped_terrain_scene();
    let mut textures = base.resources().textures().to_vec();
    let mut materials = base.resources().materials().to_vec();
    let albedo = TextureHandle::from_raw(u32::try_from(textures.len()).unwrap());
    textures.push(SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![204, 51, 26, 255].into(),
    });
    let material = MaterialHandle::from_raw(u32::try_from(materials.len()).unwrap());
    materials.push(
        SceneMaterial::new(SceneMaterialParts {
            albedo,
            normal: None,
            roughness_metallic: None,
            ambient_occlusion: None,
            self_illumination: None,
            roughness_micro: 300_000,
            metalness_micro: 600_000,
            alpha_mode: SceneAlphaMode::Opaque,
            double_sided: false,
        })
        .unwrap(),
    );
    let scene = base
        .with_resources(
            SceneResources::new(textures, materials).unwrap(),
            base.geometry().clone(),
            base.effects().cloned(),
        )
        .unwrap();
    scene
        .with_decals(vec![SceneDecal {
            priority: 0,
            transform: SceneTransform {
                position_millimeters: [0, 0, 600],
                rotation: SceneRotation::IDENTITY,
                scale_millionths: 1_000_000,
            },
            dimensions_millimeters: [2400, 1600, 2000],
            material,
            axis: SceneDecalAxis::Z,
            edge_fade_micro: 200_000,
            angle_cutoff_micro: 0,
            angle_fade_micro: 0,
            receivers: SceneDecalReceivers::TERRAIN,
            mapping: SceneDecalMapping::default(),
            color_modifier: SceneDecalColorModifier::default(),
            write_mask: SceneDecalWriteMask::ALL,
            alpha_test_cutoff_micro: None,
        }])
        .unwrap()
}

/// The last of `FRAMES` frames of `rig` under the sunlit effects, from straight above.
fn frames(rig: &mut Rig) -> Vec<[u8; 4]> {
    rig.light(&view(SIZE), &effects_with(None));
    let mut image = Vec::new();
    for _ in 0..FRAMES {
        image = rig.render().unwrap();
    }
    image
}

/// How many pixels of `image` differ from the same pixel of `undecaled`.
fn decaled_pixels(image: &[[u8; 4]], undecaled: &[[u8; 4]]) -> usize {
    image
        .iter()
        .zip(undecaled)
        .filter(|(pixel, plain)| pixel != plain)
        .count()
}

#[test]
fn the_game_projects_the_scene_decals_onto_its_g_buffer_as_the_stock_terrain_does() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = decal_scene();
    let mut plain = Rig::new(&sloped_terrain_scene(), SIZE, |_| {});
    let undecaled = frames(&mut plain);
    let mut stock = Rig::new(&scene, SIZE, |_| {});
    let stock_image = frames(&mut stock);
    let seen = Shared::default();
    let factory = Arc::new(DeferredTerrain::new(seen.clone()).with_decals());
    let mut game = Rig::new(&scene, SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    });
    let game_image = frames(&mut game);
    assert_eq!(
        game.gpu.statistics().passes.terrain.calls,
        0,
        "no stock terrain draw"
    );

    let found = difference(&stock_image, &game_image);
    let path = write_side_by_side("deferred_terrain_decals", &stock_image, &game_image);
    let decaled = decaled_pixels(&stock_image, &undecaled);
    println!(
        "deferred terrain decals: {decaled} pixels decaled; {} of {} pixels differ, by at most {} codes; stock | game | 8x difference in {}",
        found.differing,
        stock_image.len(),
        found.max,
        path.display()
    );
    // The view spans 8 m in 48 rows, 6 pixels a metre, so the 2.4 m by 1.6 m box covers about
    // 14 by 10 pixels of the slope.
    assert!(
        decaled >= 120,
        "the decal changes the stock terrain under it: {decaled} pixels"
    );
    let seen: Seen = std::mem::take(&mut *seen.lock().unwrap());
    assert!(
        seen.chunks.iter().all(|&chunks| chunks > 0),
        "{:?}",
        seen.chunks
    );
    assert_eq!(
        (found.differing, found.max),
        (0, 0),
        "the game's frame is the stock frame"
    );
}
