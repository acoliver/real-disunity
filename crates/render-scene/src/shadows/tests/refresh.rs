use super::shadowed_capture::scheduler;
use super::*;
use crate::compositor::ColorDepth;
use crate::compositor::StockReplacement;
use crate::draw::PreparedScene;
use crate::offscreen::OffscreenTarget;
use crate::shadows::ShadowedTarget;
use worldrunner_render_plan::{
    SceneAmbientOcclusion, SceneDirection, SceneMaterial, SceneMaterialFeatures, SceneTint,
    SceneWind,
};

fn policy() -> worldrunner_render_shadow::CascadeRefreshPolicy {
    worldrunner_render_shadow::CascadeRefreshPolicy {
        intervals: [8; 4],
        phases: [0; 4],
        max_non_near: 3,
        light_delta_radians: 0.1,
    }
}

#[test]
fn gpu_static_refresh_policy_reuses_maps_and_visibility() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = cascades::source_with(
        &scene(&[[0, 0, 1_000]], 600_000, None),
        SceneShadowCascades::new(vec![1_000, 2_000, 3_000, 4_000], 0).unwrap(),
    );
    let mut renderer = ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        DirectionalShadowSettings {
            refresh_policy: policy(),
            ..settings()
        },
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let fresh = target.read_rgba8(&context).unwrap();
    let maps = depth_layers(&context, &renderer);
    let before = crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(std::mem::take);
    assert!(before.contains(&PassSlot::ShadowCasters(3)));
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let reused = target.read_rgba8(&context).unwrap();
    let passes = crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(std::mem::take);
    assert!(
        !passes
            .iter()
            .any(|slot| matches!(slot, PassSlot::ShadowCasters(_)))
    );
    let stats = renderer.scene_mut().statistics();
    assert_eq!(
        stats.effects.shadows.installation,
        crate::draw::PassInstallation::Installed
    );
    assert_eq!(
        stats.effects.shadows.receivers.meshes,
        crate::draw::ReceiverBinding::Bound
    );
    assert_eq!(
        stats.passes.shadow_cascades,
        [crate::draw::DrawCount::default(); 4]
    );
    assert_eq!(fresh, reused);
    assert_eq!(maps, depth_layers(&context, &renderer));
    let fresh_default = capture_scene_shadowed(&context, &source, &view(), settings()).unwrap();
    assert_eq!(fresh_default, reused);
}

#[test]
fn gpu_moved_casters_refresh_retained_cascades_and_other_edits_do_not() {
    use worldrunner_render_shadow::RefreshReason;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000], [500, 0, 1_000]], 600_000, None);
    let mut renderer = ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        DirectionalShadowSettings {
            refresh_policy: policy(),
            ..settings()
        },
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let last = |renderer: &ShadowedScene| renderer.cascade_refresh_states()[0].last_frame();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let handles: Vec<_> = renderer.scene_mut().instance_handles().collect();
    let (moved, hidden) = (handles[1], handles[2]);
    let (object, _) = renderer.scene_mut().instance(moved).unwrap();
    renderer
        .scene_mut()
        .set_instance_transform(moved, *object.transform())
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(
        last(&renderer),
        Some(0),
        "an unchanged transform keeps the maps"
    );
    let shifted = SceneTransform {
        position_millimeters: [200, 0, 1_000],
        ..*object.transform()
    };
    renderer
        .scene_mut()
        .set_instance_transform(moved, shifted)
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(last(&renderer), Some(2));
    assert_eq!(
        renderer.cascade_refresh_states()[0].last_reason(),
        Some(RefreshReason::Invalidated)
    );
    renderer
        .scene_mut()
        .set_instance_visible(hidden, false)
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(
        last(&renderer),
        Some(3),
        "hiding a caster removes its shadow"
    );
    let (object, _) = renderer.scene_mut().instance(hidden).unwrap();
    renderer
        .scene_mut()
        .set_instance_object(
            hidden,
            object.with_transform(SceneTransform {
                position_millimeters: [-300, 0, 1_000],
                ..*object.transform()
            }),
        )
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(
        last(&renderer),
        Some(3),
        "a hidden caster moves without a refresh"
    );
}

#[test]
fn gpu_a_moved_caster_refreshes_only_the_cascades_it_reaches() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = cascades::source_with(
        &scene(&[[0, 0, 1_000], [3_400, 0, 1_000]], 600_000, None),
        SceneShadowCascades::new(vec![1_000, 2_000, 3_000, 4_000], 0).unwrap(),
    );
    let settings = DirectionalShadowSettings {
        refresh_policy: policy(),
        ..settings()
    };
    let mut renderer = shadowed(&context, &source, settings).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let frames =
        |renderer: &ShadowedScene| renderer.cascade_refresh_states().map(|s| s.last_frame());
    assert_eq!(frames(&renderer), [Some(0); 4]);
    let far = renderer.scene_mut().instance_handles().nth(2).unwrap();
    let (object, _) = renderer.scene_mut().instance(far).unwrap();
    let mut moves = Vec::new();
    for (step, east) in [3_500, 3_600, 3_700].into_iter().enumerate() {
        renderer
            .scene_mut()
            .set_instance_transform(
                far,
                SceneTransform {
                    position_millimeters: [east, 0, 1_000],
                    ..*object.transform()
                },
            )
            .unwrap();
        render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
        let frame = Some(step as u64 + 1);
        moves.push(frames(&renderer).map(|last| last == frame));
    }
    // The far caster sits outside the two inner cascades' caster volumes.
    assert_eq!(moves, vec![[false, false, true, true]; 3]);
    let retained = target.read_rgba8(&context).unwrap();
    renderer.invalidate_shadows();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(frames(&renderer), [Some(4); 4]);
    assert_eq!(target.read_rgba8(&context).unwrap(), retained);
}

pub(super) fn depth_layers(context: &GpuContext, renderer: &ShadowedScene) -> Vec<Vec<f32>> {
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let copies: Vec<_> = (0..renderer.map.depth.layers())
        .map(|layer| {
            renderer
                .map
                .depth
                .copy_layer_to_readback(
                    context.device(),
                    context.submission().census(),
                    &mut encoder,
                    layer,
                )
                .unwrap()
        })
        .collect();
    encoder.finish().submit().unwrap().index().unwrap();
    copies
        .iter()
        .map(|copy| {
            let (send, receive) = std::sync::mpsc::channel();
            copy.buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = send.send(result);
                });
            context.submission().wait_submitted().unwrap();
            context
                .device()
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(std::time::Duration::from_secs(30)),
                })
                .unwrap();
            receive
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap()
                .unwrap();
            let mapped = copy.buffer.slice(..).get_mapped_range().unwrap();
            let values = mapped
                .chunks_exact(usize::try_from(copy.bytes_per_row).unwrap())
                .flat_map(|row| {
                    row[..usize::try_from(copy.resolution).unwrap() * size_of::<f32>()]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|bytes| f32::from_le_bytes(*bytes))
                })
                .collect();
            drop(mapped);
            copy.buffer.unmap();
            values
        })
        .collect()
}

#[test]
fn gpu_refresh_invalidation_capture_and_abandonment() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut renderer = ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        DirectionalShadowSettings {
            refresh_policy: policy(),
            ..settings()
        },
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(renderer.cascade_refresh_states()[0].last_frame(), Some(0));
    renderer.request_shadow_capture();
    let mut abandoned = context.submission().begin(context.device()).unwrap();
    renderer
        .encode_with(
            &context,
            &view(),
            ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment(),
            },
            &mut abandoned,
            &mut scheduler,
        )
        .unwrap();
    drop(abandoned);
    assert_eq!(renderer.cascade_refresh_states()[0].last_frame(), Some(0));
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(
        renderer.cascade_refresh_states()[0].last_reason(),
        Some(worldrunner_render_shadow::RefreshReason::Capture)
    );
    let handle = renderer.scene_mut().instance_handles().nth(1).unwrap();
    renderer
        .scene_mut()
        .set_instance_visible(handle, false)
        .unwrap();
    let mut abandoned = context.submission().begin(context.device()).unwrap();
    renderer
        .encode_with(
            &context,
            &view(),
            ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment(),
            },
            &mut abandoned,
            &mut scheduler,
        )
        .unwrap();
    drop(abandoned);
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(
        renderer.cascade_refresh_states()[0].last_reason(),
        Some(worldrunner_render_shadow::RefreshReason::Invalidated),
        "an abandoned frame leaves the hidden caster's change pending"
    );
    renderer
        .set_settings(
            &context,
            DirectionalShadowSettings {
                resolution: 256,
                refresh_policy: policy(),
                ..settings()
            },
        )
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(renderer.cascade_refresh_states()[0].last_frame(), Some(3));
    renderer.invalidate_shadows();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(renderer.cascade_refresh_states()[0].last_frame(), Some(4));
}

#[test]
fn gpu_camera_motion_inside_far_slack_keeps_the_map_through_its_slot() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = cascades::source_with(
        &scene(&[[0, 0, 1_000]], 600_000, None),
        SceneShadowCascades::camera_splits(vec![2_000, 5_000, 10_000, 20_000], 0).unwrap(),
    );
    let mut renderer = ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        DirectionalShadowSettings {
            refresh_policy: policy(),
            ..settings()
        },
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let initial = renderer.cascade_refresh_states();
    let slot = u64::from(policy().intervals[3]);
    for frame in 1..=slot {
        let shift = if frame == 1 { 100 } else { 2_000 };
        let moved = translated_view(shift, view().viewport());
        render_target(&mut renderer, &mut scheduler, &context, &moved, &target).unwrap();
        let states = renderer.cascade_refresh_states();
        assert_eq!(
            states[3].last_frame(),
            Some(0),
            "the far map stays inside its slack at frame {frame}"
        );
        assert_eq!(states[3].matrix(), initial[3].matrix());
        let uniforms = super::scheduler::uniforms(&context, &renderer);
        let values: Vec<_> = uniforms[1]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect();
        for (index, state) in states.iter().enumerate() {
            assert_eq!(
                &values[index * 16..(index + 1) * 16],
                &state.matrix().unwrap().to_cols_array()
            );
        }
    }
}

#[test]
fn gpu_sun_depth_settings_and_resize_force_refresh() {
    use worldrunner_render_shadow::RefreshReason;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let configured = DirectionalShadowSettings {
        refresh_policy: policy(),
        ..settings()
    };
    let mut renderer = shadowed(&context, &source, configured).unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let caster = renderer.scene_mut().instance_handles().nth(1).unwrap();
    let (object, _) = renderer.scene_mut().instance(caster).unwrap();
    let mut transform = *object.transform();
    transform.position_millimeters = [6_000, 0, 8_000];
    renderer
        .scene_mut()
        .set_instance_transform(caster, transform)
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(
        renderer.cascade_refresh_states()[0].last_reason(),
        Some(RefreshReason::Invalidated),
        "a moved caster refreshes before its depth range is compared"
    );
    renderer.set_effects(&fixture::effects(-600_000)).unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(
        renderer.cascade_refresh_states()[0].last_reason(),
        Some(RefreshReason::Light)
    );
    renderer
        .set_settings(
            &context,
            DirectionalShadowSettings {
                normal_bias_meters: 0.02,
                ..configured
            },
        )
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(
        renderer.cascade_refresh_states()[0].last_reason(),
        Some(RefreshReason::Invalidated)
    );
    let resized = translated_view(
        0,
        crate::Viewport {
            width: 200,
            height: 180,
        },
    );
    let target = OffscreenTarget::new(context.device(), resized.viewport()).unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &resized, &target).unwrap();
    assert_eq!(renderer.cascade_refresh_states()[0].last_frame(), Some(4));
    assert_eq!(
        renderer.cascade_refresh_states()[0].last_reason(),
        Some(RefreshReason::Invalidated)
    );
}

#[test]
fn gpu_a_game_that_draws_the_terrain_holds_the_retained_cascades() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = super::cascades::source_with(
        &super::terrain::terrain_scene(&scene(&[[0, 0, 1_000]], 600_000, None), true, false),
        SceneShadowCascades::new(vec![1_000, 2_000, 3_000, 4_000], 0).unwrap(),
    );
    let mut renderer = ShadowedScene::new(
        &context,
        PreparedScene::new(&source).unwrap(),
        DirectionalShadowSettings {
            refresh_policy: policy(),
            ..settings()
        },
        ShadowedTarget::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let refreshed = |renderer: &ShadowedScene| {
        renderer
            .cascade_refresh_states()
            .map(|state| state.last_frame())
    };
    let mut stock = scheduler(&context, StockReplacement::NONE);
    let mut declared = scheduler(&context, StockReplacement::TERRAIN_SURFACE);
    render_target(&mut renderer, &mut stock, &context, &view(), &target).unwrap();
    let maps = depth_layers(&context, &renderer);

    // The casters are the stock ones whatever draws the camera terrain, so the retained maps
    // stay in either direction.
    render_target(&mut renderer, &mut declared, &context, &view(), &target).unwrap();
    assert_eq!(refreshed(&renderer), [Some(0); 4], "a declaring game holds");
    assert_eq!(maps, depth_layers(&context, &renderer));
    render_target(&mut renderer, &mut stock, &context, &view(), &target).unwrap();
    assert_eq!(refreshed(&renderer), [Some(0); 4], "the stock draws hold");
    assert_eq!(maps, depth_layers(&context, &renderer));
}

fn translated_view(shift: i64, viewport: crate::Viewport) -> SceneView {
    SceneView::new(
        crate::CameraPose {
            eye_millimeters: [0, -4_000 + shift, 6_500],
            target_millimeters: [0, shift, 0],
        },
        *fixture::effects(600_000).camera(),
        viewport,
    )
    .unwrap()
}

fn cascade_passes() -> usize {
    crate::scene_metadata::EXECUTED_PASSES
        .with_borrow_mut(std::mem::take)
        .iter()
        .filter(|slot| matches!(slot, PassSlot::ShadowCasters(_)))
        .count()
}

fn default_cascades() -> SceneShadowCascades {
    SceneShadowCascades::new(vec![1_000, 2_000, 3_000, 4_000], 0).unwrap()
}

#[test]
fn default_policy_keeps_every_cascade_map_while_camera_and_casters_are_still() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = cascades::source_with(&scene(&[[0, 0, 1_000]], 600_000, None), default_cascades());
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let fresh = target.read_rgba8(&context).unwrap();
    let maps = depth_layers(&context, &renderer);
    cascade_passes();
    for frame in 1..=3 {
        render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
        assert_eq!(cascade_passes(), 0, "frame {frame} redraws no cascade");
    }
    let reused = target.read_rgba8(&context).unwrap();
    assert_eq!(fresh, reused);
    assert_eq!(maps, depth_layers(&context, &renderer));
    assert_eq!(
        reused,
        capture_scene_shadowed(&context, &source, &view(), settings()).unwrap()
    );
}

#[test]
fn default_policy_moved_caster_refreshes_only_the_cascades_it_reaches() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = cascades::source_with(
        &scene(&[[0, 0, 1_000], [3_400, 0, 1_000]], 600_000, None),
        default_cascades(),
    );
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let frames =
        |renderer: &ShadowedScene| renderer.cascade_refresh_states().map(|s| s.last_frame());
    assert_eq!(frames(&renderer), [Some(0); 4]);
    let far = renderer.scene_mut().instance_handles().nth(2).unwrap();
    let (object, _) = renderer.scene_mut().instance(far).unwrap();
    let mut moves = Vec::new();
    for (step, east) in [3_500, 3_600, 3_700].into_iter().enumerate() {
        renderer
            .scene_mut()
            .set_instance_transform(
                far,
                SceneTransform {
                    position_millimeters: [east, 0, 1_000],
                    ..*object.transform()
                },
            )
            .unwrap();
        render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
        let frame = Some(step as u64 + 1);
        moves.push(frames(&renderer).map(|last| last == frame));
    }
    // The far caster sits outside the two inner cascades' caster volumes.
    assert_eq!(moves, vec![[false, false, true, true]; 3]);
    let retained = target.read_rgba8(&context).unwrap();
    renderer.invalidate_shadows();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(frames(&renderer), [Some(4); 4]);
    assert_eq!(target.read_rgba8(&context).unwrap(), retained);
}

#[test]
fn default_policy_keeps_far_camera_split_maps_inside_their_slack() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = cascades::source_with(
        &scene(&[[0, 0, 1_000]], 600_000, None),
        SceneShadowCascades::camera_splits(vec![2_000, 5_000, 10_000, 20_000], 0).unwrap(),
    );
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let frames =
        |renderer: &ShadowedScene| renderer.cascade_refresh_states().map(|s| s.last_frame());
    for (frame, shift) in [(1, 100), (2, 150), (3, 200)] {
        let moved = translated_view(shift, view().viewport());
        render_target(&mut renderer, &mut scheduler, &context, &moved, &target).unwrap();
        assert_eq!(
            frames(&renderer)[3],
            Some(0),
            "the far map keeps its slack at frame {frame}"
        );
    }
    let moved = translated_view(8_000, view().viewport());
    render_target(&mut renderer, &mut scheduler, &context, &moved, &target).unwrap();
    assert_eq!(
        frames(&renderer)[0],
        Some(4),
        "the near split leaves its slice"
    );
    assert_eq!(
        frames(&renderer)[3],
        Some(4),
        "the far split leaves its slack"
    );
}

fn wind_scene(amplitude_millimeters: u32) -> RenderScene {
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let materials: Vec<SceneMaterial> = source
        .resources()
        .materials()
        .iter()
        .enumerate()
        .map(|(index, material)| {
            if index != 1 {
                return *material;
            }
            let wind = SceneWind::new(
                SceneDirection::new([1_000_000, 0, 0]).unwrap(),
                amplitude_millimeters,
                1_000,
                0,
            )
            .unwrap();
            material
                .with_features(SceneMaterialFeatures {
                    tint: SceneTint::WHITE,
                    ambient_occlusion: SceneAmbientOcclusion::UNOCCLUDED,
                    wind: Some(wind),
                    layer: None,
                    translucency: None,
                })
                .unwrap()
        })
        .collect();
    RenderScene::new(SceneParts {
        resources: SceneResources::new(source.resources().textures().to_vec(), materials).unwrap(),
        geometry: source.geometry().clone(),
        terrain: source.terrain().cloned(),
        effects: source.effects().cloned(),
    })
    .unwrap()
}

#[test]
fn default_policy_redraws_a_wind_caster_only_when_its_motion_reaches_a_texel() {
    use worldrunner_render_shadow::RefreshReason;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    // A 0.5 m sway spans dozens of 1.6 cm texels; a 1 mm sway spans a fraction of one.
    for (amplitude, reached) in [(500, true), (1, false)] {
        let mut renderer = shadowed(&context, &wind_scene(amplitude), settings()).unwrap();
        let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
        render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
        cascade_passes();
        for frame in 1..=3 {
            render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
            assert_eq!(
                cascade_passes() > 0,
                reached,
                "{amplitude} mm of wind at frame {frame}"
            );
        }
        if reached {
            assert_eq!(
                renderer.cascade_refresh_states()[0].last_reason(),
                Some(RefreshReason::Interval)
            );
        }
    }
}

fn chunks(
    renderer: &mut ShadowedScene,
) -> Vec<Option<Vec<crate::terrain::streaming::TerrainChunk>>> {
    (0..4)
        .map(|index| renderer.scene_mut().shadow_caster_chunks(index))
        .collect()
}

/// How far the streamed tests move the camera along y. Four metres changes every cascade's
/// chunk list on the multilevel terrain; two metres changes none.
const STREAMED_SHIFT: i64 = 4_000;

/// A streamed scene whose cascades have stopped refreshing under a still camera.
fn settled_streamed_scene(
    context: &GpuContext,
) -> (
    ShadowedScene,
    crate::compositor::FrameRenderer,
    OffscreenTarget,
) {
    let source = cascades::source_with(&super::streaming::multilevel_source(), default_cascades());
    let configured = DirectionalShadowSettings {
        refresh_policy: worldrunner_render_shadow::CascadeRefreshPolicy {
            intervals: [64; 4],
            ..Default::default()
        },
        ..settings()
    };
    let mut renderer = shadowed(context, &source, configured).unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    for frame in 0..12 {
        render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
        if cascade_passes() == 0 && frame > 0 {
            // Replaced chunks count against the resident limit until the GPU finishes with them.
            context.submission().wait_submitted().unwrap();
            context
                .device()
                .poll(wgpu::PollType::wait_indefinitely())
                .unwrap();
            return (renderer, scheduler, target);
        }
    }
    panic!("the streamed cascades do not settle under a still camera");
}

#[test]
fn streamed_chunks_that_churn_and_return_to_the_rendered_list_keep_the_map() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, mut scheduler, target) = settled_streamed_scene(&context);
    let camera = view();
    let rendered_chunks = chunks(&mut renderer);
    let before = renderer.cascade_refresh_states();
    // An abandoned frame changes the resident chunks without rendering them.
    let mut abandoned = context.submission().begin(context.device()).unwrap();
    renderer
        .encode_with(
            &context,
            &translated_view(STREAMED_SHIFT, camera.viewport()),
            ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment(),
            },
            &mut abandoned,
            &mut scheduler,
        )
        .unwrap();
    drop(abandoned);
    assert_ne!(
        chunks(&mut renderer),
        rendered_chunks,
        "the abandoned frame changes some cascade's chunks"
    );
    render_target(&mut renderer, &mut scheduler, &context, &camera, &target).unwrap();
    let returned = chunks(&mut renderer);
    let after = renderer.cascade_refresh_states();
    let mut restored = 0;
    for index in 0..4 {
        if returned[index].is_some() && returned[index] == rendered_chunks[index] {
            restored += 1;
            assert_eq!(
                after[index].last_frame(),
                before[index].last_frame(),
                "cascade {index} keeps the map rendered from its chunks"
            );
        }
    }
    assert!(
        restored > 0,
        "the return frame restores a rendered chunk list"
    );
}

#[test]
fn streamed_chunk_change_refreshes_each_cascade_whose_chunks_changed() {
    use worldrunner_render_shadow::RefreshReason;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, mut scheduler, target) = settled_streamed_scene(&context);
    let rendered_chunks = chunks(&mut renderer);
    let moved = translated_view(STREAMED_SHIFT, view().viewport());
    render_target(&mut renderer, &mut scheduler, &context, &moved, &target).unwrap();
    let changed = chunks(&mut renderer);
    let states = renderer.cascade_refresh_states();
    let mut moved_cascades = 0;
    for index in 0..4 {
        if changed[index] != rendered_chunks[index] {
            moved_cascades += 1;
            assert_eq!(
                states[index].last_reason(),
                Some(RefreshReason::Generation),
                "cascade {index} renders its new chunks"
            );
        }
    }
    assert!(
        moved_cascades > 0,
        "the shifted camera changes some cascade's chunks"
    );
}
