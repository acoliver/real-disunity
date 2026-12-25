mod capture_offscreen;
pub(crate) mod contour_ids;
pub(crate) mod frame_inputs;
mod frame_records;
pub(crate) mod game_edits;
mod generation_boundaries;
pub(crate) mod offscreen;
pub(crate) mod resource_budget;
mod resource_edits;
mod scene_replacement;
mod shadow_direction;
mod visibility_edits;
#[test]
fn retained_lighting_settings_change_the_next_frame_without_reupload() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let scene = source();
    let initial_effects = scene.effects().unwrap();
    let effects = SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: *initial_effects.sky(),
        sun: *initial_effects.sun(),
        ambient: SceneAmbient {
            sky_irradiance_micro: 100_000,
            ground_irradiance_micro: 100_000,
        },
        shadows: initial_effects.shadows().clone(),
        ssao: None,
        camera: *initial_effects.camera(),
        grading: *initial_effects.grading(),
        post: vec![],
        anti_alias: *initial_effects.anti_alias(),
    })
    .unwrap();
    for shadows in [None, Some(shadow_settings())] {
        let mut host = crate::RetainedHost::new(scene.clone(), crate::tests::options()).unwrap();
        let mut resident = Resident::new(&context, &scene, shadows, crate::tests::CLAMP).unwrap();
        let mut target = OffscreenTarget::new(
            context.device(),
            Viewport {
                width: 64,
                height: 64,
            },
        )
        .unwrap();
        let initial = frame(&mut resident, &context, &mut target);
        let handles: Vec<_> = resident.scene_mut().instance_handles().collect();
        host.apply(crate::RetainedUpdate::Settings(Box::new(effects.clone())))
            .unwrap();
        let mut streaming = super::readiness::Streaming::new(shadows, crate::tests::CLAMP);
        publish(&context, &mut streaming, &mut resident, &mut host);
        assert_eq!(
            resident.scene_mut().instance_handles().collect::<Vec<_>>(),
            handles
        );
        assert_ne!(frame(&mut resident, &context, &mut target), initial);
    }
}

#[test]
fn retained_host_ordered_edits_reach_the_next_frame() {
    use crate::{ObjectId, RetainedHost, RetainedUpdate};
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    for shadows in [None, Some(shadow_settings())] {
        let mut host = RetainedHost::new(source(), crate::tests::options()).unwrap();
        let mut resident =
            Resident::new(&context, &source(), shadows, crate::tests::CLAMP).unwrap();
        let mut streaming = super::readiness::Streaming::new(shadows, crate::tests::CLAMP);
        let mut target = OffscreenTarget::new(
            context.device(),
            Viewport {
                width: 64,
                height: 64,
            },
        )
        .unwrap();
        let initial = frame(&mut resident, &context, &mut target);
        let object = replace_tables(&mut host);
        host.apply(RetainedUpdate::Remove(ObjectId(0))).unwrap();
        host.apply(RetainedUpdate::Add {
            id: ObjectId(4),
            object,
        })
        .unwrap();
        host.apply(RetainedUpdate::Replace {
            id: ObjectId(4),
            object: SceneObject::new(
                SceneTransform {
                    position_millimeters: [100_000, 0, 0],
                    ..*object.transform()
                },
                object.mesh(),
                object.material(),
            ),
        })
        .unwrap();
        publish(&context, &mut streaming, &mut resident, &mut host);
        let moved = frame(&mut resident, &context, &mut target);
        assert_ne!(initial, moved);
        host.apply(RetainedUpdate::Replace {
            id: ObjectId(4),
            object,
        })
        .unwrap();
        publish(&context, &mut streaming, &mut resident, &mut host);
        assert_eq!(frame(&mut resident, &context, &mut target), initial);
        assert!(host.apply(RetainedUpdate::Remove(ObjectId(0))).is_err());
    }
}

use super::*;
use crate::presentation::COLOR;
use worldrunner_render_plan::*;
use worldrunner_render_scene::offscreen::{OffscreenTarget, RgbaImage};

pub(crate) fn terrain_source() -> RenderScene {
    let base = source();
    let mut textures = base.resources().textures().to_vec();
    for bytes in [[128, 128, 255, 255], [0, 255, 0, 255]] {
        textures.push(SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: Vec::from(bytes).into(),
        });
    }
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: Some(TextureHandle::from_raw(1)),
        roughness_metallic: Some(TextureHandle::from_raw(2)),
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .unwrap();
    let terrain = SceneTerrain::new(SceneTerrainParts {
        columns: 2,
        rows: 2,
        origin_east_millimeters: -1_000,
        origin_north_millimeters: -1_000,
        sample_spacing_millimeters: 2_000,
        heights_millimeters: vec![-300; 4],
        surface_indices: vec![0; 4],
        surfaces: vec![SceneTerrainSurface::new(
            MaterialHandle::from_raw(0),
            SceneTerrainAppearance::NEUTRAL,
        )],
        lod_policy: TerrainLodPolicy::FullResolution,
    })
    .unwrap();
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, vec![material]).unwrap(),
        geometry: base.geometry().clone(),
        terrain: Some(terrain),
        effects: base.effects().cloned(),
    })
    .unwrap()
}

#[test]
fn terrain_viewer_validates_and_preserves_readbacks_and_resident_edits() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let source = terrain_source();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let viewport = Viewport {
        width: 64,
        height: 64,
    };
    let options = crate::tests::options();
    let view = crate::OrbitCamera::new(options.pose, options.orbit)
        .unwrap()
        .view(options.camera, viewport)
        .unwrap();
    let expected =
        worldrunner_render_scene::offscreen::capture_scene(&context, &source, &view).unwrap();
    for shadows in [None, Some(shadow_settings())] {
        let options = crate::ViewerOptions {
            frame_profile: crate::tests::CLAMP,
            frames_in_flight: 2,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            texture_tiers: None,
            gpu_timing: false,
            adapter_callback: None,
            ssr: None,
            render_clock: crate::RenderClock::default(),
            game: crate::GameRendering::default(),
            shadows,
            ..crate::tests::options()
        };
        crate::validate(&source, &options).unwrap();
        let mut resident = Resident::new(&context, &source, shadows, crate::tests::CLAMP).unwrap();
        let mut target = OffscreenTarget::new(context.device(), viewport).unwrap();
        assert_eq!(frame(&mut resident, &context, &mut target), expected);
        let handle = resident.scene_mut().instance_handles().next().unwrap();
        resident
            .scene_mut()
            .set_instance_visible(handle, false)
            .unwrap();
        let terrain_only = frame(&mut resident, &context, &mut target);
        assert_ne!(terrain_only, expected);
        assert!(
            terrain_only
                .pixels
                .chunks_exact(4)
                .any(|pixel| pixel[..3] != [0, 0, 0])
        );
        resident
            .scene_mut()
            .set_instance_visible(handle, true)
            .unwrap();
        assert_eq!(frame(&mut resident, &context, &mut target), expected);
    }
}

pub(crate) fn source() -> RenderScene {
    let texture = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![255; 4].into(),
    };
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .unwrap();
    let vertices = [
        [-1000, -1000, 0],
        [1000, -1000, 0],
        [1000, 1000, 0],
        [-1000, 1000, 0],
    ]
    .into_iter()
    .map(|position| SceneVertex {
        tangent_micro: None,
        position_millimeters: position,
        normal_micro: [0, 0, 1_000_000],
        texcoord_micro: [0, 0],
    })
    .collect();
    let mesh = SceneMesh::new(vec![
        SceneMeshLod::new(0, vertices, vec![0, 1, 2, 0, 2, 3], None).unwrap(),
    ])
    .unwrap();
    let transform = SceneTransform::IDENTITY;
    RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![texture], vec![material]).unwrap(),
        geometry: SceneGeometry::new(
            vec![mesh],
            vec![SceneObject::new(
                transform,
                MeshHandle::from_raw(0),
                MaterialHandle::from_raw(0),
            )],
        )
        .unwrap(),
        terrain: None,
        effects: crate::tests::scene(false).effects().cloned(),
    })
    .unwrap()
}

/// Draws the resident into a clamped HDR presentation, as the viewer does, and reads the output
/// that presentation shows in `target`.
fn frame(resident: &mut Resident, context: &GpuContext, target: &mut OffscreenTarget) -> RgbaImage {
    let options = crate::tests::options();
    let view = crate::OrbitCamera::new(options.pose, options.orbit)
        .unwrap()
        .view(options.camera, target.viewport())
        .unwrap();
    let mut presentation =
        crate::presentation::fixtures::presentation(context, COLOR, target.viewport());
    let mut encoder = context.submission().begin(context.device()).unwrap();
    resident
        .render(
            context,
            &view,
            &presentation.targets,
            &mut encoder,
            presentation.scheduler.encoding(),
        )
        .unwrap();
    presentation
        .present(&mut encoder, target.color_view())
        .unwrap();
    target.encode_readback(&mut encoder).unwrap();
    let submission = encoder.finish().submit().unwrap();
    target
        .read_encoded(context, submission.index().unwrap())
        .unwrap()
}

pub(crate) fn shadow_settings() -> DirectionalShadowSettings {
    DirectionalShadowSettings {
        focus_meters: [0.0, 0.0, 0.0].into(),
        half_extent_meters: 4.0,
        depth_half_extent_meters: 4.0,
        resolution: 128,
        depth_bias: 0.001,
        normal_bias_meters: 0.01,
        refresh_policy: worldrunner_render_scene::shadows::CascadeRefreshPolicy::default(),
    }
}

#[test]
fn viewer_callback_edits_flush_in_plain_and_shadowed_residents() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    for shadows in [None, Some(shadow_settings())] {
        let mut resident =
            Resident::new(&context, &source(), shadows, crate::tests::CLAMP).unwrap();
        let mut target = OffscreenTarget::new(
            context.device(),
            Viewport {
                width: 64,
                height: 64,
            },
        )
        .unwrap();
        let initial = frame(&mut resident, &context, &mut target);
        assert!(
            initial
                .pixels
                .chunks_exact(4)
                .any(|pixel| pixel[..3] != [0, 0, 0])
        );
        let handle = resident.scene_mut().instance_handles().next().unwrap();
        resident
            .scene_mut()
            .set_instance_visible(handle, false)
            .unwrap();
        let hidden = frame(&mut resident, &context, &mut target);
        assert!(
            hidden
                .pixels
                .chunks_exact(4)
                .all(|pixel| pixel[..3] == [0, 0, 0])
        );
        let (object, _) = resident.scene_mut().instance(handle).unwrap();
        resident
            .scene_mut()
            .set_instance_transform(
                handle,
                SceneTransform {
                    position_millimeters: [100_000, 0, 0],
                    ..*object.transform()
                },
            )
            .unwrap();
        resident
            .scene_mut()
            .set_instance_visible(handle, true)
            .unwrap();
        assert_eq!(frame(&mut resident, &context, &mut target), hidden);
        assert!(
            resident
                .scene_mut()
                .flush_instances(context.device(), context.submission())
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn shadowed_viewer_encodes_geometry_output_and_capture_in_one_host_submission() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let options = crate::tests::options();
    let view = crate::OrbitCamera::new(options.pose, options.orbit)
        .unwrap()
        .view(options.camera, size)
        .unwrap();
    let mut resident = Resident::new(
        &context,
        &source(),
        Some(shadow_settings()),
        crate::tests::CLAMP,
    )
    .unwrap();
    let mut presentation = crate::presentation::fixtures::presentation(&context, COLOR, size);
    let mut output = OffscreenTarget::new(context.device(), size).unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    resident
        .render(
            &context,
            &view,
            &presentation.targets,
            &mut encoder,
            presentation.scheduler.encoding(),
        )
        .unwrap();
    assert_fourth_cascade(&resident, 0);
    presentation
        .present(&mut encoder, output.color_view())
        .unwrap();
    output.encode_readback(&mut encoder).unwrap();
    let submission = encoder.finish().submit().unwrap();
    assert_fourth_cascade(&resident, 1);
    let image = output
        .read_encoded(&context, submission.index().unwrap())
        .unwrap();
    let expected = worldrunner_render_scene::shadows::capture_scene_shadowed(
        &context,
        &source(),
        &view,
        shadow_settings(),
    )
    .unwrap();
    assert_eq!(
        image, expected,
        "the clamped presentation is byte-equivalent to direct capture"
    );
    assert!(
        image
            .pixels
            .chunks_exact(4)
            .any(|pixel| pixel[..3] != [0, 0, 0])
    );
}

fn assert_fourth_cascade(resident: &Resident, expected: usize) {
    let Resident::Shadowed(renderer) = resident else {
        panic!("expected shadowed resident")
    };
    assert_eq!(renderer.cascade_view_stats(3).considered, expected);
}

fn publish(
    context: &GpuContext,
    streaming: &mut super::readiness::Streaming,
    resident: &mut Resident,
    host: &mut crate::RetainedHost,
) {
    let mut presentation = crate::presentation::fixtures::presentation(
        context,
        COLOR,
        Viewport {
            width: 64,
            height: 64,
        },
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while host.ready_generation() != host.accepted_generation() {
        context.device().poll(wgpu::PollType::Poll).unwrap();
        host.stage_render();
        streaming
            .publish(context, resident, &mut presentation, &mut host.render, None)
            .unwrap();
        host.apply_render_effects();
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
}

fn replace_tables(host: &mut crate::RetainedHost) -> SceneObject {
    let mut meshes = host.scene().geometry().meshes().to_vec();
    meshes.push(meshes[0].clone());
    let mut materials = host.scene().resources().materials().to_vec();
    materials.push(materials[0]);
    let resources =
        SceneResources::new(host.scene().resources().textures().to_vec(), materials).unwrap();
    host.apply(crate::RetainedUpdate::Resources { resources, meshes })
        .unwrap();
    SceneObject::new(
        *host.object(crate::ObjectId(0)).unwrap().transform(),
        MeshHandle::from_raw(1),
        MaterialHandle::from_raw(1),
    )
}

#[test]
fn retained_tint_only_replace_changes_next_generation_pixels() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    assert_in_place_replace(true, false);
}

#[test]
fn retained_transform_only_replace_preserves_handle_and_sparse_writes() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    assert_in_place_replace(false, true);
}

#[test]
fn retained_combined_replace_applies_tint_and_transform() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    assert_in_place_replace(true, true);
}

fn assert_in_place_replace(tint: bool, transform: bool) {
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let base = source();
    let original = base.geometry().objects()[0];
    let offscreen = SceneObject::new(
        SceneTransform {
            position_millimeters: [100_000, 0, 0],
            ..*original.transform()
        },
        original.mesh(),
        original.material(),
    );
    let scene = scene_with_objects(&base, vec![offscreen, original, offscreen]);
    let replacement = SceneObject::new(
        SceneTransform {
            position_millimeters: if transform { [700, 0, 0] } else { [0; 3] },
            ..*original.transform()
        },
        original.mesh(),
        original.material(),
    )
    .with_tint(if tint {
        SceneTint::new([0, 1_000_000, 0]).unwrap()
    } else {
        original.tint()
    });
    let expected_scene = scene_with_objects(&base, vec![offscreen, replacement, offscreen]);
    for shadows in [None, Some(shadow_settings())] {
        assert_replace_frame(&context, &scene, &expected_scene, replacement, shadows);
    }
}

fn assert_replace_frame(
    context: &GpuContext,
    scene: &RenderScene,
    expected_scene: &RenderScene,
    replacement: SceneObject,
    shadows: Option<DirectionalShadowSettings>,
) {
    use crate::{ObjectId, RetainedHost, RetainedUpdate};
    let mut host = RetainedHost::new(scene.clone(), crate::tests::options()).unwrap();
    let mut resident = Resident::new(context, scene, shadows, crate::tests::CLAMP).unwrap();
    let mut streaming = super::readiness::Streaming::new(shadows, crate::tests::CLAMP);
    let mut target = OffscreenTarget::new(
        context.device(),
        Viewport {
            width: 64,
            height: 64,
        },
    )
    .unwrap();
    let initial = frame(&mut resident, context, &mut target);
    let handles = resident.scene_mut().instance_handles().collect::<Vec<_>>();
    let generation = host.ready_generation();
    host.apply(RetainedUpdate::Replace {
        id: ObjectId(1),
        object: replacement,
    })
    .unwrap();
    publish(context, &mut streaming, &mut resident, &mut host);
    assert!(host.ready_generation() > generation);
    assert_eq!(host.ready_generation(), host.accepted_generation());
    assert_replacement_writes(context, resident.scene_mut(), &handles, expected_scene);
    let updated = frame(&mut resident, context, &mut target);
    assert_ne!(updated, initial);
    let mut expected =
        Resident::new(context, expected_scene, shadows, crate::tests::CLAMP).unwrap();
    assert_eq!(updated, frame(&mut expected, context, &mut target));
    if replacement.tint() != SceneTint::WHITE {
        assert!(
            updated
                .pixels
                .chunks_exact(4)
                .all(|pixel| pixel[0] == 0 && pixel[2] == 0)
        );
        assert!(updated.pixels.chunks_exact(4).any(|pixel| pixel[1] > 0));
    }
}

fn scene_with_objects(base: &RenderScene, objects: Vec<SceneObject>) -> RenderScene {
    RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: SceneGeometry::new(base.geometry().meshes().to_vec(), objects).unwrap(),
        terrain: None,
        effects: base.effects().cloned(),
    })
    .unwrap()
}

fn assert_replacement_writes(
    context: &GpuContext,
    gpu: &mut worldrunner_render_scene::draw::SceneGpu,
    handles: &[worldrunner_render_scene::draw::InstanceHandle],
    expected_scene: &RenderScene,
) {
    assert_eq!(gpu.instance_handles().collect::<Vec<_>>(), handles);
    for (&handle, &object) in handles.iter().zip(expected_scene.geometry().objects()) {
        assert_eq!(gpu.instance(handle).unwrap(), (object, true));
    }
    assert_eq!(
        gpu.flush_instances(context.device(), context.submission())
            .unwrap(),
        vec![worldrunner_render_scene::draw::InstanceWrite {
            mesh: 0,
            material: 0,
            instances: 1..2,
        }]
    );
    assert!(
        gpu.flush_instances(context.device(), context.submission())
            .unwrap()
            .is_empty()
    );
}

fn streaming_terrain_replacement(base: &SceneTerrain) -> SceneTerrain {
    SceneTerrain::new(SceneTerrainParts {
        columns: base.columns(),
        rows: base.rows(),
        origin_east_millimeters: base.origin_east_millimeters(),
        origin_north_millimeters: base.origin_north_millimeters(),
        sample_spacing_millimeters: base.sample_spacing_millimeters(),
        heights_millimeters: base.heights_millimeters().to_vec(),
        surface_indices: base.surface_indices().to_vec(),
        surfaces: vec![SceneTerrainSurface::new(
            MaterialHandle::from_raw(0),
            SceneTerrainAppearance {
                tint_percent: [15, 100, 15],
                ..SceneTerrainAppearance::NEUTRAL
            },
        )],
        lod_policy: base.lod_policy(),
    })
    .unwrap()
    .with_streaming_policy(base.streaming_policy())
}

#[test]
fn streaming_retained_install_replace_remove_pixels_and_generations() {
    use crate::{RetainedHost, RetainedUpdate};
    use std::sync::Arc;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let base = terrain_source();
    let terrain = Arc::new(
        base.terrain()
            .unwrap()
            .clone()
            .with_streaming_policy(Some(TerrainStreamingPolicy::new(1, 9, 4, 1000).unwrap())),
    );
    let empty = base.with_terrain(None).unwrap();
    let mut host = RetainedHost::new(empty.clone(), crate::tests::options()).unwrap();
    let mut resident = Resident::new(&context, &empty, None, crate::tests::CLAMP).unwrap();
    let mut streaming = super::readiness::Streaming::new(None, crate::tests::CLAMP);
    let mut target = OffscreenTarget::new(
        context.device(),
        Viewport {
            width: 64,
            height: 64,
        },
    )
    .unwrap();
    let absent = frame(&mut resident, &context, &mut target);
    host.apply(RetainedUpdate::Terrain(Some(terrain.clone())))
        .unwrap();
    assert_eq!(host.ready_generation(), 0);
    publish(&context, &mut streaming, &mut resident, &mut host);
    assert_eq!(host.ready_generation(), 1);
    let installed = frame(&mut resident, &context, &mut target);
    assert_ne!(installed, absent);
    host.apply(RetainedUpdate::Terrain(Some(Arc::new(
        streaming_terrain_replacement(&terrain),
    ))))
    .unwrap();
    assert_eq!(host.ready_generation(), 1);
    publish(&context, &mut streaming, &mut resident, &mut host);
    assert_eq!(host.ready_generation(), 2);
    assert_ne!(frame(&mut resident, &context, &mut target), installed);
    host.apply(RetainedUpdate::Terrain(None)).unwrap();
    assert_eq!(host.ready_generation(), 2);
    publish(&context, &mut streaming, &mut resident, &mut host);
    assert_eq!(host.ready_generation(), 3);
    assert_eq!(frame(&mut resident, &context, &mut target), absent);
}

#[test]
fn retained_casts_shadow_replace_preserves_handle_and_receiving_membership() {
    use crate::{ObjectId, RetainedHost, RetainedUpdate};
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let scene = source();
    let mut host = RetainedHost::new(scene.clone(), crate::tests::options()).unwrap();
    let mut resident = Resident::new(
        &context,
        &scene,
        Some(shadow_settings()),
        crate::tests::CLAMP,
    )
    .unwrap();
    let mut streaming =
        super::readiness::Streaming::new(Some(shadow_settings()), crate::tests::CLAMP);
    let handle = resident.scene_mut().instance_handles().next().unwrap();
    let original = resident.scene_mut().instance(handle).unwrap().0;
    for casts in [false, true] {
        let replacement = original.with_casts_shadow(casts);
        host.apply(RetainedUpdate::Replace {
            id: ObjectId(0),
            object: replacement,
        })
        .unwrap();
        publish(&context, &mut streaming, &mut resident, &mut host);
        assert_eq!(host.object(ObjectId(0)), Some(replacement));
        assert_eq!(
            resident.scene_mut().instance_handles().next().unwrap(),
            handle
        );
        assert_eq!(
            resident.scene_mut().instance(handle).unwrap(),
            (replacement, true)
        );
    }
}

mod decals;
