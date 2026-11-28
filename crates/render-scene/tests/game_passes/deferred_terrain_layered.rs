//! The deferred terrain game on a terrain whose surfaces are composed from layered sources
//! instead of palette arrays: two layers with their own albedo-metallic, normal-roughness and
//! height maps, split by a type grid with bilinear splats. The game shades its G-buffer with the
//! material WGSL the frame lends, which composes the layers as the stock terrain does, and the
//! frame is compared with the stock forward frame pixel by pixel. The same layers baked into
//! material pages are compared the same way, shaded from the pages the frame lends.
use super::deferred_terrain::{DeferredTerrain, Seen, Shared};
use super::fixture::{Rig, SIZE};
use super::frame_diff::{difference, write_side_by_side};
use super::shadowed::effects_with;
use std::sync::Arc;
use worldrunner_render_plan::{
    MaterialHandle, RenderScene, SceneAlphaMode, SceneCamera, SceneGeometry, SceneMaterial,
    SceneMaterialParts, SceneNormalEncoding, SceneParts, SceneResources, SceneTerrain,
    SceneTerrainAppearance, SceneTerrainParts, SceneTerrainSurface, SceneTexture, TerrainLayer,
    TerrainLayeredSource, TerrainLodPolicy, TerrainPagePolicy, TerrainPageSettings,
    TerrainPageSettingsParts, TerrainSplatFilter, TerrainStreamingPolicy, TerrainTypeGrid,
    TexelFormat, TextureAnisotropy, TextureColorSpace, TextureHandle,
};
use worldrunner_render_scene::compositor::{GamePasses, SampledMatch};
use worldrunner_render_scene::{CameraPose, SceneView, Viewport};

/// Streaming refines over several frames, so the frames are compared after the last of them.
const FRAMES: usize = 3;

/// A linear texture of `size` texels in `format`.
fn texels(format: TexelFormat, size: [u32; 2], bytes: &[u8]) -> SceneTexture {
    SceneTexture::Texels {
        format,
        color_space: TextureColorSpace::Linear,
        width: size[0],
        height: size[1],
        mips: 1,
        bytes: bytes.to_vec().into(),
    }
}

/// The layer of surface `index`: its own albedo-metallic map, and the shared normal-roughness
/// and height maps, repeating every 2 m.
fn layer(index: u32) -> SceneTerrainSurface {
    SceneTerrainSurface::new(
        MaterialHandle::from_raw(0),
        SceneTerrainAppearance {
            layered: Some(TerrainLayer {
                albedo_metallic: TextureHandle::from_raw(if index == 0 { 0 } else { 3 }),
                normal_roughness: TextureHandle::from_raw(1),
                height: TextureHandle::from_raw(2),
                normal_encoding: SceneNormalEncoding::Rgb,
                repeat_millimeters: 2000,
                offset_millimeters: [0; 2],
                roughness_metallic_offset_micro: [0; 2],
            }),
            blur_radius_millimeters: 500,
            ..SceneTerrainAppearance::NEUTRAL
        },
    )
}

/// A rolling, streamed terrain of two layered surfaces, every third sample of the second.
fn layered_scene() -> RenderScene {
    let rgba = TexelFormat::Rgba8Unorm;
    let resources = SceneResources::new(
        vec![
            texels(rgba, [2, 1], &[60, 110, 160, 70, 150, 80, 100, 110]),
            texels(rgba, [1, 2], &[128, 128, 255, 130, 145, 115, 250, 170]),
            texels(TexelFormat::R8Unorm, [1, 1], &[160]),
            texels(rgba, [1, 1], &[140, 90, 60, 100]),
        ],
        vec![
            SceneMaterial::new(SceneMaterialParts {
                albedo: TextureHandle::from_raw(0),
                normal: None,
                roughness_metallic: None,
                ambient_occlusion: None,
                self_illumination: None,
                roughness_micro: 1_000_000,
                metalness_micro: 0,
                alpha_mode: SceneAlphaMode::Opaque,
                double_sided: false,
            })
            .unwrap(),
        ],
    )
    .unwrap();
    let grid: Vec<u8> = (0..25).map(|index| u8::from(index % 3 == 0)).collect();
    let terrain = SceneTerrain::new(SceneTerrainParts {
        columns: 5,
        rows: 5,
        origin_east_millimeters: -2_000,
        origin_north_millimeters: -2_000,
        sample_spacing_millimeters: 1_000,
        heights_millimeters: (0..25).map(|index| (index * 7) % 5 * 120 - 240).collect(),
        surface_indices: grid.clone(),
        surfaces: (0..2).map(layer).collect(),
        lod_policy: TerrainLodPolicy::FullResolution,
    })
    .unwrap()
    .with_layered_source(TerrainLayeredSource {
        anisotropy: TextureAnisotropy::default(),
        channel_map: None,
        type_grid: TerrainTypeGrid::new([5, 5], [-2_000; 2], 1000, grid).unwrap(),
        filter: TerrainSplatFilter::Bilinear,
        colorization: None,
    })
    .unwrap()
    .with_streaming_policy(Some(TerrainStreamingPolicy::new(2, 9, 4, 1000).unwrap()));
    RenderScene::new(SceneParts {
        resources,
        geometry: SceneGeometry::new(Vec::new(), Vec::new()).unwrap(),
        terrain: Some(terrain),
        effects: None,
    })
    .unwrap()
}

/// Down onto the terrain from the south-west, so both surfaces and the splats between them fill
/// the frame.
fn camera() -> SceneView {
    SceneView::new(
        CameraPose {
            eye_millimeters: [-1_500, -3_500, 4_500],
            target_millimeters: [0, 0, 0],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 20_000,
        },
        Viewport {
            width: SIZE[0],
            height: SIZE[1],
        },
    )
    .unwrap()
}

/// The last of `FRAMES` frames of `rig` under the sunlit effects.
fn frames(rig: &mut Rig) -> Vec<[u8; 4]> {
    rig.light(&camera(), &effects_with(None));
    let mut image = Vec::new();
    for _ in 0..FRAMES {
        image = rig.render().unwrap();
    }
    image
}

/// What one comparison found: the game's frame, its distinct terrain shades, and the material
/// pages the stock and the game renderers held resident at the end.
struct Compared {
    image: Vec<[u8; 4]>,
    shades: usize,
    resident: [usize; 2],
}

/// Compares the game's frame of `scene` with the stock frame and writes them beside each other
/// as `name`.
fn compare(name: &str, scene: &RenderScene) -> Compared {
    let mut stock = Rig::new(scene, SIZE, |_| {});
    let stock_image = frames(&mut stock);
    let seen = Shared::default();
    let factory = Arc::new(DeferredTerrain::new(seen.clone()));
    let mut game = Rig::new(scene, SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    });
    let game_image = frames(&mut game);
    assert_eq!(
        game.gpu.statistics().passes.terrain.calls,
        0,
        "no stock terrain draw"
    );

    let found = difference(&stock_image, &game_image);
    let path = write_side_by_side(name, &stock_image, &game_image);
    let shades: std::collections::BTreeSet<[u8; 4]> = game_image
        .iter()
        .copied()
        .filter(|pixel| pixel[..3] != [0, 0, 0])
        .collect();
    println!(
        "{name}: {} shades; {} of {} pixels differ, by at most {} codes; stock | game | 8x difference in {}",
        shades.len(),
        found.differing,
        stock_image.len(),
        found.max,
        path.display()
    );
    let seen: Seen = std::mem::take(&mut *seen.lock().unwrap());
    assert!(
        seen.chunks.iter().all(|&chunks| chunks > 0),
        "{:?}",
        seen.chunks
    );
    assert_eq!(seen.matches, vec![SampledMatch::Current; FRAMES - 1]);
    assert_eq!(
        (found.differing, found.max),
        (0, 0),
        "the game's frame is the stock frame"
    );
    Compared {
        shades: shades.len(),
        resident: [&stock, &game].map(|rig| rig.gpu.statistics().terrain_pages.resident),
        image: game_image,
    }
}

/// [`layered_scene`] with its layers baked into material pages: a root page and its four
/// children, 2×2 texels inside a border of 2, uploading every page in one frame.
fn paged_scene() -> RenderScene {
    let source = layered_scene();
    let mut parts = TerrainPageSettingsParts {
        interior: [2; 2],
        border: 2,
        filter_radius: 1,
        maximum_depth: 1,
        split_threshold_millipixels: 100,
        merge_threshold_millipixels: 50,
        maximum_selected_pages: 4,
        resident_bytes: 10_000_000,
        upload_bytes_per_frame: 1_000_000,
    };
    parts.upload_bytes_per_frame = 5 * TerrainPageSettings::new(parts).unwrap().page_bytes();
    let policy =
        TerrainPagePolicy::new(TerrainPageSettings::new(parts).unwrap(), 5, 20_000_000).unwrap();
    let terrain = source
        .terrain()
        .unwrap()
        .clone()
        .with_page_policy(Some(policy))
        .unwrap();
    source.with_terrain(Some(Arc::new(terrain))).unwrap()
}

#[test]
fn the_game_composes_layered_surfaces_as_the_stock_terrain_does() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let shades = compare("deferred_terrain_layered", &layered_scene()).shades;
    assert!(
        shades >= 64,
        "the layers and their splats vary the terrain from pixel to pixel: {shades} shades"
    );
}

#[test]
fn the_game_shades_the_baked_material_pages_as_the_stock_terrain_does() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let paged = compare("deferred_terrain_pages", &paged_scene());
    let [stock, game] = paged.resident;
    assert!(
        stock > 0 && game == stock,
        "the game stages the pages the stock terrain does: {stock} and {game} resident"
    );
    assert!(
        paged.shades >= 16,
        "the baked pages vary the terrain from pixel to pixel: {} shades",
        paged.shades
    );
    let composed = compare("deferred_terrain_layered", &layered_scene());
    assert_ne!(
        paged.image, composed.image,
        "the frame is shaded from the baked pages, not from the composed layers"
    );
}
