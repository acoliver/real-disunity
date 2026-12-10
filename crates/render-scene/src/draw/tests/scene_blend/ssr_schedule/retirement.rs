use super::*;
use crate::compositor::{ConfiguredFrameRenderer, RendererConfiguration};
use worldrunner_render_gpu::configuration::AllocationBudget;

#[test]
fn disabling_mesh_alpha_retires_all_three_bound_before_alpha_textures() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let limits = device.limits();
    let mut settings = RendererConfiguration::new([TARGET; 2], COLOR_FORMAT, ToneMap::Reinhard);
    settings.ssr = Some(SceneSsr {
        enabled: true,
        ..Default::default()
    });
    let opaque_bytes = settings.allocations().validate(&limits).unwrap();
    settings.mesh_alpha = true;
    let alpha_bytes = settings.allocations().validate(&limits).unwrap();
    assert_eq!(alpha_bytes - opaque_bytes, u64::from(TARGET).pow(2) * 4 * 3);
    let mut configured = ConfiguredFrameRenderer::new(
        &context,
        settings.clone(),
        AllocationBudget(3 * alpha_bytes),
    )
    .unwrap();
    let scene = ssr_scene(&[opaque(BLUE, 0), blend(RED, 1_000, SceneBlendKind::Straight)]);
    let pipelines =
        ScenePipelines::new(device, ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let mut gpu = upload_scene(device, context.submission(), &scene, &pipelines).unwrap();
    let binding_owners: [_; 3] = std::array::from_fn(|slot| {
        let renderer = configured.renderer_mut();
        renderer.select_frame_slot(slot);
        super::super::regressions::encode_retained(
            &context, &scene, renderer, &pipelines, &mut gpu,
        );
        let texture = renderer.snapshots.as_ref().unwrap()[slot]
            .before_alpha
            .as_ref()
            .unwrap();
        renderer.observe_stock_binding(texture)
    });
    let warm = configured.stock_plan_statistics();
    assert_eq!(warm.rebuilds, 1);
    assert_eq!(warm.binding_resolutions, 3);
    assert_eq!(configured.resident_bytes(&limits).unwrap(), alpha_bytes);
    assert!(
        binding_owners
            .iter()
            .all(|binding| binding.strong_count() == 1)
    );

    settings.mesh_alpha = false;
    configured.reconfigure(&context, settings.clone()).unwrap();
    context.submission().wait_submitted().unwrap();
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    configured.collect();
    assert_eq!(configured.resident_bytes(&limits).unwrap(), opaque_bytes);
    assert_eq!(configured.stock_plan_statistics(), warm);
    for (slot, binding) in binding_owners.iter().enumerate() {
        assert!(
            binding.upgrade().is_none(),
            "slot {slot}: retired before-alpha texture is still owned by its binding table"
        );
    }

    settings.mesh_alpha = true;
    configured.reconfigure(&context, settings).unwrap();
    let renderer = configured.renderer_mut();
    super::super::regressions::encode_retained(&context, &scene, renderer, &pipelines, &mut gpu);
    let rebound = configured.stock_plan_statistics();
    assert_eq!(rebound.rebuilds, warm.rebuilds, "keep the logical schedule");
    assert_eq!(rebound.binding_resolutions, warm.binding_resolutions + 1);
}
