use super::*;
use crate::compositor::PrefixScene;
use crate::test_support::upload_scene;
use crate::{
    draw::{DrawCount, ObjectDraws, ObjectRecording},
    offscreen::OffscreenTarget,
};

#[test]
fn submitted_draw_statistics_track_visibility_without_counting_cancelled_frames() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 3);
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let mut target = target(&context);
    let handles: Vec<_> = gpu.instance_handles().collect();
    gpu.set_instance_visible(handles[1], false).unwrap();
    let frame = frame_from(pose());
    let mut scheduler = SceneScheduler::new(&context, target.viewport());
    let mut encoder = context.submission().begin(context.device()).unwrap();
    scheduler
        .renderer
        .encoding()
        .encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines,
            },
            crate::compositor::ColorDepth {
                color: &scheduler.color,
                depth: &scheduler.depth,
            },
            frame,
        )
        .unwrap();
    assert_eq!(
        gpu.statistics().passes.opaque_objects,
        ObjectDraws::default()
    );
    drop(encoder);
    assert_eq!(
        gpu.statistics().passes.opaque_objects,
        ObjectDraws::default()
    );
    gpu.set_frame(context.submission(), frame);
    target.render(&context, &mut gpu, &pipelines).unwrap();
    let stats = gpu.statistics();
    // The stock frame gathers the view's visible instances, so the batch's two visible
    // instances, either side of the hidden one, are one draw.
    assert_eq!(
        stats.passes.opaque_objects.recording,
        ObjectRecording::Compacted
    );
    assert_eq!(
        stats.passes.opaque_objects.meshes,
        DrawCount {
            calls: 1,
            instances: 2
        }
    );
    assert_eq!(stats.passes.opaque_objects.impostors, DrawCount::default());
    assert_eq!(stats.passes.prepass_objects, ObjectDraws::default());
    assert_eq!(stats.textures.resident_bytes, 8);
    assert_eq!(
        stats.mesh_buffers.resident_bytes,
        4 * crate::geometry::VERTEX_STRIDE + 6 * 4
    );
    assert_eq!(stats.decals_total, 0);
    assert_eq!(stats.decals_visible, 0);
    let first = gpu.take_statistics();
    assert_eq!(first.textures.uploaded_bytes, 8);
    assert_eq!(
        first.mesh_buffers.uploaded_bytes,
        first.mesh_buffers.resident_bytes
    );
    assert_eq!(gpu.take_statistics().textures.uploaded_bytes, 0);
    gpu.set_instance_visible(handles[1], true).unwrap();
    gpu.set_frame(context.submission(), frame);
    target.render(&context, &mut gpu, &pipelines).unwrap();
    assert_eq!(
        gpu.statistics().passes.opaque_objects.meshes,
        DrawCount {
            calls: 1,
            instances: 3
        }
    );
}

#[test]
fn replacements_before_the_first_take_add_to_the_uploaded_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 1);
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let initial = gpu.statistics();
    let replacements = crate::draw::PreparedReplacements::new(
        &source,
        &worldrunner_render_plan::SceneReplacements {
            textures: vec![(
                worldrunner_render_plan::TextureHandle::from_raw(0),
                source.resources().textures()[0].clone(),
            )],
            meshes: vec![(
                worldrunner_render_plan::MeshHandle::from_raw(0),
                source.geometry().meshes()[0].clone(),
            )],
        },
    )
    .unwrap();
    gpu.replace_resources_prepared(
        context.device(),
        context.submission(),
        &pipelines,
        &replacements,
    )
    .unwrap();
    let taken = gpu.take_statistics();
    for (name, before, after) in [
        ("textures", initial.textures, taken.textures),
        ("meshes", initial.mesh_buffers, taken.mesh_buffers),
    ] {
        assert!(before.resident_bytes > 0, "{name}");
        assert_eq!(before.uploaded_bytes, before.resident_bytes, "{name}");
        assert_eq!(after.resident_bytes, before.resident_bytes, "{name}");
        assert_eq!(after.uploaded_bytes, 2 * before.resident_bytes, "{name}");
    }
    let next = gpu.take_statistics();
    assert_eq!(next.textures.uploaded_bytes, 0);
    assert_eq!(next.mesh_buffers.uploaded_bytes, 0);
}

#[test]
fn draw_statistics_classify_impostors_and_count_lod_material_slots() {
    use worldrunner_render_plan::SceneFadeDirection;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let impostor = super::fade_handoff::handoff_scene(true, true, &[SceneFadeDirection::Keep]);
    let cases = [
        (
            impostor,
            frame_from(pose()),
            DrawCount {
                calls: 0,
                instances: 0,
            },
            DrawCount {
                calls: 1,
                instances: 1,
            },
        ),
        (
            super::lod_material::scene(true),
            super::lod_material::selection_frame(5_001),
            DrawCount {
                calls: 2,
                instances: 2,
            },
            DrawCount {
                calls: 0,
                instances: 0,
            },
        ),
    ];
    for (source, frame, meshes, impostors) in cases {
        let mut gpu =
            upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
        gpu.set_frame(context.submission(), frame);
        let mut target = target(&context);
        target.render(&context, &mut gpu, &pipelines).unwrap();
        let drawn = gpu.statistics().passes.opaque_objects;
        assert_eq!(drawn.meshes, meshes);
        assert_eq!(drawn.impostors, impostors);
    }
}

#[test]
fn decal_statistics_apply_visibility_and_shader_capacity_at_submission() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut outside = super::decals::decal();
    outside.transform.position_millimeters = [100_000; 3];
    let mut decals = vec![super::decals::decal(); 33];
    decals.push(outside);
    let source = super::decals::source(false, false)
        .with_decals(decals)
        .unwrap();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let mut renderer = crate::compositor::FrameRenderer::new(context.device());
    let target = target(&context);
    let mut encoder = context.submission().begin(context.device()).unwrap();
    renderer
        .encoding()
        .encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines,
            },
            crate::compositor::ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment(),
            },
            frame_from(pose()),
        )
        .unwrap();
    assert_eq!(gpu.statistics().decals_visible, 0);
    assert_eq!(gpu.statistics().decals_total, 0);
    encoder.finish().submit().unwrap().index().unwrap();
    assert_eq!(gpu.statistics().decals_visible, 32);
    assert_eq!(gpu.statistics().decals_total, 34);
}

fn target(context: &GpuContext) -> OffscreenTarget {
    OffscreenTarget::new(
        context.device(),
        Viewport {
            width: 16,
            height: 16,
        },
    )
    .unwrap()
}

#[test]
fn raw_terrain_and_sky_draw_preserves_submitted_statistics() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = terrain_scene(1);
    let atmosphere = worldrunner_render_plan::SceneAtmosphere {
        celestial_composition: worldrunner_render_plan::SceneCelestialComposition::Inherit,
        celestial_exposure_micro: None,
        background_depth_policy:
            worldrunner_render_plan::SceneBackgroundDepthPolicy::ConstantDistance,
        scattering: None,
        horizon_radiance_micro: [1_000_000; 3],
        zenith_radiance_micro: [1_000_000; 3],
        gradient_exponent_micro: 1_000_000,
        sun_angular_radius_millidegrees: 0,
        fog: None,
        discs: vec![],
        meshes: vec![],
        background_distance_millimeters: 20_000,
    };
    let source = base
        .with_objects_and_effects(
            base.geometry().objects().to_vec(),
            Some(
                base.effects()
                    .unwrap()
                    .clone()
                    .with_atmosphere(atmosphere)
                    .unwrap(),
            ),
        )
        .unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let gpu = upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    gpu.set_frame(context.submission(), frame_from(pose()));
    let previous = gpu.statistics();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    raw_draw(context.device(), &mut encoder, &gpu, &pipelines);
    encoder.finish().submit().unwrap().index().unwrap();
    assert_eq!(gpu.statistics(), previous);
}

fn raw_draw(
    device: &Device,
    encoder: &mut CommandEncoder,
    gpu: &SceneGpu,
    pipelines: &ScenePipelines,
) {
    let views = [TextureFormat::Rgba16Float, TextureFormat::Depth32Float].map(|format| {
        device
            .create_texture(&TextureDescriptor {
                label: None,
                size: Extent3d {
                    width: 16,
                    height: 16,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&TextureViewDescriptor::default())
    });
    let pass = worldrunner_render_gpu::submission::RecordingRenderPass::begin(
        encoder,
        &RenderPassDescriptor {
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &views[0],
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::BLACK),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &views[1],
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.0),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        },
    )
    .unwrap();
    gpu.draw(pass, pipelines).unwrap();
}
