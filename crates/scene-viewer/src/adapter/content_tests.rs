#[test]
fn selected_effects_supply_initial_capture_readiness() {
    let mut options = crate::tests::options();
    options.size = [64, 32];
    let mut host = RetainedHost::with_initial_content(options, |_| {
        let scene = crate::tests::scene(false);
        let effects = scene
            .effects()
            .unwrap()
            .clone()
            .with_ssr(worldrunner_render_plan::SceneSsr::default())
            .unwrap();
        let scene = scene
            .with_objects_and_effects(vec![], Some(effects))
            .unwrap();
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene,
            settings: Some(super::tests::settings()),
        })
    })
    .unwrap();
    host.request_capture_recipe(0, recipe(CaptureOutput::SsrConfidence))
        .unwrap();
    host.resolve_initial_content(InitialContext {
        adapter: &identity(),
        surface_extent: [64, 32],
        display: None,
        presentable_backends: None,
    })
    .unwrap();
    assert!(host.render.readiness.metadata.capture_features[3]);
    assert!(!host.render.readiness.metadata.capture_features[4]);
    assert_eq!(host.render.captures.recipes[&0].frame_samples, 4);
    assert_eq!(host.accepted_generation(), 0);
}

#[test]
fn supplied_object_and_decal_ids_start_at_authored_indices() {
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), |_| {
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: content_scene(),
            settings: None,
        })
    })
    .unwrap();
    assert_eq!(host.object(crate::ObjectId(0)), None);
    host.resolve_initial_content(InitialContext {
        adapter: &identity(),
        surface_extent: [64, 32],
        display: None,
        presentable_backends: None,
    })
    .unwrap();
    let expected = content_scene();
    for (index, object) in expected.geometry().objects().iter().enumerate() {
        assert_eq!(host.object(crate::ObjectId(index as u64)), Some(*object));
    }
    assert_eq!(host.accepted_generation(), 0);
    assert_eq!(host.ready_generation(), 0);
    host.apply(crate::RetainedUpdate::Decal(crate::DecalUpdate::Remove(0)))
        .unwrap();
    assert!(host.scene().decals().is_empty());
}

fn content_scene() -> worldrunner_render_plan::RenderScene {
    use worldrunner_render_plan::*;
    let decal = SceneDecal {
        priority: 0,
        transform: SceneTransform::IDENTITY,
        dimensions_millimeters: [1000; 3],
        material: MaterialHandle::from_raw(0),
        axis: SceneDecalAxis::Z,
        edge_fade_micro: 0,
        angle_cutoff_micro: 0,
        angle_fade_micro: 0,
        receivers: SceneDecalReceivers::ALL,
        mapping: SceneDecalMapping::default(),
        write_mask: SceneDecalWriteMask::default(),
        alpha_test_cutoff_micro: None,
        color_modifier: SceneDecalColorModifier::default(),
    };
    crate::renderer::retained_tests::source()
        .with_decals(vec![decal])
        .unwrap()
}

#[test]
fn concrete_startup_without_callback_preserves_scene_options_and_pool() {
    let scene = crate::renderer::retained_tests::source();
    let mut host = crate::RetainedHost::new(scene.clone(), crate::tests::options()).unwrap();
    let options = format!("{:?}", host.options());
    let pool = host.capture_pool_bytes();
    host.resolve_initial_content(InitialContext {
        adapter: &identity(),
        surface_extent: [64, 32],
        display: None,
        presentable_backends: None,
    })
    .unwrap();
    assert_eq!(host.initial_scene(), &scene);
    assert_eq!(host.scene(), &scene);
    assert_eq!(format!("{:?}", host.options()), options);
    assert_eq!(host.capture_pool_bytes(), pool);
    assert_eq!(host.accepted_generation(), 0);
}

#[test]
fn deferred_capture_admission_preserves_generation_and_capacity_checks() {
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), |_| {
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: crate::tests::scene(false),
            settings: None,
        })
    })
    .unwrap()
    .with_capture_limit(1)
    .unwrap();
    assert!(matches!(
        host.request_capture(1),
        Err(crate::CaptureRequestError::UnknownGeneration { generation: 1 })
    ));
    assert_eq!(host.request_capture(0).unwrap(), 0);
    assert!(matches!(
        host.request_capture(0),
        Err(crate::CaptureRequestError::BackPressure { limit: 1 })
    ));
    assert!(matches!(
        host.apply_with_pages(crate::RetainedUpdate::Objects(vec![])),
        Err(ViewerError::InitialSceneUnavailable)
    ));
    host.resolve_initial_content(InitialContext {
        adapter: &identity(),
        surface_extent: [64, 32],
        display: None,
        presentable_backends: None,
    })
    .unwrap();
    assert_eq!(host.render.captures.waiting.len(), 1);
    assert!(host.view().unwrap().is_some());
}

#[test]
fn selected_invalid_options_and_page_dependencies_fail_startup() {
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), |_| {
        let settings = FrameSettings {
            presentation_budget: crate::PresentationBudget(0).into(),
            ..super::tests::settings()
        };
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: crate::tests::scene(false),
            settings: Some(settings),
        })
    })
    .unwrap();
    assert!(matches!(
        host.resolve_initial_content(InitialContext {
            adapter: &identity(),
            surface_extent: [64, 32],
            display: None,
            presentable_backends: None,
        }),
        Err(ViewerError::InvalidOptions(_))
    ));
    assert!(host.initial_scene.is_none());
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), |_| {
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: crate::tests::scene(false),
            settings: None,
        })
    })
    .unwrap();
    host.request_capture_with_pages(0).unwrap();
    assert!(matches!(
        host.resolve_initial_content(InitialContext {
            adapter: &identity(),
            surface_extent: [64, 32],
            display: None,
            presentable_backends: None,
        }),
        Err(ViewerError::Capture(
            crate::CaptureRequestError::PagingDisabled { generation: 0 }
        ))
    ));
}

use super::*;
use crate::{CaptureJitter, CaptureOutput, RetainedCaptureRecipe, RetainedHost, ViewerError};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn identity() -> AdapterIdentity {
    AdapterIdentity {
        name: "selected".into(),
        class: AdapterClass::Integrated,
        backend: wgpu::Backend::Metal,
        memory: None,
    }
}

#[test]
fn supplier_is_deferred_once_and_uses_selected_settings() {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let mut options = crate::tests::options();
    options.size = [64, 32];
    options.capture_pool = crate::CapturePoolPolicy::Derived {
        recipes: vec![recipe(CaptureOutput::LinearHdr)],
        max_extent: options.size,
        headroom_bytes: 0,
        granularity_bytes: 1,
        cap_bytes: None,
    };
    let mut host = RetainedHost::with_initial_content(options, move |selected| {
        assert_eq!(selected.adapter, &identity());
        observed.fetch_add(1, Ordering::SeqCst);
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: crate::renderer::retained_tests::source(),
            settings: Some(super::tests::settings()),
        })
    })
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(host.objects().count(), 0);
    assert!(host.view().unwrap().is_none());
    assert!(matches!(
        host.apply(crate::RetainedUpdate::Objects(vec![])),
        Err(ViewerError::InitialSceneUnavailable)
    ));
    host.request_capture_recipe(0, recipe(CaptureOutput::LinearHdr))
        .unwrap();
    host.resolve_initial_content(InitialContext {
        adapter: &identity(),
        surface_extent: [64, 32],
        display: None,
        presentable_backends: None,
    })
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        host.objects().count(),
        crate::renderer::retained_tests::source()
            .geometry()
            .objects()
            .len()
    );
    assert_eq!(host.options().shadows, super::tests::settings().shadows);
    assert_eq!(
        host.options().frame_profile,
        super::tests::settings().frame_profile
    );
    let expected = host
        .options
        .capture_pool
        .effective_bytes(4, wgpu::TextureFormat::R32Float)
        .unwrap();
    assert_eq!(host.capture_pool_bytes(), expected);
    assert_eq!(host.render.captures.recipes[&0].frame_samples, 4);
}

fn recipe(output: CaptureOutput) -> RetainedCaptureRecipe {
    RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![output],
        64 * 1024 * 1024,
    )
    .unwrap()
}

#[test]
fn supplier_failure_is_typed_and_not_repeated() {
    let mut host =
        RetainedHost::with_initial_content(crate::tests::options(), |_| Err("rejected".into()))
            .unwrap();
    assert!(
        matches!(host.resolve_initial_content(InitialContext { adapter: &identity(), surface_extent: [64, 32], display: None, presentable_backends: None }), Err(ViewerError::InitialContent(message)) if message == "rejected")
    );
    assert!(matches!(
        host.resolve_initial_content(InitialContext {
            adapter: &identity(),
            surface_extent: [64, 32],
            display: None,
            presentable_backends: None,
        }),
        Err(ViewerError::InitialSceneUnavailable)
    ));
}

#[test]
fn supplier_validates_pending_captures() {
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), |_| {
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: crate::tests::scene(false),
            settings: None,
        })
    })
    .unwrap();
    host.request_capture_recipe(0, recipe(CaptureOutput::SsrConfidence))
        .unwrap();
    assert!(matches!(
        host.resolve_initial_content(InitialContext {
            adapter: &identity(),
            surface_extent: [64, 32],
            display: None,
            presentable_backends: None,
        }),
        Err(ViewerError::Capture(
            crate::CaptureRequestError::FeatureUnavailable { .. }
        ))
    ));
}

#[test]
fn startup_and_replacement_validate_the_same_content() {
    use worldrunner_render_plan::SceneSsr;
    let good_camera = crate::tests::START_CAMERA;
    let mut invalid_pose = good_camera;
    invalid_pose.pose.eye_millimeters = invalid_pose.pose.target_millimeters;
    assert!(matches!(
        admit(
            crate::tests::options(),
            candidate(crate::tests::scene(false), invalid_pose, None)
        ),
        Err(ViewerError::InvalidOptions(
            "initial pose is outside orbit limits"
        ))
    ));
    let mut invalid_lens = good_camera;
    invalid_lens.lens.near_plane_millimeters = 0;
    assert!(matches!(
        admit(
            crate::tests::options(),
            candidate(crate::tests::scene(false), invalid_lens, None)
        ),
        Err(ViewerError::View(_))
    ));
    assert!(matches!(
        admit(
            crate::tests::options(),
            candidate(unsupported_decal_scene(), good_camera, None)
        ),
        Err(ViewerError::Draw(
            worldrunner_render_scene::draw::DrawError::Frame(
                worldrunner_render_scene::frame::FrameError::UnsupportedEffect(
                    "unsupported decal material effect"
                )
            )
        ))
    ));
    let mut options = crate::tests::options();
    options.ssr = Some(SceneSsr {
        max_distance_millimeters: 0,
        ..SceneSsr::default()
    });
    assert!(matches!(
        admit(
            options,
            candidate(crate::tests::scene(false), good_camera, None)
        ),
        Err(ViewerError::Driver(_))
    ));
    check_candidate_capture_pool();
}

fn candidate(
    scene: worldrunner_render_plan::RenderScene,
    camera: SceneStartCamera,
    settings: Option<FrameSettings>,
) -> SceneContent {
    SceneContent {
        scene,
        camera,
        game: crate::GameRendering::default(),
        settings,
    }
}

fn admit(
    options: crate::ViewerOptions,
    content: SceneContent,
) -> Result<RetainedHost, ViewerError> {
    let mut host = RetainedHost::with_initial_content(options, |_| Ok(content))?;
    host.resolve_initial_content(InitialContext {
        adapter: &identity(),
        surface_extent: [64, 32],
        display: None,
        presentable_backends: None,
    })?;
    Ok(host)
}

fn unsupported_decal_scene() -> worldrunner_render_plan::RenderScene {
    let scene = content_scene();
    let material = scene.resources().materials()[0]
        .with_translucency(1)
        .unwrap();
    scene
        .with_resources(
            worldrunner_render_plan::SceneResources::new(
                scene.resources().textures().to_vec(),
                vec![material],
            )
            .unwrap(),
            scene.geometry().clone(),
            scene.effects().cloned(),
        )
        .unwrap()
}

fn candidate_capture_scenes() -> (
    worldrunner_render_plan::RenderScene,
    worldrunner_render_plan::RenderScene,
) {
    use worldrunner_render_plan::*;
    let scene = crate::tests::scene(false);
    let ao_effects = SceneEffects::new(SceneEffectsParts {
        ssao: Some(SceneSsao {
            receiver: SceneSsaoReceiver::DepthAwareGather,
            depth_footprint: SceneSsaoDepthFootprint::default(),
            kernel: SceneSsaoKernel::Hemisphere,
            filter: SceneSsaoFilter::DepthAwareBox,
            sample_count: 4,
            bias_millimeters: 1,
            radius_millimeters: 100,
            intensity_micro: 1_000_000,
            horizon_angle_millidegrees: 90_000,
        }),
        ..crate::tests::effects_parts(false)
    })
    .unwrap();
    let gathered = scene
        .with_objects_and_effects(vec![], Some(ao_effects))
        .unwrap();
    (scene, gathered)
}

fn check_candidate_capture_pool() {
    let mut options = crate::tests::options();
    let extent = [64, 32];
    let mut recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![
            CaptureOutput::AmbientOcclusion,
            CaptureOutput::SsrConfidence,
        ],
        64 * 1024 * 1024,
    )
    .unwrap();
    options.capture_pool = crate::CapturePoolPolicy::Derived {
        recipes: vec![recipe.clone()],
        max_extent: extent,
        headroom_bytes: 0,
        granularity_bytes: 1,
        cap_bytes: None,
    };
    let (scene, gathered) = candidate_capture_scenes();
    let mut camera = crate::tests::START_CAMERA;
    camera.pose.eye_millimeters[0] = 1000;
    camera.lens.vertical_fov_millidegrees = 45_000;
    camera.convention = worldrunner_camera::ViewConvention {
        handedness: worldrunner_camera::ViewHandedness::DirectXLeftHanded,
    };
    let baseline = admit(options.clone(), candidate(scene.clone(), camera, None)).unwrap();
    let settings = super::tests::settings();
    let msaa = admit(options.clone(), candidate(scene, camera, Some(settings))).unwrap();
    let host = admit(options.clone(), candidate(gathered, camera, Some(settings))).unwrap();
    assert_eq!(baseline.options().frame_profile, options.frame_profile);
    assert_eq!(host.options().pose, camera.pose);
    assert_eq!(host.options().camera, camera.lens);
    assert_eq!(host.options().camera_convention, camera.convention);
    assert_eq!(host.options().size, options.size);
    assert_eq!(host.size(), extent);
    assert_eq!(host.options().frame_profile, settings.frame_profile);
    assert!(msaa.capture_pool_bytes() > baseline.capture_pool_bytes());
    assert!(host.capture_pool_bytes() > msaa.capture_pool_bytes());
    recipe.frame_samples = 4;
    recipe.ao_format = wgpu::TextureFormat::Rg32Float;
    assert_eq!(
        host.capture_pool_bytes(),
        recipe.storage_requirement(extent).unwrap()
    );
}
