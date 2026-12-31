use super::*;
use glam::{Quat, Vec3};
use worldrunner_render_plan::SceneDirection;
use worldrunner_render_scene::CameraPose;
use worldrunner_render_scene::shadows::CascadeRefreshPolicy;
use worldrunner_scene_viewer::CameraShadowPolicy;
use worldrunner_scene_viewer::RetainedUpdate;
use worldrunner_world_simulation::presentation::{
    Light, LightKind, LightSettings, LightShadowMode, light_views::extract_lights,
};
use worldrunner_world_simulation::{
    ComponentDesc, LocalTransform, ObjectDesc, World, WorldSettings,
};

fn settings(kind: LightKind, shadows: LightShadowMode, intensity: f32) -> LightSettings {
    LightSettings {
        kind,
        shadows,
        intensity,
        ..LightSettings::default()
    }
}

/// The lights a world with one light per entry presents, each on an object turned by `rotation`.
fn presented(lights: &[(LightSettings, Quat)]) -> Vec<PresentationLight> {
    let mut world = World::new(WorldSettings::default()).unwrap();
    for (settings, rotation) in lights {
        let desc = ObjectDesc {
            local_transform: LocalTransform {
                rotation: *rotation,
                ..LocalTransform::default()
            },
            ..ObjectDesc::default()
        };
        let object = world.create_object(desc).unwrap();
        let light = Light {
            enabled: true,
            settings: *settings,
        };
        world
            .add_component(object, ComponentDesc::Light(light))
            .unwrap();
    }
    extract_lights(&world)
        .unwrap()
        .into_iter()
        .map(|view| PresentationLight {
            object: 0,
            local_to_world: view.local_to_world,
            settings: view.settings,
        })
        .collect()
}

fn sun(intensity: f32) -> LightSettings {
    settings(LightKind::Directional, LightShadowMode::Soft, intensity)
}

#[test]
fn the_main_light_is_the_first_directional_light() {
    let point = settings(LightKind::Point, LightShadowMode::None, 1.0);
    let lights = presented(&[
        (point, Quat::IDENTITY),
        (sun(2.0), Quat::IDENTITY),
        (sun(3.0), Quat::IDENTITY),
    ]);
    assert_eq!(main_light(&lights), Some(&lights[1]));
    assert!(main_light(&lights[..1]).is_none(), "no directional light");
    assert!(main_light(&[]).is_none());
}

#[test]
fn the_sun_shines_along_the_lights_forward_axis_in_the_scene_basis() {
    // Turned 50 degrees about the engine's x axis, the light's forward axis (0, 0, 1) becomes
    // (0, -sin 50, cos 50) in engine coordinates, (0, -cos 50, -sin 50) in the Z-up scene basis.
    // The sun direction points back toward the light.
    let lights = presented(&[(sun(1.5), Quat::from_rotation_x(50_f32.to_radians()))]);
    let sun = scene_sun(&lights[0]).unwrap();
    assert_eq!(
        sun.direction,
        SceneDirection::new([0, 642_788, 766_044]).unwrap()
    );
    assert_eq!(sun.irradiance_micro, 1_500_000);
}

#[test]
fn a_bright_light_is_held_to_the_scenes_largest_irradiance() {
    let lights = presented(&[(sun(25.0), Quat::IDENTITY)]);
    assert_eq!(
        scene_sun(&lights[0]).unwrap().irradiance_micro,
        MAXIMUM_SUN_IRRADIANCE_MICRO
    );
}

#[test]
fn a_light_without_a_forward_axis_gives_no_sun() {
    let mut lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    lights[0].local_to_world[8..11].copy_from_slice(&[0.0; 3]);
    assert!(scene_sun(&lights[0]).is_err());
}

#[test]
fn only_a_shadow_casting_light_gives_the_fixed_shadow_settings() {
    let hard = settings(LightKind::Directional, LightShadowMode::Hard, 1.0);
    let none = settings(LightKind::Directional, LightShadowMode::None, 1.0);
    let lights = presented(&[
        (sun(1.0), Quat::IDENTITY),
        (hard, Quat::IDENTITY),
        (none, Quat::IDENTITY),
    ]);
    let expected = DirectionalShadowSettings {
        focus_meters: Vec3::ZERO,
        half_extent_meters: 50.0,
        depth_half_extent_meters: 100.0,
        resolution: 2048,
        depth_bias: 0.0005,
        normal_bias_meters: 0.02,
        refresh_policy: CascadeRefreshPolicy::default(),
    };
    assert_eq!(shadow_settings(&lights[0]), Some(expected));
    assert_eq!(shadow_settings(&lights[1]), Some(expected));
    assert_eq!(shadow_settings(&lights[2]), None);
}

#[test]
fn a_lit_frame_carries_the_sun_ambient_light_and_camera_split_cascades() {
    let lights = presented(&[(sun(1.5), Quat::IDENTITY)]);
    let sun = scene_sun(&lights[0]).unwrap();
    let camera = worldrunner_render_plan::SceneCamera {
        vertical_fov_millidegrees: 60_000,
        near_plane_millimeters: 100,
        far_plane_millimeters: 1_000_000,
    };
    let effects = lit_effects(sun, camera).unwrap();
    assert_eq!(*effects.sun(), sun);
    assert_eq!(*effects.camera(), camera);
    assert_eq!(
        (
            effects.ambient().sky_irradiance_micro,
            effects.ambient().ground_irradiance_micro
        ),
        (300_000, 150_000)
    );
    assert_eq!(
        effects.shadows().split_distances_millimeters(),
        Some(&[10_000, 40_000, 150_000][..])
    );
    assert!(effects.ssao().is_none() && effects.post().is_empty());
    assert!(
        effects.atmosphere().is_none(),
        "the game's clear colour stays the background"
    );
}

fn lens() -> SceneCamera {
    SceneCamera {
        vertical_fov_millidegrees: 60_000,
        near_plane_millimeters: 100,
        far_plane_millimeters: 1_000_000,
    }
}

#[test]
fn a_frame_without_a_directional_light_stays_unlit() {
    let point = settings(LightKind::Point, LightShadowMode::Soft, 1.0);
    let lights = presented(&[(point, Quat::IDENTITY)]);
    let (mut lighting, shadows) = SceneLighting::start(&lights, lens()).unwrap();
    assert!(lighting.effects().is_none());
    assert!(shadows.is_none());
    assert!(lighting.update(&lights, lens()).unwrap().is_none());
}

#[test]
fn a_shadow_casting_sun_lights_the_first_frame_and_starts_shadows() {
    let lights = presented(&[(sun(1.5), Quat::from_rotation_x(0.5))]);
    let (mut lighting, shadows) = SceneLighting::start(&lights, lens()).unwrap();
    let expected = lit_effects(scene_sun(&lights[0]).unwrap(), lens()).unwrap();
    assert_eq!(lighting.effects(), Some(&expected));
    assert_eq!(shadows, shadow_settings(&lights[0]));
    assert!(shadows.is_some());
    assert!(
        lighting.update(&lights, lens()).unwrap().is_none(),
        "unchanged lighting sends nothing"
    );
}

#[test]
fn rejected_lighting_reports_the_peak_and_allows_resubmitting_the_same_light_and_camera() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let (mut lighting, _) = SceneLighting::start(&lights, lens()).unwrap();
    let retained = lighting.effects().unwrap().clone();
    let brighter = presented(&[(sun(2.0), Quat::IDENTITY)]);
    let effects = lighting.update(&brighter, lens()).unwrap().unwrap();
    lighting.published(CameraShadowPolicy::Disabled);
    let mut camera = CameraPublication::new((pose(2), lens()));
    assert!(
        camera
            .observe(
                &mut lighting,
                &RetainedEvent::Presented { frame: 1 },
                || { panic!("a draw does not acknowledge the queued edits") }
            )
            .is_none()
    );
    assert!(lighting.update(&brighter, lens()).unwrap().is_none());
    let message = camera.observe(&mut lighting, &settings_refused(), || {
        (pose(2), lens(), Some(&retained))
    });
    assert_eq!(
        message.as_deref(),
        Some(
            "viewer refused settings generation 4: requires 269247480 bytes, 268615936 bytes were free"
        )
    );
    for _ in 0..3 {
        assert!(
            lighting.update(&brighter, lens()).unwrap().is_none(),
            "let the previous scene draw"
        );
    }
    assert_eq!(
        lighting.camera_policy(Some(false)),
        Some(CameraShadowPolicy::Disabled)
    );
    assert_eq!(
        frame(&mut camera, &mut lighting, None, None),
        Some((pose(2), None))
    );
    assert_eq!(frame(&mut camera, &mut lighting, None, None), None);
    lighting.allocation_changed();
    assert_eq!(lighting.update(&brighter, lens()).unwrap(), Some(effects));
    lighting.allocation_changed();
    assert!(lighting.update(&brighter, lens()).unwrap().is_none());
    let refused = RetainedEvent::SettingsRefused {
        generation: 6,
        required: 269_247_480,
        available: 268_615_936,
    };
    camera
        .observe(&mut lighting, &refused, || {
            (pose(2), lens(), Some(&retained))
        })
        .unwrap();
    assert!(
        lighting.update(&lights, lens()).unwrap().is_some(),
        "a changed light needs no resize"
    );
}

#[test]
fn a_changed_light_sends_new_effects_once() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let (mut lighting, _) = SceneLighting::start(&lights, lens()).unwrap();
    let brighter = presented(&[(sun(2.0), Quat::IDENTITY)]);
    let sent = lighting.update(&brighter, lens()).unwrap().unwrap();
    assert_eq!(sent.sun().irradiance_micro, 2_000_000);
    assert_eq!(lighting.effects(), Some(&sent));
    assert!(lighting.update(&brighter, lens()).unwrap().is_none());
}

#[test]
fn a_sun_that_appears_later_lights_the_frame_without_shadows_at_start() {
    let (mut lighting, shadows) = SceneLighting::start(&[], lens()).unwrap();
    assert!(shadows.is_none());
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let sent = lighting.update(&lights, lens()).unwrap().unwrap();
    assert_eq!(sent.sun().irradiance_micro, 1_000_000);
}

#[test]
fn a_sun_that_goes_away_leaves_its_direction_with_no_irradiance() {
    let lights = presented(&[(sun(1.0), Quat::from_rotation_x(0.5))]);
    let (mut lighting, _) = SceneLighting::start(&lights, lens()).unwrap();
    let direction = lighting.effects().unwrap().sun().direction;
    let dark = lighting.update(&[], lens()).unwrap().unwrap();
    assert_eq!(
        *dark.sun(),
        SceneSun {
            direction,
            irradiance_micro: 0
        }
    );
    assert!(lighting.update(&[], lens()).unwrap().is_none());
}

#[test]
fn a_shadowed_viewer_follows_the_cameras_render_shadows_and_sends_each_change_once() {
    use worldrunner_scene_viewer::CameraShadowPolicy;
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let (mut lighting, shadows) = SceneLighting::start(&lights, lens()).unwrap();
    assert!(shadows.is_some());
    let off = lighting.camera_policy(Some(false));
    assert_eq!(off, Some(CameraShadowPolicy::Disabled));
    assert_eq!(
        lighting.camera_policy(Some(false)),
        off,
        "pending until published"
    );
    lighting.published(CameraShadowPolicy::Disabled);
    assert_eq!(lighting.camera_policy(Some(false)), None);
    assert_eq!(
        lighting.camera_policy(None),
        None,
        "no setting keeps the published policy"
    );
    assert_eq!(
        lighting.camera_policy(Some(true)),
        Some(CameraShadowPolicy::Enabled)
    );
}

#[test]
fn a_viewer_started_without_shadows_publishes_no_camera_policy() {
    let point = settings(LightKind::Point, LightShadowMode::Soft, 1.0);
    let (lighting, shadows) =
        SceneLighting::start(&presented(&[(point, Quat::IDENTITY)]), lens()).unwrap();
    assert!(shadows.is_none());
    assert_eq!(lighting.camera_policy(Some(true)), None);
    assert_eq!(lighting.camera_policy(Some(false)), None);
}

#[test]
fn update_with_camera_uses_the_new_lens_for_shadow_cascades() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let (mut lighting, _) = SceneLighting::start(&lights, lens()).unwrap();
    let narrow_lens = SceneCamera {
        vertical_fov_millidegrees: 60_000,
        near_plane_millimeters: 100,
        far_plane_millimeters: 100_000,
    };
    let effects = lighting.update(&lights, narrow_lens).unwrap().unwrap();
    let splits = effects.shadows().split_distances_millimeters().unwrap();
    assert_eq!(splits, &[10_000, 40_000]);
}

fn pose(x: i64) -> CameraPose {
    CameraPose {
        eye_millimeters: [x, 0, 1000],
        target_millimeters: [0; 3],
    }
}

fn shadowed() -> SceneLighting {
    SceneLighting::start(&presented(&[(sun(1.0), Quat::IDENTITY)]), lens())
        .unwrap()
        .0
}

/// Publishes one frame and returns what reached the viewer, if anything.
fn frame(
    publication: &mut CameraPublication,
    lighting: &mut SceneLighting,
    moved: Option<CameraPose>,
    render_shadows: Option<bool>,
) -> Option<(CameraPose, Option<CameraShadowPolicy>)> {
    let mut sent = None;
    let camera = FrameCamera::Follow(moved.map(|pose| (pose, lens())));
    publication
        .publish(
            lighting,
            publication.requested(camera),
            render_shadows,
            |(pose, _), policy| {
                sent = Some((pose, policy));
                Ok::<(), ()>(())
            },
        )
        .unwrap();
    sent
}

#[test]
fn render_shadows_off_reaches_the_viewer_at_its_opening_pose_when_the_game_shows_no_camera() {
    use CameraShadowPolicy::Disabled;
    let (mut lighting, mut publication) = (shadowed(), CameraPublication::new((pose(1), lens())));
    let mut next =
        |moved, render_shadows| frame(&mut publication, &mut lighting, moved, render_shadows);
    assert_eq!(next(None, Some(false)), Some((pose(1), Some(Disabled))));
    assert_eq!(next(None, Some(false)), None, "sent once");
    assert_eq!(
        next(None, None),
        None,
        "no setting keeps the published policy"
    );
}

#[test]
fn a_camera_sequence_sends_each_pose_and_each_policy_change_once() {
    use CameraShadowPolicy::{Disabled, Enabled};
    let (mut lighting, mut publication) = (shadowed(), CameraPublication::new((pose(1), lens())));
    let mut next =
        |moved, render_shadows| frame(&mut publication, &mut lighting, moved, render_shadows);
    assert_eq!(
        next(None, Some(true)),
        Some((pose(1), Some(Enabled))),
        "initial on"
    );
    assert_eq!(next(None, Some(true)), None, "not repeated");
    assert_eq!(
        next(Some(pose(2)), Some(true)),
        Some((pose(2), None)),
        "the game camera appears"
    );
    assert_eq!(
        next(None, Some(false)),
        Some((pose(2), Some(Disabled))),
        "a policy change keeps the moved pose"
    );
    assert_eq!(
        next(Some(pose(3)), Some(true)),
        Some((pose(3), Some(Enabled)))
    );
}

#[test]
fn a_refused_camera_records_nothing_and_the_next_frame_sends_it_again() {
    use CameraShadowPolicy::Disabled;
    let (mut lighting, mut publication) = (shadowed(), CameraPublication::new((pose(1), lens())));
    let refused = publication.publish(
        &mut lighting,
        Some((pose(2), lens())),
        Some(false),
        |_, _| Err("refused"),
    );
    assert_eq!(refused, Err("refused"));
    assert_eq!(
        frame(&mut publication, &mut lighting, None, Some(false)),
        Some((pose(1), Some(Disabled))),
        "neither the pose nor the policy was recorded"
    );
}

#[test]
fn a_viewer_started_without_shadows_sends_only_moves() {
    let point = settings(LightKind::Point, LightShadowMode::Soft, 1.0);
    let mut lighting = SceneLighting::start(&presented(&[(point, Quat::IDENTITY)]), lens())
        .unwrap()
        .0;
    let mut publication = CameraPublication::new((pose(1), lens()));
    assert_eq!(
        frame(&mut publication, &mut lighting, None, Some(false)),
        None
    );
    assert_eq!(
        frame(&mut publication, &mut lighting, Some(pose(2)), Some(true)),
        Some((pose(2), None))
    );
}

// The retained driver offers lighting before the camera. Record the same commands without
// acquiring an adapter, so the test can check the effects the camera will actually draw with.
struct FrameOffers {
    lighting: SceneLighting,
    publication: CameraPublication,
}

impl FrameOffers {
    fn new(lights: &[PresentationLight]) -> Self {
        Self::start_at(lights, (pose(1), lens()))
    }

    fn start_at(lights: &[PresentationLight], opening: (CameraPose, SceneCamera)) -> Self {
        Self {
            lighting: SceneLighting::start(lights, opening.1).unwrap().0,
            publication: CameraPublication::new(opening),
        }
    }

    fn next(&mut self, lights: &[PresentationLight], moved: Option<View>) -> Vec<RetainedUpdate> {
        self.offer(lights, FrameCamera::Follow(moved), None)
    }

    fn offer(
        &mut self,
        lights: &[PresentationLight],
        camera: FrameCamera,
        render_shadows: Option<bool>,
    ) -> Vec<RetainedUpdate> {
        let mut updates = Vec::new();
        self.publication
            .offer_frame(
                &mut self.lighting,
                lights,
                camera,
                render_shadows,
                |update| {
                    updates.push(update);
                    Ok(())
                },
            )
            .unwrap();
        updates
    }

    fn draw(&mut self, event: &RetainedEvent) {
        assert!(
            self.publication
                .observe(&mut self.lighting, event, || {
                    panic!("a draw does not acknowledge the queued edits")
                })
                .is_none()
        );
    }

    fn refuse(&mut self, (pose, lens): View, effects: &SceneEffects) {
        self.publication
            .observe(&mut self.lighting, &settings_refused(), || {
                (pose, lens, Some(effects))
            })
            .unwrap();
    }
}

fn near_far(near: u32, far: u32) -> SceneCamera {
    SceneCamera {
        near_plane_millimeters: near,
        far_plane_millimeters: far,
        ..lens()
    }
}

fn assert_lit_view(
    updates: &[RetainedUpdate],
    expected: (CameraPose, SceneCamera),
    splits: &[u64],
) {
    let [
        RetainedUpdate::Settings(effects),
        RetainedUpdate::CameraWithShadowPolicy { pose, lens, .. },
    ] = updates
    else {
        panic!("a changed lens must offer matching shadow settings before the camera");
    };
    assert_eq!((*pose, *lens), expected);
    assert_eq!(effects.camera(), lens);
    assert_eq!(
        effects.shadows().split_distances_millimeters(),
        Some(splits)
    );
}

#[test]
fn adopting_a_short_game_camera_updates_unchanged_lighting_before_the_view() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let mut frame = FrameOffers::new(&lights);
    let game = (pose(2), near_far(300, 100_000));
    assert_lit_view(&frame.next(&lights, Some(game)), game, &[10_000, 40_000]);
    assert!(
        frame.next(&lights, None).is_empty(),
        "unchanged game view and light"
    );
}

#[test]
fn changing_only_the_lens_reselects_splits_and_restores_the_normal_range() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let mut frame = FrameOffers::new(&lights);
    let short = (pose(1), near_far(10_000, 40_000));
    assert_lit_view(&frame.next(&lights, Some(short)), short, &[40_000]);
    assert!(
        frame.next(&lights, Some(short)).is_empty(),
        "duplicate full view"
    );
    let long = (pose(1), lens());
    assert_lit_view(
        &frame.next(&lights, Some(long)),
        long,
        &[10_000, 40_000, 150_000],
    );
    assert!(frame.next(&lights, None).is_empty());
}

#[test]
fn cascade_splits_use_an_open_near_and_closed_far_boundary() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let sun = scene_sun(&lights[0]).unwrap();
    for (camera, expected) in [
        (near_far(100, 5_000), &[5_000][..]),
        (near_far(100, 50_000), &[10_000, 40_000][..]),
        (near_far(100, 100_000), &[10_000, 40_000][..]),
        (near_far(300, 150_000), &[10_000, 40_000, 150_000][..]),
        (near_far(10_000, 40_000), &[40_000][..]),
        (near_far(40_000, 40_001), &[40_001][..]),
        (near_far(150_000, 150_001), &[150_001][..]),
    ] {
        let effects = lit_effects(sun, camera).unwrap();
        assert_eq!(
            effects.shadows().split_distances_millimeters(),
            Some(expected)
        );
    }
}

fn settings_refused() -> RetainedEvent {
    RetainedEvent::SettingsRefused {
        generation: 4,
        required: 269_247_480,
        available: 268_615_936,
    }
}

#[test]
fn refusing_short_lens_settings_preserves_the_previous_view_until_reoffered() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let mut frame = FrameOffers::new(&lights);
    let installed = (pose(2), near_far(300, 200_000));
    let installed_updates = frame.next(&lights, Some(installed));
    let RetainedUpdate::Settings(installed_effects) = &installed_updates[0] else {
        panic!("the new view installs matching effects");
    };
    frame.draw(&RetainedEvent::Presented { frame: 1 });
    let short = (pose(3), near_far(300, 100_000));
    frame.next(&lights, Some(short));
    frame.refuse(installed, installed_effects);

    assert!(
        frame.next(&lights, None).is_empty(),
        "do not resend the refused lens against the retained 150 m split; keep the published view"
    );
    assert!(
        frame.next(&lights, Some(short)).is_empty(),
        "duplicate refused view stays quiet"
    );
    frame.lighting.allocation_changed();
    assert_lit_view(&frame.next(&lights, None), short, &[10_000, 40_000]);
}

#[test]
fn refusing_settings_resends_a_compatible_changed_lens_once() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let brighter = presented(&[(sun(2.0), Quat::IDENTITY)]);
    let mut frame = FrameOffers::new(&lights);
    let retained_effects = frame.lighting.effects().unwrap().clone();
    let compatible = (pose(2), near_far(300, 200_000));
    frame.next(&brighter, Some(compatible));
    frame.refuse((pose(1), lens()), &retained_effects);

    let updates = frame.next(&brighter, None);
    let [RetainedUpdate::CameraWithShadowPolicy { pose, lens, .. }] = &updates[..] else {
        panic!("resend only the camera when retained splits fit its range");
    };
    assert_eq!((*pose, *lens), compatible);
    assert!(frame.next(&brighter, None).is_empty());
}

#[test]
fn old_view_draw_before_refusal_keeps_the_live_view_for_policy_and_recovery() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let live = (pose(5), near_far(300, 200_000));
    let mut frame = FrameOffers::start_at(&lights, live);
    let retained_effects = frame.lighting.effects().unwrap().clone();
    let short = (pose(6), near_far(300, 100_000));
    assert_lit_view(&frame.next(&lights, Some(short)), short, &[10_000, 40_000]);

    // Older UI edits delay the settings and camera. The draw still uses the old view.
    frame.draw(&RetainedEvent::Presented { frame: 1 });
    frame.refuse(live, &retained_effects);

    assert!(
        frame.next(&lights, None).is_empty(),
        "the queued 100 m lens cannot draw against the live 150 m split"
    );
    let updates = frame.offer(&lights, FrameCamera::Follow(None), Some(false));
    let [
        RetainedUpdate::CameraWithShadowPolicy {
            pose,
            lens,
            shadow_policy,
            ..
        },
    ] = &updates[..]
    else {
        panic!("a policy change must send only the retained camera");
    };
    assert_eq!((*pose, *lens), live);
    assert_eq!(*shadow_policy, Some(CameraShadowPolicy::Disabled));
    assert!(
        frame
            .offer(&lights, FrameCamera::Follow(None), Some(false))
            .is_empty()
    );
    frame.lighting.allocation_changed();
    assert_lit_view(&frame.next(&lights, None), short, &[10_000, 40_000]);
}

#[test]
fn old_view_draw_before_refusal_does_not_suppress_a_compatible_camera_retry() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let live = (pose(5), near_far(300, 100_000));
    let mut frame = FrameOffers::start_at(&lights, live);
    let retained_effects = frame.lighting.effects().unwrap().clone();
    let wide = (pose(6), near_far(300, 200_000));
    assert_lit_view(
        &frame.next(&lights, Some(wide)),
        wide,
        &[10_000, 40_000, 150_000],
    );

    // An offscreen draw also leaves the wide offer queued. Refusal discards both offers.
    frame.draw(&RetainedEvent::RenderedOffscreen { frame: 1 });
    let compatible = (pose(7), near_far(300, 120_000));
    assert_lit_view(
        &frame.next(&lights, Some(compatible)),
        compatible,
        &[10_000, 40_000],
    );
    frame.refuse(live, &retained_effects);

    let updates = frame.next(&lights, None);
    let [RetainedUpdate::CameraWithShadowPolicy { pose, lens, .. }] = &updates[..] else {
        panic!("retry the 120 m lens against the live splits ending at 40 m");
    };
    assert_eq!((*pose, *lens), compatible);
    assert!(frame.next(&lights, None).is_empty());
}

#[test]
fn empty_retry_lights_the_retained_view_and_keeps_the_game_lens_pending() {
    let lights = presented(&[(sun(1.0), Quat::IDENTITY)]);
    let brighter = presented(&[(sun(2.0), Quat::IDENTITY)]);
    let live = (pose(1), near_far(300, 200_000));
    let short = (pose(2), near_far(300, 100_000));
    let mut frame = FrameOffers::start_at(&lights, live);
    let installed = frame.lighting.effects().unwrap().clone();
    frame.next(&lights, Some(short));
    frame.refuse(live, &installed);
    frame.lighting.allocation_changed();

    // The empty frame still changes the sun and turns shadows off.
    let updates = frame.offer(&brighter, FrameCamera::Retain, Some(false));
    assert_lit_view(&updates, live, &[10_000, 40_000, 150_000]);
    let [
        RetainedUpdate::Settings(effects),
        RetainedUpdate::CameraWithShadowPolicy { shadow_policy, .. },
    ] = &updates[..]
    else {
        unreachable!()
    };
    assert_eq!(effects.sun().irradiance_micro, 2_000_000);
    assert_eq!(*shadow_policy, Some(CameraShadowPolicy::Disabled));
    assert!(
        frame
            .offer(&brighter, FrameCamera::Retain, Some(false))
            .is_empty()
    );
    assert_lit_view(&frame.next(&brighter, None), short, &[10_000, 40_000]);
    assert!(frame.next(&brighter, None).is_empty());
}
