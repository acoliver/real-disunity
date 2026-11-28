//! The deferred terrain game under depth-fitted cascades: the ridge of the shadowed comparison
//! under three cascades with a cross-fade band between them, refitted each frame to the depth the
//! frame drew. The stock receivers shade the stock frame forward; the game lights its G-buffer
//! with the engine's shadowed lighting WGSL, the receiver uniform and the cascades the frame
//! lends. Both frames are captured with the same-frame adoption, so each shades from the fit of
//! its own depth.
use super::deferred_terrain::{DeferredTerrain, Seen, Shared};
use super::deferred_terrain_shadows::{camera, ridge_scene, shadowed_pixels};
use super::fixture::{Rig, SCENE_FORMAT, SIZE};
use super::frame_diff::{difference, write_side_by_side};
use super::shadowed::effects_with_shadows;
use std::sync::Arc;
use worldrunner_render_plan::{RenderScene, SceneShadowCascades};
use worldrunner_render_post::{AttachmentView, ResourceRef};
use worldrunner_render_scene::compositor::ColorDepth;
use worldrunner_render_scene::compositor::GamePasses;
use worldrunner_render_scene::draw::PreparedScene;
use worldrunner_render_scene::shadows::sdsm::HostFrame;
use worldrunner_render_scene::shadows::{
    DirectionalShadowSettings, ShadowedScene, ShadowedTarget,
    sdsm::{AdoptedFit, AdoptionPolicy, RangeFit, SdsmSettings},
};
use worldrunner_render_shadow::{MinimumSpanPolicy, SplitPolicy};

/// Streaming refines over several frames, so the frames are compared after the last of them.
const FRAMES: usize = 4;

/// The ridge under three cascades that cross-fade over a fifth of each split.
fn cascaded_ridge() -> RenderScene {
    let shadows = SceneShadowCascades::new(vec![2_000, 4_000, 8_000], 200_000).unwrap();
    ridge_scene()
        .with_objects_and_effects(Vec::new(), Some(effects_with_shadows(None, shadows)))
        .unwrap()
}

/// The shadowed scene of `scene` on `rig`, refitting its cascades to each frame's own depth.
fn fitted_scene(rig: &Rig, scene: &RenderScene) -> ShadowedScene {
    let mut shadowed = ShadowedScene::new(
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
    .unwrap();
    shadowed
        .set_depth_fitting(
            &rig.context,
            Some(SdsmSettings {
                policy: AdoptionPolicy::SameFrameCapture,
                range: RangeFit {
                    near_step: 0.1,
                    far_step: 1.0,
                    minimum_span: 1.0,
                    minimum_span_policy: MinimumSpanPolicy::ExtendNear,
                    active_maximum: None,
                    split_lambda: 0.5,
                    split_policy: SplitPolicy::Practical,
                },
            }),
        )
        .unwrap();
    shadowed
}

/// The last of `FRAMES` depth-fitted frames of `scene` on `rig`, and the fit it adopted.
fn frames(rig: &mut Rig, scene: &RenderScene) -> (Vec<[u8; 4]>, AdoptedFit) {
    let mut shadowed = fitted_scene(rig, scene);
    let mut last = None;
    for frame in 0..FRAMES as u64 {
        let targets = rig.renderer.targets();
        let color = AttachmentView::new(ResourceRef::new("scene color"), targets.scene().texture())
            .unwrap();
        let depth = AttachmentView::new(ResourceRef::new("scene depth"), targets.depth().texture())
            .unwrap();
        let fit = rig
            .renderer
            .encoding()
            .render_depth_fitted(
                &rig.context,
                &camera(),
                ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                HostFrame {
                    source_frame: Some(frame),
                    same_frame_capture: true,
                    terms: &[],
                },
                &mut shadowed,
            )
            .unwrap_or_else(|error| panic!("frame {frame}: {error:?}"))
            .unwrap_or_else(|| panic!("frame {frame} adopted its own fit"));
        last = Some((rig.output(), fit));
    }
    last.expect("at least one frame")
}

#[test]
fn the_game_lights_a_ridge_under_fitted_blended_cascades_as_the_stock_receivers_do() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = cascaded_ridge();
    let mut stock = Rig::new(&scene, SIZE, |_| {});
    let (stock_image, stock_fit) = frames(&mut stock, &scene);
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
    let (game_image, game_fit) = frames(&mut game, &scene);
    assert_eq!(
        game.gpu.statistics().passes.terrain.calls,
        0,
        "no stock terrain draw"
    );

    let found = difference(&stock_image, &game_image);
    let path = write_side_by_side("deferred_terrain_fitted", &stock_image, &game_image);
    println!(
        "deferred terrain fitted: stock fit {:?}, game fit {:?}; {darkened} pixels shadowed; {} of {} pixels differ, by at most {} codes; stock | game | 8x difference in {}",
        stock_fit.depth,
        game_fit.depth,
        found.differing,
        stock_image.len(),
        found.max,
        path.display()
    );
    assert_eq!(
        game_fit.depth, stock_fit.depth,
        "the game's depth fits the cascades as the stock depth does"
    );
    let seen: Seen = std::mem::take(&mut *seen.lock().unwrap());
    assert!(
        seen.chunks.iter().all(|&chunks| chunks > 0),
        "{:?}",
        seen.chunks
    );
    assert_eq!(
        seen.cascades,
        vec![3; FRAMES],
        "every lighting pass was lent the three fitted cascades"
    );
    assert_eq!(
        (found.differing, found.max),
        (0, 0),
        "the game's frame is the stock frame"
    );
}
