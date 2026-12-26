use super::super::deferred_depth_pixels::{Members, make_renderer, mixed_scene_at};
use super::super::deferred_gbuffer::route;
use super::acceptance::{failed_resize_keeps_slot, plan_shared};
use super::*;

fn assert_partial_resize_rollback(
    renderer: &mut crate::shadows::ShadowedScene,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    result: Result<(), FrameError>,
    resident: &worldrunner_render_gpu::census::CensusSnapshot,
    retained: &[wgpu::Texture; 2],
) {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    use worldrunner_render_program::error::ProgramError;

    let Err(FrameError::FeaturePreparation {
        feature: "deferred G-buffer",
        reason,
    }) = result
    else {
        panic!("expected refusal while preparing the second target: {result:?}");
    };
    let expected = ProgramError::Memory(MemoryRefusal {
        owner: "resize rgba16".into(),
        class: ResourceClass::RenderTarget,
        bytes: 16 * 8 * 8,
        free: 0,
        cause: None,
    });
    assert_eq!(reason, expected.to_string());
    assert_eq!(census.free(), Some(16 * 8 * 4));
    assert_eq!(
        census.snapshot(),
        *resident,
        "partial target was not rolled back"
    );
    assert_eq!(
        renderer.scene_mut().route_texture("resize rgba8").unwrap(),
        retained[0]
    );
    assert_eq!(
        renderer.scene_mut().route_texture("resize rgba16").unwrap(),
        retained[1]
    );
}

#[test]
fn shared_resize_rolls_back_partial_targets_and_retries_at_capacity() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_with_features_for_test(
        wgpu::Features::empty(),
    ))
    .expect("shadow GPU acceptance requires a real adapter/device; never skip");
    let scene = mixed_scene_at(Members::ALONE, [-457, 0, 2000]);
    let route = crate::draw::DeferredRoute::new(vec![
        ("resize rgba8", wgpu::TextureFormat::Rgba8Unorm),
        ("resize rgba16", wgpu::TextureFormat::Rgba16Float),
    ])
    .with_frame_depth();
    let mut renderer = make_renderer(&context, &scene);
    renderer.scene_mut().set_deferred_route(None);
    let census = context.submission().census().clone();
    let baseline = census.snapshot();
    renderer.scene_mut().set_deferred_route(Some(route));

    let first_depth = frame_depth_source(&context);
    plan_shared(&mut renderer, &context, &first_depth, [8, 8]).unwrap();
    let retained = [
        renderer.scene_mut().route_texture("resize rgba8").unwrap(),
        renderer.scene_mut().route_texture("resize rgba16").unwrap(),
    ];
    let resident = census.snapshot();
    let target_bytes = 8 * 8 * (4 + 8);
    let partial = 16 * 8 * 4;
    let replacement = 16 * 8 * (4 + 8);
    assert_eq!(resident.total(), baseline.total() + target_bytes);
    census.set_capacity(u64::try_from(resident.total()).unwrap() + partial);
    let second_depth = frame_depth_source_at(&context, [16, 8]);
    let refused = plan_shared(&mut renderer, &context, &second_depth, [16, 8]);
    assert_partial_resize_rollback(&mut renderer, &census, refused, &resident, &retained);

    census.set_capacity(u64::try_from(resident.total() + replacement).unwrap());
    plan_shared(&mut renderer, &context, &second_depth, [16, 8]).unwrap();
    let resized = [
        renderer.scene_mut().route_texture("resize rgba8").unwrap(),
        renderer.scene_mut().route_texture("resize rgba16").unwrap(),
    ];
    for texture in &resized {
        assert_eq!([texture.width(), texture.height()], [16, 8]);
    }
    assert_eq!(census.snapshot().total(), baseline.total() + replacement);
    drop(retained);
    drop(resized);
    renderer.scene_mut().set_deferred_route(None);
    drop(first_depth);
    drop(second_depth);
    assert_eq!(
        census.snapshot(),
        baseline,
        "replaced targets were not released while renderer remained live"
    );
}

fn plan_private(
    renderer: &mut crate::shadows::ShadowedScene,
    context: &GpuContext,
    size: [u32; 2],
) -> Result<(), FrameError> {
    renderer.scene_mut().plan_gbuffer(
        context.device(),
        size,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        },
    )
}

fn route_bytes(census: &worldrunner_render_gpu::census::MemoryCensus) -> [u64; 3] {
    use worldrunner_render_gpu::census::ResourceClass;
    let snapshot = census.snapshot();
    let owner = |name: &str| {
        snapshot
            .owners()
            .iter()
            .find(|(n, _)| n == name)
            .map_or(0, |(_, n)| *n)
    };
    [
        snapshot.get(ResourceClass::RenderTarget),
        owner("albedo"),
        owner("named depth"),
    ]
}

#[test]
fn frame_depth_slot_private_charge_is_exact_once_across_mode_transitions() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = mixed_scene_at(Members::ALONE, [-457, 0, 2000]);
    let mut renderer = make_renderer(&context, &scene);
    let route = route();
    let slot = route.shared_slot().0;
    let source = frame_depth_source(&context);
    let census = context.submission().census().clone();
    let [total, color, depth] = route_bytes(&census);
    let check = |phase: &str, colors: u64, private: u64| {
        let observed = route_bytes(&census);
        assert_eq!(
            observed,
            [total + colors + private, color + colors, depth + private],
            "{phase}"
        );
    };
    let bytes = 8 * 8 * 4;
    check("baseline", 0, 0);
    for _ in 0..2 {
        renderer.scene_mut().set_deferred_route_with_slot(
            Some(route.clone().with_depth_target("named depth")),
            Some(slot.clone()),
        );
        for _ in 0..2 {
            plan_private(&mut renderer, &context, [8, 8]).unwrap();
            check("private", bytes, bytes);
        }
        renderer.scene_mut().set_deferred_route_with_slot(
            Some(route.clone().with_frame_depth()),
            Some(slot.clone()),
        );
        plan_shared(&mut renderer, &context, &source, [8, 8]).unwrap();
        check("shared", bytes, 0);
        {
            let retained = renderer.scene_mut().route_texture("albedo").unwrap();
            failed_resize_keeps_slot(&mut renderer, &context, &source, &retained);
        }
        check("refused resize", bytes, 0);
        plan_shared(&mut renderer, &context, &source, [8, 8]).unwrap();
        check("recovered", bytes, 0);
    }
    renderer.scene_mut().set_deferred_route(None);
    check("slot alone", bytes, 0);
    drop(slot);
    check("released", 0, 0);
}
