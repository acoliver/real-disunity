//! The viewer Play starts from the first frame's lights, drawn on the GPU.
use super::*;
use worldrunner_disunity_runtime::PresentationLight;
use worldrunner_scene_viewer::{
    CameraContinuity, CameraShadowPolicy, RetainedDriver, RetainedHost, RetainedTick,
    RetainedUpdate,
};
use worldrunner_world_simulation::presentation::{LightKind, LightSettings, LightShadowMode};

use crate::scene_light::SceneLighting;

/// A driver that changes nothing between frames.
struct Still;

impl RetainedDriver for Still {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        Ok(())
    }
}

/// A directional light pointing straight down.
fn sun(shadows: LightShadowMode) -> PresentationLight {
    PresentationLight {
        object: 0,
        local_to_world: [
            1., 0., 0., 0., 0., -1., 0., 0., 0., 0., -1., 0., 0., 0., 10., 1.,
        ],
        settings: LightSettings {
            kind: LightKind::Directional,
            shadows,
            ..LightSettings::default()
        },
    }
}

/// A viewer started as `play_player_window` starts one, showing a triangle one metre above
/// another.
fn started(lights: &[PresentationLight]) -> RetainedHost {
    started_with_lighting(lights).0
}

/// [`started`], with the lighting Play keeps for it and a builder of camera updates at the pose
/// the viewer starts at.
fn started_with_lighting(
    lights: &[PresentationLight],
) -> (
    RetainedHost,
    SceneLighting,
    impl Fn(Option<CameraShadowPolicy>) -> RetainedUpdate + use<>,
) {
    let mut options = viewer_options(&PlayerWindow {
        title: "lit tables".into(),
        size: [64, 64],
        fixed_dt: None,
        max_frames: None,
        capture_frames: BTreeSet::new(),
        capture_files: Vec::new(),
        keys: Vec::new(),
        pointer_events: Vec::new(),
    });
    let (lighting, shadows) = SceneLighting::start(lights, options.camera).unwrap();
    options.shadows = shadows;
    let (pose, lens, convention) = (options.pose, options.camera, options.camera_convention);
    let camera = move |policy| {
        RetainedUpdate::camera_with_shadow_policy(
            pose,
            lens,
            convention,
            CameraContinuity::Continuous,
            policy,
        )
    };
    let scene = SceneTables::initial_scene(lighting.effects().cloned()).unwrap();
    let mut viewer = RetainedHost::new(scene, options).unwrap();
    let mut tables = SceneTables::new().unwrap();
    let objects = [
        object(1, 100, at(0., 0., 0.)),
        object(2, 100, at(0., 0., 1.)),
    ];
    for edit in update(&mut tables, &objects, &content(&[100])).into_updates() {
        viewer.apply(edit).unwrap();
    }
    (viewer, lighting, camera)
}

/// Whether the first frame of `viewer` drew into any shadow cascade.
fn draws_casters(viewer: RetainedHost) -> bool {
    let mut driver = Still;
    let shared = crate::gpu_device::headless_shared_gpu();
    let setup = crate::vulkan_setup::VulkanSetup::acquire();
    let mut run = viewer.windowless(&mut driver, Some(shared)).unwrap();
    drop(setup);
    assert!(run.frame_settled().unwrap());
    let drew = run
        .host()
        .statistics()
        .unwrap()
        .scene
        .passes
        .shadow_cascades
        .iter()
        .any(|cascade| cascade.calls > 0);
    run.shutdown().unwrap();
    drew
}

#[test]
fn a_shadow_casting_sun_starts_a_viewer_that_draws_shadow_casters() {
    assert!(draws_casters(started(&[sun(LightShadowMode::Soft)])));
}

#[test]
fn a_sun_without_shadows_or_no_sun_draws_no_shadow_casters() {
    assert!(!draws_casters(started(&[sun(LightShadowMode::None)])));
    assert!(!draws_casters(started(&[])));
}

#[test]
fn a_camera_without_render_shadows_turns_the_started_shadows_off() {
    let (mut viewer, lighting, camera) = started_with_lighting(&[sun(LightShadowMode::Soft)]);
    viewer
        .apply(camera(lighting.camera_policy(Some(false))))
        .unwrap();
    assert!(!draws_casters(viewer));
}
