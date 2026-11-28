//! The deferred terrain game on the shadowed route: a ridge of streamed terrain under a sun
//! that casts the ridge's shadow on the ground beside it. The stock receivers shade the stock
//! frame forward; the game lights its G-buffer with the engine's shadowed lighting WGSL,
//! the receiver uniform the frame lends and the stock cascades. The cascades are fixed, so both
//! frames shade from the same map.
use super::deferred_terrain::{DeferredTerrain, Seen, Shared};
use super::fixture::{Rig, SCENE_FORMAT, SIZE, streamed_terrain_scene};
use super::frame_diff::{difference, write_side_by_side};
use super::shadowed::effects_with;
use std::sync::Arc;
use worldrunner_render_plan::{
    RenderScene, SceneCamera, SceneTerrain, SceneTerrainParts, TerrainLodPolicy,
    TerrainStreamingPolicy,
};
use worldrunner_render_post::{AttachmentView, ResourceRef};
use worldrunner_render_scene::compositor::ColorDepth;
use worldrunner_render_scene::compositor::{GamePasses, SampledMatch};
use worldrunner_render_scene::draw::PreparedScene;
use worldrunner_render_scene::shadows::{DirectionalShadowSettings, ShadowedScene, ShadowedTarget};
use worldrunner_render_scene::{CameraPose, SceneView, Viewport, wgpu};

/// Streaming refines over several frames, so the frames are compared after the last of them.
const FRAMES: usize = 4;

/// The fixture terrain with a ridge 1.2 m high along the north-south line through the origin,
/// under the shadowed fixture's sun from the east: the ridge's west flank faces away from the
/// sun and the ground west of it lies in the ridge's shadow.
pub(super) fn ridge_scene() -> RenderScene {
    let flat = streamed_terrain_scene();
    let source = flat.terrain().unwrap();
    let terrain = SceneTerrain::new(SceneTerrainParts {
        columns: 5,
        rows: 5,
        origin_east_millimeters: -2000,
        origin_north_millimeters: -2000,
        sample_spacing_millimeters: 1000,
        heights_millimeters: (0..25)
            .map(|sample| if sample % 5 == 2 { 1200 } else { 0 })
            .collect(),
        surface_indices: vec![0; 25],
        surfaces: source.surfaces().to_vec(),
        lod_policy: TerrainLodPolicy::FullResolution,
    })
    .unwrap()
    .with_streaming_policy(Some(TerrainStreamingPolicy::new(2, 9, 4, 1000).unwrap()));
    flat.with_terrain(Some(Arc::new(terrain)))
        .unwrap()
        .with_objects_and_effects(Vec::new(), Some(effects_with(None)))
        .unwrap()
}

/// From the south and above, so the ridge, its sunlit east flank and its shadow are in view.
pub(super) fn camera() -> SceneView {
    SceneView::new(
        CameraPose {
            eye_millimeters: [-800, -5_000, 4_000],
            target_millimeters: [0, 0, 300],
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

/// One cascade, fixed over the terrain, so its map does not depend on what the camera passes
/// drew.
fn shadowed_scene(rig: &Rig, scene: &RenderScene) -> ShadowedScene {
    ShadowedScene::new(
        &rig.context,
        PreparedScene::new(scene).unwrap(),
        DirectionalShadowSettings {
            focus_meters: glam::Vec3::new(0.0, 0.0, 0.5),
            half_extent_meters: 3.5,
            depth_half_extent_meters: 4.0,
            resolution: 512,
            depth_bias: 0.001,
            normal_bias_meters: 0.0,
            refresh_policy: worldrunner_render_scene::shadows::CascadeRefreshPolicy::default(),
        },
        ShadowedTarget::new(SCENE_FORMAT, 1),
    )
    .unwrap()
}

/// Encodes and submits one shadowed frame of `scene` into the rig's targets and returns what
/// the rig shows.
fn shadowed_frame(rig: &mut Rig, scene: &mut ShadowedScene) -> Vec<[u8; 4]> {
    let targets = rig.renderer.targets();
    let color =
        AttachmentView::new(ResourceRef::new("scene color"), targets.scene().texture()).unwrap();
    let depth =
        AttachmentView::new(ResourceRef::new("scene depth"), targets.depth().texture()).unwrap();
    let Rig {
        context, renderer, ..
    } = rig;
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            renderer.encoding().encode_shadowed(
                context,
                &camera(),
                ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                encoder,
                scene,
            )
        })
        .unwrap();
    let submission = prepared.submit().unwrap();
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })
        .unwrap();
    rig.output()
}

/// How many pixels the shadows darken: those at least 16 codes darker in the shadowed frame
/// than in the same view of the scene drawn by the unshadowed route.
pub(super) fn shadowed_pixels(rig: &mut Rig, shadowed: &[[u8; 4]]) -> usize {
    rig.light(&camera(), &effects_with(None));
    let mut unshadowed = Vec::new();
    for _ in 0..FRAMES {
        unshadowed = rig.render().unwrap();
    }
    shadowed
        .iter()
        .zip(&unshadowed)
        .filter(|(shadowed, lit)| u16::from(shadowed[1]) + 16 <= u16::from(lit[1]))
        .count()
}

/// The last of `FRAMES` shadowed frames of `scene` on `rig`.
fn frames(rig: &mut Rig, scene: &RenderScene) -> Vec<[u8; 4]> {
    let mut shadowed = shadowed_scene(rig, scene);
    let mut image = Vec::new();
    for _ in 0..FRAMES {
        image = shadowed_frame(rig, &mut shadowed);
    }
    image
}

#[test]
fn the_game_lights_a_ridge_with_the_stock_shadows_as_the_stock_receivers_do() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = ridge_scene();
    let mut stock = Rig::new(&scene, SIZE, |_| {});
    let stock_image = frames(&mut stock, &scene);
    let darkened = shadowed_pixels(&mut stock, &stock_image);
    assert!(
        darkened >= 100,
        "the ridge shadows the terrain beside it in the stock frame: {darkened} pixels"
    );
    let seen = Shared::default();
    let factory = Arc::new(DeferredTerrain::new(seen.clone()).shadowed());
    let mut game = Rig::new(&scene, SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    });
    let game_image = frames(&mut game, &scene);

    let found = difference(&stock_image, &game_image);
    let path = write_side_by_side("deferred_terrain_shadows", &stock_image, &game_image);
    println!(
        "deferred terrain shadows: {darkened} pixels shadowed; {} of {} pixels differ, by at most {} codes; stock | game | 8x difference in {}",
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
    assert_eq!(seen.lighting_builds, 1, "the lighting draw is kept");
    assert_eq!(seen.matches, vec![SampledMatch::Current; FRAMES - 1]);
    assert_eq!(
        (found.differing, found.max),
        (0, 0),
        "the game's frame is the stock frame"
    );
}
