use super::*;
use crate::offscreen::OffscreenTarget;

fn cascade_depth(context: &GpuContext, source: &RenderScene, culling: bool) -> Vec<Vec<f32>> {
    let mut renderer = shadowed(context, source, settings()).unwrap();
    renderer.scene_mut().set_indirect_draws_for_test(true);
    renderer.scene_mut().set_cascade_culling_for_test(culling);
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
    plain.scene_mut().set_cascade_culling_for_test(false);
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut plain, &mut scheduler, &context, &view(), &target).unwrap();
    let expected = target.read_rgba8(&context).unwrap();

    let mut culled = shadowed(&context, &source, settings).unwrap();
    culled.scene_mut().set_indirect_draws_for_test(true);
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

/// A caster mesh whose far level has two material slots and an LOD transition, so one
/// (batch, LOD) group emits three indirect records over the same instance range.
fn two_submesh_caster() -> RenderScene {
    let quad = fixture::quad(300);
    let level = &quad.lods()[0];
    let slot = |material: u32, indices: std::ops::Range<u32>| {
        SceneLodMaterialSlot::new(MaterialHandle::from_raw(material), indices).unwrap()
    };
    let near =
        SceneMeshLod::new(0, level.vertices().to_vec(), level.indices().to_vec(), None).unwrap();
    // A card needs a vertical span, so the far level's quad tilts up at its far edge.
    let mut far_vertices = level.vertices().to_vec();
    for vertex in &mut far_vertices[2..] {
        vertex.position_millimeters[2] = 2_000;
    }
    let far = SceneMeshLod::new(
        1,
        far_vertices,
        level.indices().to_vec(),
        Some(BillboardPolicy::YawLocked),
    )
    .unwrap()
    .with_material_slots(vec![slot(1, 0..3), slot(0, 3..6)])
    .unwrap()
    .with_card(SceneCard::new(BillboardPolicy::YawLocked, [2000, 2000], 500_000).unwrap())
    .unwrap();
    let mesh = SceneMesh::with_distances(vec![near, far], vec![100, 20_000]).unwrap();
    fixture::caster_scene(vec![fixture::object([0, 0, 1_000], 1, 1)], mesh, None, true)
}

/// The scene has one cascade, whose caster draws both slots of its far level and the complement
/// of the near level.
fn assert_report_lod_rows(report: &crate::draw::ShadowCasterReport) {
    let [drawn, absent @ ..] = &report.cascades;
    let caster: Vec<_> = drawn
        .iter()
        .filter(|row| row.mesh.raw() == 1)
        .map(|row| (row.level, row.calls, row.instances, row.triangles))
        .collect();
    assert_eq!(caster, [(0, 1, 1, 2), (1, 2, 2, 2)]);
    assert!(absent.iter().all(Vec::is_empty), "{absent:?}");
}

#[test]
fn gpu_cascade_cull_counts_every_record_of_a_multi_submesh_group() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = two_submesh_caster();
    let mut culled = shadowed(&context, &source, settings()).unwrap();
    culled.scene_mut().set_indirect_draws_for_test(true);
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut culled, &mut scheduler, &context, &view(), &target).unwrap();
    let dispatches: Vec<_> = (1..=4)
        .map(|index| culled.scene_mut().cascade_cull_dispatches_for_test(index))
        .collect();
    assert_report_lod_rows(&culled.shadow_caster_report());
    assert!(
        dispatches.iter().sum::<usize>() > 0,
        "refreshed cascades cull"
    );
    let mut checked = 0;
    for view in 1..=4 {
        if dispatches[view - 1] == 0 {
            continue;
        }
        let ranges = culled.gpu.indirect_cull_ranges_for_test(view);
        let actual = indirect_counts(&context, &culled, view);
        let expected = expected_counts(&culled, view);
        assert_eq!(
            actual, expected,
            "cascade {view} counts match the clip oracle"
        );
        // The caster's group holds one record per submesh plus the transition level, all over
        // the same slot range, and the cull must count survivors into every one of them.
        let mut seen: Vec<(u32, u32)> = Vec::new();
        for (index, range) in ranges.iter().enumerate() {
            if seen.contains(range) {
                continue;
            }
            seen.push(*range);
            let peers: Vec<_> = ranges
                .iter()
                .enumerate()
                .filter(|(_, other)| *other == range)
                .map(|(peer, _)| peer)
                .collect();
            if peers.len() < 3 {
                continue;
            }
            checked += 1;
            let survivors = expected[index];
            assert!(survivors > 0, "cascade {view} keeps the caster");
            for peer in peers {
                assert_eq!(
                    actual[peer], survivors,
                    "cascade {view} record {peer} shares the group's survivor count"
                );
            }
        }
    }
    assert!(
        checked > 0,
        "a refreshed cascade culls a multi-record group"
    );
    assert_eq!(
        refresh::depth_layers(&context, &culled),
        cascade_depth(&context, &source, false),
        "every submesh and the transition level write cascade depth",
    );
}

/// An unmasked caster reads both materials of the fixture alike, so the two batches of one mesh
/// are recorded with one material and follow one another in the instance buffer.
#[test]
fn gpu_casters_of_one_mesh_with_two_alike_materials_all_write_cascade_depth() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let casters = |materials: &[u32]| {
        let objects = materials
            .iter()
            .map(|&material| fixture::object([i64::from(material) * 1_500, 0, 1_000], 1, material))
            .collect();
        fixture::caster_scene(objects, fixture::quad(300), None, false)
    };
    let direct = |source: &RenderScene| {
        let mut renderer = shadowed(&context, source, settings()).unwrap();
        renderer.scene_mut().set_indirect_draws_for_test(false);
        let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
        let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
        render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
        refresh::depth_layers(&context, &renderer)
    };
    let both = casters(&[0, 1]);
    let sets: [&[u32]; 4] = [&[], &[0], &[1], &[0, 1]];
    let [none, first, second, expected] = sets.map(|materials| direct(&casters(materials)));
    assert!(
        first != none && second != none && first != second,
        "each caster writes depth of its own"
    );
    assert!(
        expected != first && expected != second,
        "both casters write depth when drawn directly"
    );
    let caster_draws = crate::draw::SceneGpu::take_caster_draw_count_for_test;
    caster_draws();
    direct(&both);
    println!("recorded caster draws, direct: {}", caster_draws());
    let drawn = [false, true].map(|culling| {
        let depth = cascade_depth(&context, &both, culling);
        println!(
            "recorded caster draws, indirect, culling {culling}: {}",
            caster_draws()
        );
        if depth == expected {
            "both casters"
        } else if depth == first {
            "second caster missing"
        } else if depth == second {
            "first caster missing"
        } else if depth == none {
            "both casters missing"
        } else {
            "other depth"
        }
    });
    assert_eq!(
        drawn, ["both casters"; 2],
        "indirect cascade depth with culling off, then on"
    );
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

#[test]
fn gpu_cascade_culling_parameters_stay_one_buffer_a_cascade_across_dispatches() {
    const PARAMETERS: &str = "cascade culling parameters";
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let source = scene(&[[0, 0, 1_000], [1_500, 0, 1_000]], 600_000, None);
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    renderer.scene_mut().set_indirect_draws_for_test(true);
    let caster = renderer.scene_mut().instance_handles().nth(1).unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let observed: Vec<_> = [true, false, true]
        .map(|visible| {
            renderer
                .scene_mut()
                .set_instance_visible(caster, visible)
                .unwrap();
            render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
            (
                crate::frame_hold::owned(&census, PARAMETERS),
                renderer.scene_mut().cascade_cull_dispatches_for_test(1),
            )
        })
        .into();
    // The fixture has one cascade, so one 80 byte uniform serves every dispatch.
    assert_eq!(observed, [(80, 1), (80, 2), (80, 3)]);
    drop(renderer);
    assert_eq!(crate::frame_hold::owned(&census, PARAMETERS), 0);
}

#[test]
fn gpu_a_scene_drawn_without_culling_leaves_the_next_scene_culling() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000], [1_500, 0, 1_000]], 600_000, None);
    cascade_depth(&context, &source, false);
    let mut next = shadowed(&context, &source, settings()).unwrap();
    next.scene_mut().set_indirect_draws_for_test(true);
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut next, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(next.scene_mut().cascade_cull_dispatches_for_test(1), 1);
}

#[test]
fn gpu_cascade_whose_culling_parameters_are_refused_draws_its_casters_unculled() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000], [1_500, 0, 1_000]], 600_000, None);
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    renderer.scene_mut().set_indirect_draws_for_test(true);
    renderer.scene_mut().refuse_cull_parameters_for_test();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(renderer.scene_mut().cascade_cull_dispatches_for_test(1), 0);
    let refused = refresh::depth_layers(&context, &renderer);
    assert!(
        refused == cascade_depth(&context, &source, false),
        "the casters of the refused cascade are missing or wrong in its depth"
    );
}
