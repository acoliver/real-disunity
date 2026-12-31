use super::*;
use crate::RetainedEvent;
use crate::retained::resource_edits::tests::{combined, material_on, mesh, object, texture};
use crate::{
    CaptureJitter, CaptureOutput, CaptureRequestError, FrameSettings, RetainedCaptureRecipe,
    SceneContent,
};
use std::sync::Arc;
use worldrunner_render_plan::{RenderScene, SceneAppend};
use worldrunner_render_scene::simulation::UiOverlay;
use worldrunner_world_simulation::ui::contribution::UiRenderPlan;

fn replacement() -> SceneContent {
    let mut camera = crate::tests::START_CAMERA;
    camera.pose.eye_millimeters[1] -= 1000;
    let decal = crate::retained::decals::test_decal();
    let source = crate::renderer::retained_tests::source()
        .with_decals(vec![decal])
        .unwrap();
    let effects = SceneEffects::new(worldrunner_render_plan::SceneEffectsParts {
        ssao: Some(worldrunner_render_plan::SceneSsao {
            receiver: worldrunner_render_plan::SceneSsaoReceiver::DepthAwareGather,
            depth_footprint: worldrunner_render_plan::SceneSsaoDepthFootprint::default(),
            kernel: worldrunner_render_plan::SceneSsaoKernel::Hemisphere,
            filter: worldrunner_render_plan::SceneSsaoFilter::DepthAwareBox,
            sample_count: 4,
            bias_millimeters: 1,
            radius_millimeters: 100,
            intensity_micro: 1_000_000,
            horizon_angle_millidegrees: 90_000,
        }),
        ..crate::tests::effects_parts(false)
    })
    .unwrap()
    .with_ssr(worldrunner_render_plan::SceneSsr::default())
    .unwrap();
    SceneContent {
        scene: source
            .with_objects_and_effects(source.geometry().objects().to_vec(), Some(effects))
            .unwrap(),
        camera,
        game: crate::GameRendering::default(),
        settings: Some(FrameSettings {
            frame_profile: crate::FrameProfile::Hdr {
                samples: 4,
                tone_map: crate::ToneMap::Reinhard,
            },
            shadows: Some(crate::renderer::retained_tests::shadow_settings()),
        }),
    }
}

fn overlay() -> Arc<UiOverlay> {
    Arc::new(
        UiOverlay::new(UiRenderPlan {
            layout: worldrunner_world_simulation::ui::UiLayout {
                viewport: glam::UVec2::ONE,
                rects: vec![],
            },
            texts: vec![],
            graphics: vec![],
        })
        .unwrap(),
    )
}

fn recipe() -> RetainedCaptureRecipe {
    RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::SsrConfidence],
        u64::MAX,
    )
    .unwrap()
}

fn seeded_host() -> (RetainedHost, Arc<UiOverlay>) {
    let mut options = crate::tests::options();
    options.capture_pool = crate::CapturePoolPolicy::Derived {
        recipes: vec![recipe()],
        max_extent: options.size,
        headroom_bytes: 0,
        granularity_bytes: 1,
        cap_bytes: None,
    };
    let mut host =
        RetainedHost::with_preparation_limit(crate::renderer::retained_tests::source(), options, 3)
            .unwrap();
    host.apply(RetainedUpdate::Decal(crate::DecalUpdate::Add {
        id: 99,
        decal: crate::retained::decals::test_decal(),
    }))
    .unwrap();
    host.publish_front();
    let overlay = overlay();
    host.apply(RetainedUpdate::Ui(Arc::clone(&overlay)))
        .unwrap();
    host.publish_front();
    let view = host.view().unwrap().unwrap();
    host.render.readiness.world_view = Some(view);
    host.render.readiness.shadow_policy = Some(crate::CameraShadowPolicy::Disabled);
    host.picking.windowless = true;
    host.render.present_captured_pick(view.resolved_view());
    host.apply_render_effects();
    assert_eq!(
        host.pick([400.0, 300.0], |_| true).unwrap().hit.object,
        ObjectId(0)
    );
    (host, overlay)
}

fn assert_committed(host: &mut RetainedHost, content: &SceneContent, overlay: &Arc<UiOverlay>) {
    assert_eq!(host.scene(), &content.scene);
    assert!(host.initial_scene.is_none());
    assert!(!host.objects_stale);
    assert_eq!(host.object(ObjectId(99)), None);
    assert_eq!(
        host.object(ObjectId(0)),
        Some(content.scene.geometry().objects()[0])
    );
    assert_eq!(host.decals, [(0, content.scene.decals()[0])].into());
    assert!(host.picking.windowless);
    assert!(host.presented_view().is_none());
    assert!(host.pick([400.0, 300.0], |_| true).is_none());
    assert!(host.render.readiness.world_view.is_none());
    assert!(host.render.readiness.shadow_policy.is_none());
    assert_eq!(
        host.render.readiness.camera_history.reset_reason(),
        crate::TemporalHistoryReset::CameraCut
    );
    assert!(Arc::ptr_eq(
        host.render.readiness.overlay.as_ref().unwrap(),
        overlay
    ));
    assert_eq!(host.options.pose, content.camera.pose);
    assert_eq!(
        host.options.frame_profile,
        content.settings.unwrap().frame_profile
    );
    assert_eq!(host.options.shadows, content.settings.unwrap().shadows);
    assert_eq!(
        host.options.render_clock,
        crate::RenderClock::Fixed(Duration::from_secs(3))
    );
    assert_eq!(
        host.render.readiness.metadata.capture_ao_format,
        wgpu::TextureFormat::Rg32Float
    );
    let view = host.view().unwrap().unwrap();
    host.render.present_captured_pick(view.resolved_view());
    host.apply_render_effects();
    let hit = host.pick([400.0, 300.0], |_| true).unwrap();
    assert_eq!((hit.hit.object, hit.generation), (ObjectId(0), 4));
}

#[test]
fn replace_scene_uses_one_slot_and_commits_all_fields_together() {
    let (mut host, prior_ui) = seeded_host();
    let content = replacement();
    let old = host.scene().clone();
    let old_pool = host.capture_pool_bytes();
    let (resume, blocked) = mpsc::channel();
    host.preparation_hook = Some(Box::new(move || {
        let _ = blocked.recv();
    }));
    let object = host.object(ObjectId(0)).unwrap();
    host.apply(RetainedUpdate::Add {
        id: ObjectId(99),
        object,
    })
    .unwrap();
    let capture = host.request_capture(3).unwrap();
    host.apply(RetainedUpdate::ReplaceScene(Box::new(content.clone())))
        .unwrap();
    assert_eq!(host.preparations_in_flight(), 2);
    assert_eq!(host.object(ObjectId(99)), Some(object));
    assert_eq!(host.scene(), &old);
    assert_eq!(host.capture_pool_bytes(), old_pool);
    assert_eq!(host.options().frame_profile, crate::tests::CLAMP);
    let next_ui = overlay();
    host.apply(RetainedUpdate::Ui(Arc::clone(&next_ui)))
        .unwrap();
    assert!(matches!(
        host.apply(RetainedUpdate::Ui(overlay())),
        Err(ViewerError::BackPressure { limit: 3 })
    ));
    assert!(matches!(
        host.apply(RetainedUpdate::Remove(ObjectId(99))),
        Err(ViewerError::PendingScene { generation: 4 })
    ));
    host.publish_front();
    assert_eq!(host.render.readiness.published, 3);
    assert!(host.publication_blocked());
    let front = host.render.readiness.queue.front_mut().unwrap();
    assert!(front.poll_scene().is_pending());
    resume.send(()).unwrap();
    let prepared = front
        .scene
        .as_ref()
        .unwrap()
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(prepared.scene(), &content.scene);
    assert!(host.publication_blocked());
    assert_eq!(host.render.captures.waiting.pop_front().unwrap().0, capture);
    assert!(!host.publication_blocked());
    host.set_render_clock(crate::RenderClock::Fixed(Duration::from_secs(3)));
    host.publish_front();
    assert_eq!(
        (host.render.readiness.published, host.ready_generation()),
        (4, 4)
    );
    assert!(host.capture_pool_bytes() > old_pool);
    assert_committed(&mut host, &content, &prior_ui);
    let recipe_id = host.request_capture_recipe(5, recipe()).unwrap();
    assert_eq!(host.render.captures.recipes[&recipe_id].frame_samples, 4);
    host.publish_front();
    assert_eq!(host.ready_generation(), 5);
    assert!(Arc::ptr_eq(
        host.render.readiness.overlay.as_ref().unwrap(),
        &next_ui
    ));
    assert_eq!(
        host.take_replacement_event(),
        Some(RetainedEvent::SceneReplacement {
            generation: 4,
            outcome: crate::SceneReplacementOutcome::Published,
        })
    );
    assert!(host.render.readiness.replacement_events.is_empty());
}

#[test]
fn rejected_replacement_keeps_published_scene_and_unblocks_ui() {
    let mut host = host(2);
    let old = host.scene().clone();
    let update = || RetainedUpdate::ReplaceScene(Box::new(replacement()));
    assert!(matches!(
        host.apply_with_pages(update()),
        Err(ViewerError::InvalidOptions(_))
    ));
    assert!(matches!(
        host.apply_with_geometry(update()),
        Err(ViewerError::InvalidOptions(_))
    ));
    assert_eq!(host.accepted_generation(), 0);
    host.apply(update()).unwrap();
    assert!(matches!(
        host.apply(update()),
        Err(ViewerError::PendingScene { generation: 1 })
    ));
    let ui = overlay();
    assert!(matches!(
        host.apply_with_geometry(RetainedUpdate::Ui(Arc::clone(&ui))),
        Err(ViewerError::PendingScene { generation: 1 })
    ));
    host.apply(RetainedUpdate::Ui(Arc::clone(&ui))).unwrap();
    assert_pending_captures(&mut host);
    // The renderer refuses the replacement through main; the queued UI stays in flight.
    host.reject_replacement("test admission refusal".into());
    assert_eq!(host.scene(), &old);
    assert_eq!(host.options.frame_profile, crate::tests::CLAMP);
    assert_eq!(
        (host.render.readiness.published, host.ready_generation()),
        (0, 0)
    );
    assert_eq!(
        host.preparations_in_flight(),
        1,
        "the refused replacement leaves the queued UI"
    );
    assert_eq!(
        host.request_capture_recipe(1, recipe()),
        Err(CaptureRequestError::UnknownGeneration { generation: 1 })
    );
    assert_eq!(
        host.request_capture_with_pages(1),
        Err(CaptureRequestError::UnknownGeneration { generation: 1 })
    );
    assert_eq!(
        host.request_capture_recipe(2, recipe()),
        Err(CaptureRequestError::FeatureUnavailable {
            output: CaptureOutput::SsrConfidence
        })
    );
    host.apply(camera()).unwrap();
    assert_eq!(host.accepted_generation(), 3);
    host.publish_front();
    assert_eq!(host.ready_generation(), 2);
    assert!(Arc::ptr_eq(
        host.render.readiness.overlay.as_ref().unwrap(),
        &ui
    ));
    host.publish_front();
    assert_eq!(host.ready_generation(), 3);
    assert_eq!(
        host.take_replacement_event(),
        Some(RetainedEvent::SceneReplacement {
            generation: 1,
            outcome: crate::SceneReplacementOutcome::Rejected {
                reason: "test admission refusal".into()
            },
        })
    );
    assert!(host.render.readiness.replacement_events.is_empty());
}

fn assert_pending_captures(host: &mut RetainedHost) {
    assert_eq!(
        host.request_capture_recipe(1, recipe()),
        Err(CaptureRequestError::PendingScene { generation: 1 })
    );
    assert_eq!(
        host.request_capture_with_pages(2),
        Err(CaptureRequestError::PendingScene { generation: 1 })
    );
    assert_eq!(
        host.request_capture_with_geometry(2),
        Err(CaptureRequestError::PendingScene { generation: 1 })
    );
    assert_eq!(
        host.request_capture(4),
        Err(CaptureRequestError::UnknownGeneration { generation: 4 })
    );
}

#[test]
fn first_drawable_admits_an_exact_pending_scene_replacement() {
    let mut host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    host.apply(RetainedUpdate::ReplaceScene(Box::new(replacement())))
        .unwrap();
    assert_eq!(host.accepted_generation(), 1);
    assert_eq!(host.ready_generation(), 0);
    host.request_first_presented_drawable(1).unwrap();
}

fn offer_larger_scene(host: &mut RetainedHost) -> RenderScene {
    // Distinct next handles for textures, materials and meshes: 4, 2 and 3.
    let scene = combined(
        host.scene(),
        &SceneAppend {
            textures: vec![texture(31), texture(73), texture(101)],
            materials: vec![material_on(3)],
            meshes: vec![mesh(137), mesh(293)],
        },
    );
    host.apply(RetainedUpdate::ReplaceScene(Box::new(SceneContent {
        scene: scene.clone(),
        camera: crate::tests::START_CAMERA,
        game: crate::GameRendering::default(),
        settings: None,
    })))
    .unwrap();
    let prepared = host.preparations_for_test()[0]
        .scene
        .as_ref()
        .unwrap()
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(prepared.scene(), &scene);
    scene
}

#[test]
fn first_append_uses_candidate_tables_after_scene_publication() {
    let mut host = host(2);
    let candidate = offer_larger_scene(&mut host);
    let generation = host.accepted_generation();
    host.publish_front();
    assert_eq!(
        host.take_replacement_event(),
        Some(RetainedEvent::SceneReplacement {
            generation,
            outcome: crate::SceneReplacementOutcome::Published,
        })
    );
    assert_first_append(&mut host, &candidate, [4, 2, 3]);
}

#[test]
fn first_append_uses_resident_tables_after_scene_rejection() {
    let mut host = host(2);
    let resident = host.scene().clone();
    offer_larger_scene(&mut host);
    let generation = host.accepted_generation();
    host.reject_replacement("test admission refusal".into());
    assert_eq!(
        host.take_replacement_event(),
        Some(RetainedEvent::SceneReplacement {
            generation,
            outcome: crate::SceneReplacementOutcome::Rejected {
                reason: "test admission refusal".into(),
            },
        })
    );
    assert_first_append(&mut host, &resident, [1, 1, 1]);
}

fn assert_first_append(
    host: &mut RetainedHost,
    installed: &RenderScene,
    [tex, mat, model]: [u32; 3],
) {
    assert_eq!(
        host.resource_tables(),
        Some((installed.resources(), installed.geometry().meshes()))
    );
    let append = SceneAppend {
        textures: vec![texture(199)],
        materials: vec![material_on(tex)],
        meshes: vec![mesh(401)],
    };
    let expected = combined(installed, &append);
    host.apply(RetainedUpdate::AppendResources(append)).unwrap();
    let id = ObjectId(90);
    host.apply(RetainedUpdate::Add {
        id,
        object: object(model, mat),
    })
    .unwrap();
    let added = host.object(id).unwrap();
    let (resources, meshes) = host.resource_tables().unwrap();
    assert_eq!(resources, expected.resources());
    assert_eq!(meshes, expected.geometry().meshes());
    assert_eq!(added, object(model, mat));
    assert_eq!(meshes[added.mesh().raw() as usize], mesh(401));
    let material = resources.materials()[added.material().raw() as usize];
    assert_eq!(material, material_on(tex));
    assert_eq!(
        resources.textures()[material.albedo().raw() as usize],
        texture(199)
    );
}
