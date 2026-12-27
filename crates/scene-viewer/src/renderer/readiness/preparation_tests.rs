mod callback_retry;
mod offscreen;

use super::*;
use worldrunner_render_plan::*;
use worldrunner_render_scene::{Viewport, draw::PreparedScene};

#[test]
fn replaced_declared_store_stays_charged_until_retired_owner_is_dropped() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(super::super::GpuContext::request_for_test()).unwrap();
    let retired = worldrunner_render_scene::compositor::GameResources::for_context(&context);
    retired
        .declare_buffer(
            &worldrunner_render_scene::compositor::GameBufferDeclaration {
                label: "retired declared store census",
                usage: worldrunner_render_scene::compositor::GameBufferUsage::Uniform,
                contents: &[0; 16],
            },
        )
        .unwrap();
    let current = worldrunner_render_scene::compositor::GameResources::for_context(&context);
    current
        .declare_buffer(
            &worldrunner_render_scene::compositor::GameBufferDeclaration {
                label: "current declared store census",
                usage: worldrunner_render_scene::compositor::GameBufferUsage::Uniform,
                contents: &[0; 16],
            },
        )
        .unwrap();
    let owners = context.submission().census().snapshot().owners().to_vec();
    assert!(
        owners
            .iter()
            .any(|(name, _)| name == "retired declared store census")
    );
    assert!(
        owners
            .iter()
            .any(|(name, _)| name == "current declared store census")
    );
    drop(retired);
    let owners = context.submission().census().snapshot().owners().to_vec();
    assert!(
        !owners
            .iter()
            .any(|(name, _)| name == "retired declared store census")
    );
    assert!(
        owners
            .iter()
            .any(|(name, _)| name == "current declared store census")
    );
}

#[test]
fn declared_store_charge_lasts_until_the_retired_resident_is_collected() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(super::super::GpuContext::request_for_test()).unwrap();
    let old = source(128, false);
    let next = source(4, true);
    let profile = crate::FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let mut host = RetainedHost::new(
        old.clone(),
        crate::ViewerOptions {
            size: [8, 8],
            frame_profile: profile,
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut presentation = Presentation::new(
        &context,
        crate::presentation::COLOR,
        [Viewport {
            width: 8,
            height: 8,
        }; 2],
        profile,
        old.effects(),
        &crate::presentation::PresentationPolicy {
            game: crate::GameRendering::default(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
            presentation_cap_bytes: None,
            recipes: false,
            capture_pool: crate::CapturePoolPolicy::default(),
        },
    )
    .unwrap();
    let mut resident = super::super::environment::new_resident(
        &context,
        &old,
        None,
        profile,
        &mut presentation,
        &mut crate::renderer::texture_tiers::TextureTiers::default(),
        super::super::environment::Declared::register(&context, &old_game())
            .unwrap()
            .declared,
    )
    .unwrap();
    let mut target = worldrunner_render_scene::offscreen::OffscreenTarget::new(
        context.device(),
        Viewport {
            width: 8,
            height: 8,
        },
    )
    .unwrap();
    super::tests::draw(
        &context,
        &mut resident,
        &mut presentation,
        &host,
        &mut target,
    );
    assert_census_total(&context, "old declared store census", 16);
    host.apply(crate::RetainedUpdate::ReplaceScene(Box::new(
        crate::SceneContent {
            scene: next.clone(),
            game: new_game(),
            camera: crate::tests::START_CAMERA,
            settings: Some(crate::FrameSettings {
                shadows: None,
                frame_profile: profile,
            }),
        },
    )))
    .unwrap();
    let mut streaming = Streaming::new(None, profile);
    let viewport = Viewport {
        width: 8,
        height: 8,
    };
    wait_for_retired(
        &context,
        &mut streaming,
        &mut resident,
        &mut presentation,
        &mut host,
        viewport,
    );
    assert_retirement_lifecycle(&context, &mut streaming, &mut resident, &host);
}

fn assert_retirement_lifecycle(
    context: &super::super::GpuContext,
    streaming: &mut Streaming,
    resident: &mut super::super::Resident,
    host: &RetainedHost,
) {
    assert_eq!(host.ready_generation(), 1);
    assert_eq!(streaming.retired.len(), 1);
    let serial = streaming.retired[0].0;
    assert!(serial > 0);
    assert_eq!(
        resident.scene_mut().declared_resources().unwrap().bytes(),
        32
    );
    assert_census_total(context, "old declared store census", 16);
    assert_census_total(context, "new declared store census", 32);
    streaming.collect(serial - 1);
    assert_eq!(streaming.retired.len(), 1);
    assert_census_total(context, "old declared store census", 16);
    assert_census_total(context, "new declared store census", 32);
    streaming.collect(serial);
    assert!(streaming.retired.is_empty());
    assert_census_total(context, "new declared store census", 32);
    let snapshot = context.submission().census().snapshot();
    assert!(
        !snapshot
            .owners()
            .iter()
            .any(|(name, _)| name == "old declared store census"),
        "the retired store's census entry drops once the retired resident is collected"
    );
}

fn wait_for_retired(
    context: &super::super::GpuContext,
    streaming: &mut Streaming,
    resident: &mut super::super::Resident,
    presentation: &mut Presentation,
    host: &mut RetainedHost,
    viewport: Viewport,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while streaming.retired.is_empty() {
        context.device().poll(wgpu::PollType::Poll).unwrap();
        host.stage_render();
        streaming
            .publish(
                context,
                resident,
                presentation,
                &mut host.render,
                Some(viewport),
            )
            .unwrap();
        host.apply_render_effects();
        assert!(
            std::time::Instant::now() < deadline,
            "replacement did not publish"
        );
        std::thread::yield_now();
    }
}

struct RetryReceiver;

impl worldrunner_render_scene::compositor::GameScene for RetryReceiver {
    type Edit = ();

    fn publish(&self, _: u64, _: Self::Edit) {}
}

fn old_game() -> crate::GameRendering {
    crate::GameRendering {
        declared: Some(crate::DeclaredRegistration::new(|context| {
            let resources = context.resources;
            resources
                .declare_buffer(
                    &worldrunner_render_scene::compositor::GameBufferDeclaration {
                        label: "old declared store census",
                        usage: worldrunner_render_scene::compositor::GameBufferUsage::Uniform,
                        contents: &[0; 16],
                    },
                )
                .map_err(|error| error.to_string())?;
            Ok(crate::DeclaredGameRegistration {
                programs: crate::GameMaterialPrograms::default(),
                route: Some(crate::DeferredRoute::new(vec![(
                    "albedo",
                    wgpu::TextureFormat::Rgba8Unorm,
                )])),
            })
        })),
        ..crate::GameRendering::default()
    }
}

fn new_game() -> crate::GameRendering {
    crate::GameRendering {
        declared: Some(crate::DeclaredRegistration::new(|context| {
            let resources = context.resources;
            resources
                .declare_buffer(
                    &worldrunner_render_scene::compositor::GameBufferDeclaration {
                        label: "new declared store census",
                        usage: worldrunner_render_scene::compositor::GameBufferUsage::Uniform,
                        contents: &[0; 32],
                    },
                )
                .map_err(|error| error.to_string())?;
            Ok(crate::DeclaredGameRegistration {
                programs: crate::GameMaterialPrograms::default(),
                route: Some(crate::DeferredRoute::new(vec![(
                    "albedo",
                    wgpu::TextureFormat::Rgba8Unorm,
                )])),
            })
        })),
        ..crate::GameRendering::default()
    }
}

fn assert_census_total(context: &super::super::GpuContext, label: &str, bytes: u64) {
    let snapshot = context.submission().census().snapshot();
    let total = snapshot
        .owners()
        .iter()
        .filter(|(name, _)| name == label)
        .map(|(_, bytes)| *bytes)
        .sum::<u64>();
    assert_eq!(total, bytes, "census total for {label}");
}

#[test]
fn first_resident_registers_declared_programs_and_deferred_route() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(super::super::GpuContext::request_for_test()).unwrap();
    let scene = source(8, false);
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let registration_calls = calls.clone();
    let game = crate::GameRendering {
        declared: Some(crate::DeclaredRegistration::new(move |context| {
            let resources = context.resources;
            resources
                .declare_buffer(
                    &worldrunner_render_scene::compositor::GameBufferDeclaration {
                        label: "route registration uniform",
                        usage: worldrunner_render_scene::compositor::GameBufferUsage::Uniform,
                        contents: &[0; 16],
                    },
                )
                .map_err(|error| error.to_string())?;
            registration_calls.fetch_add(1, Ordering::SeqCst);
            Ok(crate::DeclaredGameRegistration {
                programs: crate::GameMaterialPrograms::default(),
                route: Some(crate::DeferredRoute::new(vec![(
                    "albedo",
                    wgpu::TextureFormat::Rgba8Unorm,
                )])),
            })
        })),
        ..crate::GameRendering::default()
    };
    let profile = crate::FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let mut presentation = Presentation::new(
        &context,
        crate::presentation::COLOR,
        [Viewport {
            width: 8,
            height: 8,
        }; 2],
        profile,
        scene.effects(),
        &crate::presentation::PresentationPolicy {
            game: game.clone(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::None,
            presentation_cap_bytes: None,
            recipes: false,
            capture_pool: crate::CapturePoolPolicy::default(),
        },
    )
    .unwrap();
    let mut resident = super::super::environment::new_resident(
        &context,
        &scene,
        None,
        profile,
        &mut presentation,
        &mut crate::renderer::texture_tiers::TextureTiers::default(),
        super::super::environment::Declared::register(&context, &game)
            .unwrap()
            .declared,
    )
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(resident.scene_mut().has_deferred_route());
    assert!(resident.scene_mut().declared_resources().is_some());
    assert_eq!(
        resident.scene_mut().declared_resources().unwrap().bytes(),
        16
    );
}
fn source(side: u32, changed: bool) -> RenderScene {
    let base = super::super::retained_tests::terrain_source();
    let terrain = base.terrain().unwrap().clone().with_streaming_policy(Some(
        TerrainStreamingPolicy::new(if changed { 2 } else { 1 }, 9, 4, 1000).unwrap(),
    ));
    let cube = crate::presentation::preparation_tests::source(side);
    let mut textures = base.resources().textures().to_vec();
    textures.push(cube.resources().textures().last().unwrap().clone());
    let resources = SceneResources::new(textures, base.resources().materials().to_vec()).unwrap();
    let effects = base.effects().unwrap();
    let effects = SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: *effects.sky(),
        sun: *effects.sun(),
        ambient: *effects.ambient(),
        shadows: effects.shadows().clone(),
        camera: *effects.camera(),
        grading: *effects.grading(),
        post: vec![],
        anti_alias: SceneAntiAlias::taa(900_000),
        ssao: None,
    })
    .unwrap();
    base.with_terrain(Some(std::sync::Arc::new(terrain)))
        .unwrap()
        .with_resources(resources, base.geometry().clone(), Some(effects))
        .unwrap()
}

#[test]
fn source_deferred_replacement_preserves_temporal_state() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    check_deferred(true);
}

#[test]
fn source_deferred_replacement_keeps_old_cube_charged_until_retirement() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    check_deferred(false);
}

fn check_deferred(check_presentation: bool) {
    let context = pollster::block_on(super::super::GpuContext::request_for_test()).unwrap();
    let old = source(128, false);
    let next = source(4, true);
    let (mut resident, mut presentation, mut host, profile) = setup(&context, &old, &next);
    let (game, registrations, scene_calls, scene_creations) = declared_game();
    if let Some(declared) = super::super::environment::Declared::register(&context, &game)
        .unwrap()
        .declared
    {
        declared.install(&mut resident).unwrap();
    }
    assert!(presentation.scheduler.has_temporal_history());
    let generation = presentation.scheduler.generation();
    let color = presentation.targets.color.texture().clone();
    let limits = context.device().limits();
    let baseline = presentation.scheduler.resident_bytes(&limits).unwrap();
    host.apply(crate::RetainedUpdate::Resources {
        resources: next.resources().clone(),
        meshes: next.geometry().meshes().to_vec(),
    })
    .unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    send.send(Ok(PreparedScene::new(&next).unwrap())).unwrap();
    host.stage_render();
    host.render.readiness.queue.front_mut().unwrap().scene = Some(receive);
    let mut streaming = Streaming::new(None, profile);
    host.stage_render();
    streaming
        .publish(
            &context,
            &mut resident,
            &mut presentation,
            &mut host.render,
            None,
        )
        .unwrap();
    host.apply_render_effects();
    assert_eq!(host.ready_generation(), 0);
    assert!(streaming.preparing.is_some());
    if check_presentation {
        assert_eq!(presentation.scheduler.generation(), generation);
        assert_eq!(presentation.targets.color.texture(), &color);
        assert!(presentation.scheduler.has_temporal_history());
    }
    assert_pending_bytes(&context, &presentation, baseline, &next);
    host.stage_render();
    streaming
        .publish(
            &context,
            &mut resident,
            &mut presentation,
            &mut host.render,
            None,
        )
        .unwrap();
    host.apply_render_effects();
    assert_eq!(host.ready_generation(), 1);
    assert!(resident.scene_mut().has_deferred_route());
    assert_eq!(registrations.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(scene_creations.load(std::sync::atomic::Ordering::SeqCst), 1);
    let callback_scenes = scene_calls.lock().unwrap();
    assert_eq!(callback_scenes.len(), 1);
    assert_eq!(
        resident.scene_mut().declared_resources().unwrap().bytes(),
        16
    );
    assert_eq!(streaming.retired.len(), 1);
    assert_retirement_bytes(&mut streaming, &mut resident, &context, &presentation, &old);
}

fn assert_retirement_bytes(
    streaming: &mut Streaming,
    resident: &mut Resident,
    context: &super::super::GpuContext,
    presentation: &Presentation,
    old: &RenderScene,
) {
    let limits = context.device().limits();
    let before = presentation.scheduler.resident_bytes(&limits).unwrap();
    streaming.collect(u64::MAX);
    assert!(resident.scene_mut().has_deferred_route());
    assert_eq!(
        resident.scene_mut().declared_resources().unwrap().bytes(),
        16
    );
    let after = presentation.scheduler.resident_bytes(&limits).unwrap();
    let old_bytes = PreparedScene::new(old)
        .unwrap()
        .resident_allocations()
        .merged()
        .validate(&limits)
        .unwrap();
    assert_eq!(before - after, old_bytes);
}

fn declared_game() -> (
    crate::GameRendering,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    std::sync::Arc<std::sync::Mutex<Vec<std::sync::Arc<RetryReceiver>>>>,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    let registrations = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = registrations.clone();
    let scene_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let callback_scenes = scene_calls.clone();
    let scene_creations = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let factory_calls = scene_creations.clone();
    let game = crate::GameRendering {
        passes: worldrunner_render_scene::compositor::GamePasses::new().with_scene(move || {
            factory_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            RetryReceiver
        }),
        declared: Some(crate::DeclaredRegistration::new(move |context| {
            callback_scenes.lock().unwrap().push(
                context
                    .scene::<RetryReceiver>()
                    .map_err(|error| error.to_string())?,
            );
            let resources = context.resources;
            resources
                .declare_buffer(
                    &worldrunner_render_scene::compositor::GameBufferDeclaration {
                        label: "retained route uniform",
                        usage: worldrunner_render_scene::compositor::GameBufferUsage::Uniform,
                        contents: &[0; 16],
                    },
                )
                .map_err(|error| error.to_string())?;
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(crate::DeclaredGameRegistration {
                programs: crate::GameMaterialPrograms::default(),
                route: Some(crate::DeferredRoute::new(vec![(
                    "albedo",
                    wgpu::TextureFormat::Rgba8Unorm,
                )])),
            })
        })),
        ..crate::GameRendering::default()
    };
    (game, registrations, scene_calls, scene_creations)
}

fn assert_pending_bytes(
    context: &super::super::GpuContext,
    presentation: &Presentation,
    baseline: u64,
    next: &RenderScene,
) {
    let pending = worldrunner_render_scene::draw::source_environment::allocations(next)
        .unwrap()
        .validate(&context.device().limits())
        .unwrap()
        + PreparedScene::new(next)
            .unwrap()
            .resident_allocations()
            .merged()
            .validate(&context.device().limits())
            .unwrap()
        - worldrunner_render_scene::draw::source_environment::resident_allocations(next)
            .validate(&context.device().limits())
            .unwrap();
    assert_eq!(
        presentation
            .scheduler
            .resident_bytes(&context.device().limits())
            .unwrap(),
        baseline + pending
    );
}

fn setup(
    context: &super::super::GpuContext,
    old: &RenderScene,
    next: &RenderScene,
) -> (Resident, Presentation, RetainedHost, crate::FrameProfile) {
    let profile = crate::FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let viewport = Viewport {
        width: 8,
        height: 8,
    };
    let host = RetainedHost::new(
        next.clone(),
        crate::ViewerOptions {
            size: [8, 8],
            frame_profile: profile,
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut presentation = Presentation::new(
        context,
        crate::presentation::COLOR,
        [viewport; 2],
        profile,
        old.effects(),
        &crate::presentation::PresentationPolicy {
            presentation_cap_bytes: None,
            game: crate::GameRendering::default(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
            recipes: false,
            capture_pool: crate::CapturePoolPolicy::default(),
        },
    )
    .unwrap();
    let mut resident = super::super::environment::new_resident(
        context,
        old,
        None,
        profile,
        &mut presentation,
        &mut crate::renderer::texture_tiers::TextureTiers::default(),
        None,
    )
    .unwrap();
    let mut target =
        worldrunner_render_scene::offscreen::OffscreenTarget::new(context.device(), viewport)
            .unwrap();
    super::tests::draw(
        context,
        &mut resident,
        &mut presentation,
        &host,
        &mut target,
    );
    (resident, presentation, host, profile)
}
