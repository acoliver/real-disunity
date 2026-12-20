use super::*;
use crate::offscreen::OffscreenTarget;

fn cascade_depth(context: &GpuContext, source: &RenderScene, culling: bool) -> Vec<Vec<f32>> {
    let mut renderer = shadowed(context, source, settings()).unwrap();
    renderer.scene_mut().set_indirect_draws_for_test(true);
    crate::draw::SceneGpu::set_cascade_culling_for_test(culling);
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
    refresh::depth_layers(context, &renderer)
}

fn indirect_counts(context: &GpuContext, renderer: &ShadowedScene, view: usize) -> Vec<u32> {
    let Some((buffer, records)) = renderer.gpu.indirect_args_buffer_for_test(view) else {
        return Vec::new();
    };
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let mut readback = worldrunner_render_post::BufferReadback::new(
        context.device(),
        u64::try_from(records).unwrap() * 20,
        1 << 20,
    )
    .unwrap();
    readback.encode(&mut encoder, &buffer).unwrap();
    let submission = encoder.finish().submit().unwrap();
    readback
        .read_encoded(context.device(), Some(submission.index().unwrap()))
        .unwrap()
        .chunks_exact(20)
        .map(|record| u32::from_le_bytes(record[4..8].try_into().unwrap()))
        .collect()
}

fn bound_vector(bits: [u32; 4]) -> Vec3 {
    Vec3::new(
        f32::from_bits(bits[0]),
        f32::from_bits(bits[1]),
        f32::from_bits(bits[2]),
    )
}

fn expected_counts(renderer: &ShadowedScene, view: usize) -> Vec<u32> {
    let gpu = &renderer.gpu;
    let Some(matrix) = gpu.cascade_cull_matrix_for_test(view) else {
        return Vec::new();
    };
    let bounds = gpu.gathered_bounds_for_test(view);
    gpu.indirect_cull_ranges_for_test(view)
        .into_iter()
        .map(|(first, count)| {
            (first..first + count)
                .filter(|index| {
                    let [minimum, maximum] = bounds[*index as usize];
                    let box_bounds = [bound_vector(minimum), bound_vector(maximum)];
                    !crate::draw::outside_clip(matrix, box_bounds)
                })
                .count()
                .try_into()
                .expect("selected instance count fits u32")
        })
        .collect()
}

#[test]
fn gpu_offscreen_upstream_caster_is_culled_from_color_but_shadows_visible_ground() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[1_500, 0, 2_000]], 600_000, None);
    let view = SceneView::new(
        crate::CameraPose {
            eye_millimeters: [0, -4_000, 1_500],
            target_millimeters: [0, 0, 0],
        },
        SceneCamera {
            vertical_fov_millidegrees: 30_000,
            ..*source.effects().unwrap().camera()
        },
        view().viewport(),
    )
    .unwrap();
    let settings = DirectionalShadowSettings {
        depth_half_extent_meters: 0.5,
        ..settings()
    };
    let mut renderer = shadowed(&context, &source, settings).unwrap();
    let caster = renderer.scene_mut().instance_handles().nth(1).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view, &target).unwrap();
    let shadow = target.read_rgba8(&context).unwrap();
    assert_eq!(renderer.view_stats().considered, 2);
    assert_eq!(renderer.view_stats().culled, 1);
    assert_eq!(renderer.view_stats().drawn_per_lod, vec![1]);
    assert_eq!(renderer.shadow_view_stats().drawn_per_lod, vec![2]);
    renderer
        .scene_mut()
        .set_instance_visible(caster, false)
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view, &target).unwrap();
    let baseline = target.read_rgba8(&context).unwrap();
    let point = Vec3::ZERO;
    assert!(
        i16::from(at_view(&baseline, point, &view)) - i16::from(at_view(&shadow, point, &view))
            > 40
    );
    assert_eq!(renderer.shadow_view_stats().drawn_per_lod, vec![1]);
    let plain = capture_scene(&context, &source, &view).unwrap();
    assert!(
        plain == capture_scene(&context, &scene(&[], 600_000, None), &view).unwrap(),
        "the offscreen caster must not contribute color pixels"
    );
    assert!(at_view(&baseline, point, &view).abs_diff(at_view(&plain, point, &view)) <= 1);
    renderer
        .scene_mut()
        .set_instance_visible(caster, true)
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view, &target).unwrap();
    assert_eq!(target.read_rgba8(&context).unwrap(), shadow);
}

#[test]
fn gpu_cascade_culling_preserves_frame_and_skips_retained_dispatches() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(
        &[[0, 0, 1_000], [1_500, 0, 1_000], [10_000, 0, 1_000]],
        600_000,
        None,
    );
    let policy = worldrunner_render_shadow::CascadeRefreshPolicy {
        intervals: [8; 4],
        phases: [0; 4],
        max_non_near: 3,
        light_delta_radians: 0.1,
    };
    let settings = DirectionalShadowSettings {
        refresh_policy: policy,
        ..settings()
    };
    let mut plain = shadowed(&context, &source, settings).unwrap();
    plain.scene_mut().set_indirect_draws_for_test(true);
    crate::draw::SceneGpu::set_cascade_culling_for_test(false);
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut plain, &mut scheduler, &context, &view(), &target).unwrap();
    let expected = target.read_rgba8(&context).unwrap();

    let mut culled = shadowed(&context, &source, settings).unwrap();
    culled.scene_mut().set_indirect_draws_for_test(true);
    crate::draw::SceneGpu::set_cascade_culling_for_test(true);
    target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut culled, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(target.read_rgba8(&context).unwrap(), expected);
    assert_eq!(
        refresh::depth_layers(&context, &plain),
        refresh::depth_layers(&context, &culled),
        "GPU culling preserves every cascade depth texel",
    );
    let first: Vec<_> = (1..=4)
        .map(|index| culled.scene_mut().cascade_cull_dispatches_for_test(index))
        .collect();
    assert!(first.iter().sum::<usize>() > 0, "refreshed cascades cull");
    let mut selected_total = 0_u32;
    let mut survivor_total = 0_u32;
    for view in 1..=4 {
        if first[view - 1] > 0 {
            let actual = indirect_counts(&context, &culled, view);
            assert_eq!(
                actual,
                expected_counts(&culled, view),
                "cascade {view} GPU instance counts match the CPU clip oracle",
            );
            selected_total += culled
                .gpu
                .indirect_cull_ranges_for_test(view)
                .iter()
                .map(|(_, count)| count)
                .sum::<u32>();
            survivor_total += actual.iter().sum::<u32>();
        }
    }
    assert!(
        survivor_total <= selected_total,
        "culling never adds instances"
    );
    render_target(&mut culled, &mut scheduler, &context, &view(), &target).unwrap();
    let retained: Vec<_> = (1..=4)
        .map(|index| culled.scene_mut().cascade_cull_dispatches_for_test(index))
        .collect();
    assert_eq!(retained, first, "retained cascades issue no cull dispatch");
}

#[test]
fn gpu_masked_casters_keep_identical_cascade_depth_texels() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(
        &[[0, 0, 1_000], [1_500, 0, 1_000]],
        600_000,
        Some([255, 255, 0, 0]),
    );
    assert_eq!(
        cascade_depth(&context, &source, false),
        cascade_depth(&context, &source, true),
    );
}
