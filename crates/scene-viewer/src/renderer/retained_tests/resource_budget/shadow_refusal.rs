use super::*;

fn shadow_settings_fixture(shadows: DirectionalShadowSettings) -> (RetainedHost, Renderer) {
    let options = crate::ViewerOptions {
        size: [64; 2],
        shadows: Some(shadows),
        texture_tiers: None,
        ..crate::tests::options()
    };
    let mut host = RetainedHost::new(reflection_source_with_unused_blend(), options).unwrap();
    host.census_capacity_override = Some(u64::MAX);
    let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    renderer.drain().unwrap();
    (host, renderer)
}

fn publish_shadow_settings(
    host: &mut RetainedHost,
    renderer: &mut Renderer,
    effects: &SceneEffects,
) -> Result<(), ViewerError> {
    use std::time::{Duration, Instant};

    host.apply(RetainedUpdate::Settings(Box::new(effects.clone())))
        .unwrap();
    assert!(host.preparations_for_test()[0].scene.is_some());
    let generation = host.accepted_generation();
    let deadline = Instant::now() + Duration::from_mins(1);
    while host.ready_generation() != generation {
        assert!(
            Instant::now() < deadline,
            "settings {generation} still pending"
        );
        renderer.poll()?;
        host.publish_with(renderer)?;
        std::thread::yield_now();
    }
    Ok(())
}

fn assert_shadow_depth_refusal(error: &ViewerError, map_bytes: u64, headroom: u64) {
    use worldrunner_render_gpu::census::MemoryRefusal;
    use worldrunner_render_scene::shadows::ShadowError;

    let ViewerError::Shadow(ShadowError::DepthMap(depth)) = error else {
        panic!("expected refusal at the shadow depth reservation, got {error:?}");
    };
    let (required, free) = error
        .capacity_refusal()
        .unwrap_or_else(|| panic!("retained settings lost the depth refusal: {error:?}"));
    assert_eq!(required, map_bytes);
    // The incoming scene and first depth frame buffers already occupy part of the headroom.
    assert!(free < headroom && headroom < required);
    let expected = MemoryRefusal {
        owner: "directional shadow depth".into(),
        class: ResourceClass::ShadowMap,
        bytes: map_bytes,
        free,
        cause: None,
    };
    assert_eq!(*depth, expected.into());
}

fn shadow_scheduler_state(renderer: &Renderer) -> (u64, f64, bool) {
    let scheduler = &renderer.presentation.scheduler;
    let config = scheduler.configuration();
    (scheduler.generation(), config.exposure, config.mesh_alpha)
}

#[test]
fn retained_shadow_settings_refusal_reports_census_and_recovers() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let shadows = DirectionalShadowSettings {
        resolution: 1024,
        ..shadow_settings()
    };
    let (mut host, mut renderer) = shadow_settings_fixture(shadows);
    let scene = host.scene().clone();
    let ready = host.ready_generation();
    let live = shadow_scheduler_state(&renderer);
    assert!(!renderer.presentation.scheduler.configuration().mesh_alpha);
    let gpu = renderer.resident.scene_mut();
    let handle = gpu.instance_handles().next().unwrap();
    let next = scene.effects().unwrap().clone().with_mesh_alpha(true);
    let map_bytes = shadows.depth_map_bytes(Some(&next));
    let census = renderer.census_for_test().clone();
    let before = census.snapshot();
    assert_eq!(before.get(ResourceClass::ShadowMap), map_bytes);
    // Admit the tiny mesh and texture but leave less than one more four-layer map.
    census.set_capacity(u64::try_from(before.total()).unwrap() + map_bytes - 1);
    let headroom = census.free().unwrap();

    let error = publish_shadow_settings(&mut host, &mut renderer, &next).unwrap_err();
    assert_shadow_depth_refusal(&error, map_bytes, headroom);
    let refused = host.accepted_generation();
    assert_eq!(refused, ready + 1);
    assert_eq!(
        host.refused_settings.take().map(|held| held.generation),
        Some(refused)
    );
    assert_eq!(host.preparations_in_flight(), 0);
    assert_eq!(host.ready_generation(), ready);
    assert_eq!(host.published_generation(), ready);
    assert_eq!(host.scene(), &scene);
    assert_eq!(shadow_scheduler_state(&renderer), live);
    let Resident::Shadowed(resident) = &mut renderer.resident else {
        panic!("lost the live shadowed scene");
    };
    assert_eq!(
        resident.scene_mut().instance(handle).unwrap(),
        (scene.geometry().objects()[0], true)
    );
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    assert_eq!(census.snapshot(), before);
    assert_eq!(census.free(), Some(headroom));

    census.set_capacity(u64::MAX);
    publish_shadow_settings(&mut host, &mut renderer, &next).unwrap();
    assert_eq!(host.accepted_generation(), refused + 1);
    assert_eq!(host.ready_generation(), host.accepted_generation());
    assert_eq!(host.published_generation(), host.accepted_generation());
    assert_eq!(host.scene().effects(), Some(&next));
    assert!(renderer.presentation.scheduler.configuration().mesh_alpha);
    assert!(matches!(&renderer.resident, Resident::Shadowed(_)));
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    assert_eq!(census.snapshot().get(ResourceClass::ShadowMap), map_bytes);
}
