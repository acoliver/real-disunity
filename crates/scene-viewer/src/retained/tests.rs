#[test]
fn environment_intensity_updates_are_retained_without_gpu_work() {
    let mut options = crate::tests::options();
    options.frame_profile = crate::FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let mut host = RetainedHost::new(crate::renderer::retained_tests::source(), options).unwrap();
    let (initial, mut environment) = install_environment_resources(&mut host);
    for intensity in [0, 1_000_000, 64_000_000] {
        environment.specular_intensity_micro = intensity;
        let effects = initial.clone().with_environment(Some(environment));
        host.apply(RetainedUpdate::Settings(Box::new(effects)))
            .unwrap();
        assert_eq!(
            host.scene().effects().unwrap().environment(),
            Some(environment)
        );
        assert_eq!(host.ready_generation(), 0);
    }
    let generation = host.accepted_generation();
    environment.specular_intensity_micro = 64_000_001;
    assert!(
        host.apply(RetainedUpdate::Settings(Box::new(
            initial.with_environment(Some(environment))
        )))
        .is_err()
    );
    assert_eq!(host.accepted_generation(), generation);
    assert_eq!(
        host.scene()
            .effects()
            .unwrap()
            .environment()
            .unwrap()
            .specular_intensity_micro,
        64_000_000
    );
}

fn celestial_mesh(direction: SceneDirection) -> SceneCelestialMesh {
    SceneCelestialMesh {
        lighting: SceneCelestialLighting::NEUTRAL,
        tint: SceneTint::WHITE,
        anchor_millimeters: None,
        direction,
        angular_radius_millidegrees: 500,
        distance_millimeters: 10_000,
        model_radius_millimeters: 1_000,
        rotation: SceneRotation::IDENTITY,
        mesh: MeshHandle::from_raw(0),
        material: MaterialHandle::from_raw(0),
    }
}

fn dome_effects(initial: &SceneEffects) -> SceneEffects {
    SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: SceneSky::DomeTexture {
            texture: TextureHandle::from_raw(0),
        },
        sun: *initial.sun(),
        ambient: *initial.ambient(),
        shadows: initial.shadows().clone(),
        ssao: None,
        camera: *initial.camera(),
        grading: *initial.grading(),
        post: vec![],
        anti_alias: *initial.anti_alias(),
    })
    .unwrap()
    .with_atmosphere(initial.atmosphere().unwrap().clone())
    .unwrap()
}

use worldrunner_render_plan::*;

#[test]
fn atmospheric_settings_are_prepared_in_generation_order() {
    let mut host = host();
    let base = host.scene().effects().unwrap().clone();
    let atmosphere = policy_atmosphere();
    let initial = base.clone().with_atmosphere(atmosphere.clone()).unwrap();
    host.scene = Some(
        RenderScene::new(SceneParts {
            resources: host.scene().resources().clone(),
            geometry: host.scene().geometry().clone(),
            terrain: None,
            effects: Some(initial.clone()),
        })
        .unwrap(),
    );
    host.apply(RetainedUpdate::Settings(Box::new(initial.clone())))
        .unwrap();
    let mut generation = host.accepted_generation();
    let mut background = atmosphere.clone();
    background.horizon_radiance_micro = [300_000; 3];
    let mut disc = atmosphere.clone();
    disc.discs.push(SceneCelestialDisc {
        direction: initial.sun().direction,
        angular_radius_millidegrees: 500,
        rotation_millidegrees: 0,
        texture: None,
        radiance_micro: [1_000_000; 3],
    });
    let mut mesh = atmosphere;
    mesh.meshes.push(celestial_mesh(initial.sun().direction));
    let dome = dome_effects(&initial);
    for effects in [
        base.clone().with_atmosphere(background).unwrap(),
        base.clone().with_atmosphere(disc).unwrap(),
        base.with_atmosphere(mesh).unwrap(),
        dome,
    ] {
        host.apply(RetainedUpdate::Settings(Box::new(effects.clone())))
            .unwrap();
        generation += 1;
        assert_eq!(host.accepted_generation(), generation);
        assert_eq!(host.ready_generation(), 0);
        assert_eq!(host.scene().effects(), Some(&effects));
    }
}

use super::*;

fn host() -> RetainedHost {
    RetainedHost::new(
        crate::renderer::retained_tests::source(),
        crate::tests::options(),
    )
    .unwrap()
}

#[test]
fn cpu_consumer_receives_update_and_frame_without_gpu() {
    struct Consumer(usize);
    impl RetainedDriver for Consumer {
        fn update(&mut self, host: &mut RetainedHost, tick: &RetainedTick) -> Result<(), String> {
            self.0 += 1;
            assert_eq!(tick.frame, 0);
            host.apply(RetainedUpdate::Camera {
                convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
                pose: crate::tests::options().pose,
                lens: crate::tests::options().camera,
            })
            .map_err(|error| error.to_string())
        }
        fn event(
            &mut self,
            _host: &mut crate::RetainedEventHost<'_>,
            _event: &RetainedEvent,
        ) -> Result<(), String> {
            Ok(())
        }
    }
    let mut consumer = Consumer(0);
    let mut host = host();
    consumer
        .update(
            &mut host,
            &RetainedTick {
                frame: 0,
                elapsed: Duration::ZERO,
                dt: Duration::ZERO,
            },
        )
        .unwrap();
    consumer
        .event(
            &mut RetainedEventHost { host: &mut host },
            &RetainedEvent::Presented { frame: 0 },
        )
        .unwrap();
    assert_eq!(consumer.0, 1);
    assert!(host.view().unwrap().is_some());
}

#[test]
fn minimize_resize_and_recreation_preserve_scene() {
    let mut host = host();
    host.input(RetainedInput::Resized([0, 600]));
    assert!(host.view().unwrap().is_none());
    host.input(RetainedInput::Resized([320, 240]));
    assert_eq!(
        host.view().unwrap().unwrap().viewport(),
        Viewport {
            width: 320,
            height: 240
        }
    );
    host.input(RetainedInput::SurfaceRecreated);
    assert_eq!(host.size(), [320, 240]);
    host.input(RetainedInput::Occluded(true));
    assert!(host.view().unwrap().is_none());
    host.input(RetainedInput::Occluded(false));
    assert!(host.view().unwrap().is_some());
}

#[test]
fn focus_loss_emits_releases_in_stable_order_and_clears_held_keys() {
    let mut host = host();
    for key in ["w", "a"] {
        host.input(RetainedInput::Key {
            key: key.into(),
            logical: crate::LogicalKey::Character(key.into()),
            physical: if key == "a" {
                crate::KeyCode::KeyA
            } else {
                crate::KeyCode::KeyW
            }
            .into(),
            pressed: true,
            repeat: false,
        });
    }
    let events = host.input(RetainedInput::Focused(false));
    assert_eq!(
        events,
        vec![
            RetainedInput::PointerCancelled,
            RetainedInput::Key {
                key: "a".into(),
                logical: crate::LogicalKey::Character("a".into()),
                physical: crate::KeyCode::KeyA.into(),
                pressed: false,
                repeat: false
            },
            RetainedInput::Key {
                key: "w".into(),
                logical: crate::LogicalKey::Character("w".into()),
                physical: crate::KeyCode::KeyW.into(),
                pressed: false,
                repeat: false
            },
            RetainedInput::Focused(false),
        ]
    );
    assert!(!host.key_held("a"));
    assert!(!host.key_held("w"));
    assert_eq!(
        host.input(RetainedInput::Focused(false)),
        vec![RetainedInput::Focused(false)]
    );
}

fn policy_atmosphere() -> SceneAtmosphere {
    SceneAtmosphere {
        celestial_composition: worldrunner_render_plan::SceneCelestialComposition::Inherit,
        celestial_exposure_micro: None,
        background_depth_policy:
            worldrunner_render_plan::SceneBackgroundDepthPolicy::ConstantDistance,
        scattering: None,
        horizon_radiance_micro: [100_000; 3],
        zenith_radiance_micro: [200_000; 3],
        gradient_exponent_micro: 1_000_000,
        sun_angular_radius_millidegrees: 0,
        fog: None,
        discs: vec![],
        meshes: vec![],
        background_distance_millimeters: 100_000,
    }
}

#[test]
fn camera_convention_is_validated_queued_published_and_retained_on_resize() {
    use worldrunner_camera::{ViewConvention, ViewHandedness};
    let left = ViewConvention {
        handedness: ViewHandedness::DirectXLeftHanded,
    };
    let mut options = crate::tests::options();
    options.camera_convention = left;
    let mut host = RetainedHost::new(crate::renderer::retained_tests::source(), options).unwrap();
    let initial = host.view().unwrap().unwrap();
    assert_eq!(initial.resolved_view().convention(), left);
    let pose = host.options.pose;
    let lens = host.options.camera;
    let invalid = CameraPose {
        target_millimeters: pose.eye_millimeters,
        ..pose
    };
    assert!(
        host.apply(RetainedUpdate::Camera {
            pose: invalid,
            lens,
            convention: worldrunner_camera::ViewConvention::RIGHT_HANDED
        })
        .is_err()
    );
    assert_eq!(host.accepted_generation(), 0);
    assert_eq!(host.options.camera_convention, left);
    host.apply(RetainedUpdate::Camera {
        pose,
        lens,
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
    })
    .unwrap();
    assert_eq!(host.view().unwrap().unwrap(), initial);
    host.render.readiness.publish_front();
    let right = host.view().unwrap().unwrap();
    assert_camera_mirror_and_default_bytes(&initial, &right, pose, lens);
    host.apply(RetainedUpdate::Camera {
        pose,
        lens,
        convention: left,
    })
    .unwrap();
    host.render.readiness.publish_front();
    host.input(RetainedInput::Resized([0, 0]));
    assert!(host.view().unwrap().is_none());
    host.input(RetainedInput::Resized([48, 32]));
    let resized = host.view().unwrap().unwrap();
    assert_eq!(resized.resolved_view().convention(), left);
    assert_eq!(
        resized.viewport(),
        Viewport {
            width: 48,
            height: 32
        }
    );
}

fn assert_camera_mirror_and_default_bytes(
    initial: &SceneView,
    right: &SceneView,
    pose: CameraPose,
    lens: SceneCamera,
) {
    let legacy = SceneView::new(pose, lens, right.viewport()).unwrap();
    assert_eq!(*right, legacy);
    assert_eq!(
        worldrunner_render_scene::frame::FrameUniform::unlit(right).to_bytes(),
        worldrunner_render_scene::frame::FrameUniform::unlit(&legacy).to_bytes()
    );
    let point = glam::Vec3::new(0.4, 0.0, 0.0);
    let a = initial.resolved_view().world_to_screen(point).unwrap();
    let b = right.resolved_view().world_to_screen(point).unwrap();
    // Eye (0,-2,2), target zero: +X is right, depth is sqrt(8), vertical FOV 60 degrees.
    let size = glam::DVec2::new(
        f64::from(right.viewport().width),
        f64::from(right.viewport().height),
    )
    .as_vec2();
    let offset = 0.4 * size.y / (2.0 * 8.0f32.sqrt() * (std::f32::consts::PI / 6.0).tan());
    assert!((b.x - (size.x * 0.5 + offset)).abs() < 0.001);
    assert!((a.x - (size.x * 0.5 - offset)).abs() < 0.001);
    assert!((b.y - size.y * 0.5).abs() < 0.001);
    assert!(
        (a.x + b.x
            - glam::DVec2::splat(f64::from(right.viewport().width))
                .as_vec2()
                .x)
            .abs()
            < 0.001
    );
}

fn install_environment_resources(host: &mut RetainedHost) -> (SceneEffects, SceneEnvironment) {
    let mut textures = host.scene().resources().textures().to_vec();
    let cube = TextureHandle::from_raw(u32::try_from(textures.len()).unwrap());
    textures.push(SceneTexture::SpecularCube(
        SceneSpecularCube::rgba16_float(1, 1, vec![0; 48].into()).unwrap(),
    ));
    let brdf_lut = TextureHandle::from_raw(u32::try_from(textures.len()).unwrap());
    textures.push(SceneTexture::Texels {
        format: TexelFormat::Rg16Float,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![0; 4].into(),
    });
    let resources =
        SceneResources::new(textures, host.scene().resources().materials().to_vec()).unwrap();
    let initial = host
        .scene()
        .effects()
        .unwrap()
        .clone()
        .with_ssr(SceneSsr::default())
        .unwrap();
    host.scene = Some(
        host.scene()
            .with_resources(
                resources,
                host.scene().geometry().clone(),
                Some(initial.clone()),
            )
            .unwrap(),
    );
    let environment = SceneEnvironment::new(
        cube,
        brdf_lut,
        SceneSpecularConvention::default(),
        SceneEnvironmentConsumers::Reflections,
    );
    (initial, environment)
}
