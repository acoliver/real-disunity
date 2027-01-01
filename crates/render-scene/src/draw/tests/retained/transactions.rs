use super::*;
use crate::compositor::PrefixScene;
use crate::test_support::upload_scene;
use worldrunner_render_gpu::submission::{
    PrepareError, PreparedFrame, SubmitError, TransactionError,
};
use worldrunner_render_post::FrameError;

fn prepare(
    context: &GpuContext,
    gpu: &mut SceneGpu,
    pipelines: &ScenePipelines,
    scheduler: &mut SceneScheduler,
) -> PreparedFrame {
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            scheduler.renderer.encoding().encode_scene(
                context.device(),
                encoder,
                PrefixScene { gpu, pipelines },
                crate::compositor::ColorDepth {
                    color: &scheduler.color,
                    depth: &scheduler.depth,
                },
                frame_from(pose()),
            )
        })
        .unwrap()
}

#[test]
fn cancelling_resident_uploads_preserves_pending_edits_until_submission() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 2);
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let mut scheduler = SceneScheduler::new(&context, retained_target(&context).viewport());
    let handle = gpu.instance_handles().next().unwrap();
    gpu.set_instance_transform(handle, moved(1234)).unwrap();
    let pending = pending_ranges(&gpu);
    let frame = prepare(&context, &mut gpu, &pipelines, &mut scheduler);
    assert_eq!(gpu.current_frame(), None);
    assert_eq!(
        gpu.instances
            .batches
            .values()
            .next()
            .unwrap()
            .pending_ranges(),
        pending
    );
    assert_busy(&context, &mut gpu, &pipelines);
    frame.cancel();
    assert_eq!(gpu.current_frame(), None);
    let frame = prepare(&context, &mut gpu, &pipelines, &mut scheduler);
    drop(frame);
    assert_eq!(
        gpu.instances
            .batches
            .values()
            .next()
            .unwrap()
            .pending_ranges(),
        pending
    );
    let submitted = prepare(&context, &mut gpu, &pipelines, &mut scheduler)
        .submit()
        .unwrap();
    assert!(gpu.current_frame().is_some());
    assert!(
        gpu.instances
            .batches
            .values()
            .next()
            .unwrap()
            .pending_ranges()
            .is_empty()
    );
    let next = prepare(&context, &mut gpu, &pipelines, &mut scheduler);
    next.cancel();
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submitted.index().unwrap()),
            timeout: None,
        })
        .unwrap();
}

fn target_busy(
    context: &GpuContext,
    gpu: &mut SceneGpu,
    pipelines: &ScenePipelines,
) -> Result<crate::offscreen::RgbaImage, crate::offscreen::OffscreenError> {
    retained_target(context).render(context, gpu, pipelines)
}

fn assert_busy(context: &GpuContext, gpu: &mut SceneGpu, pipelines: &ScenePipelines) {
    assert!(matches!(
        context
            .submission()
            .prepare(context.device(), |_, _| Ok::<_, ()>(())),
        Err(PrepareError::Busy(_))
    ));
    assert!(matches!(
        gpu.flush_instances(context.device(), context.submission()),
        Err(DrawError::Submission(SubmitError::Busy(_)))
    ));
    assert!(matches!(
        target_busy(context, gpu, pipelines),
        Err(crate::offscreen::OffscreenError::Submission(
            SubmitError::Busy(_)
        ))
    ));
}

fn pending_ranges(gpu: &SceneGpu) -> Vec<std::ops::Range<u32>> {
    gpu.instances
        .batches
        .values()
        .next()
        .unwrap()
        .pending_ranges()
}

#[test]
fn cancelled_camera_does_not_change_a_later_resident_draw() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 2);
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let mut target = retained_target(&context);
    let mut scheduler = SceneScheduler::new(&context, target.viewport());
    prepare(&context, &mut gpu, &pipelines, &mut scheduler)
        .submit()
        .unwrap()
        .index()
        .unwrap();
    let expected = target.render(&context, &mut gpu, &pipelines).unwrap();
    let old_stats = gpu.view_stats();
    gpu.select_frame_slot(1);
    let mut camera = frame_from(pose());
    camera.view_projection = glam::Mat4::from_translation(glam::Vec3::splat(1000.0));
    let cancelled = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            scheduler.renderer.encoding().encode_scene(
                context.device(),
                encoder,
                PrefixScene {
                    gpu: &mut gpu,
                    pipelines: &pipelines,
                },
                crate::compositor::ColorDepth {
                    color: &scheduler.color,
                    depth: &scheduler.depth,
                },
                camera,
            )
        })
        .unwrap();
    cancelled.cancel();
    assert_eq!(
        target
            .render(&context, &mut gpu, &pipelines)
            .unwrap()
            .pixels,
        expected.pixels
    );
    assert_eq!(gpu.view_stats(), old_stats);
}

#[test]
fn cancelled_growth_with_empty_sparse_receipt_reinitializes_the_buffer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 2);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let expected = gpu.instances.batches.values().next().unwrap().bytes.clone();
    let object = source.geometry().objects()[0];
    let added: Vec<_> = (0..16)
        .map(|_| gpu.add_instance(object, true).unwrap())
        .collect();
    let cancelled = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            gpu.flush_instances_encoded(context.device(), encoder)
                .map(|_| ())
        })
        .unwrap();
    cancelled.cancel();
    for handle in added {
        gpu.remove_instance(handle).unwrap();
    }
    assert!(pending_ranges(&gpu).is_empty());
    assert!(
        gpu.flush_instances(context.device(), context.submission())
            .unwrap()
            .is_empty()
    );
    let batch = gpu.instances.batches.values().next().unwrap();
    assert!(!batch.has_pending());
    assert_eq!(
        super::scheduler::buffer_bytes(
            &context,
            batch.buffer.as_deref().unwrap(),
            expected.len() as u64
        ),
        expected
    );
}

#[test]
fn owned_statistics_can_be_retained_across_publication() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 2);
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let mut scheduler = SceneScheduler::new(&context, retained_target(&context).viewport());
    let prepared = prepare(&context, &mut gpu, &pipelines, &mut scheduler);
    let previous = gpu.view_stats();
    let shadow = gpu.shadow_view_stats();
    prepared.submit().unwrap().index().unwrap();
    assert_eq!(previous.considered, 0);
    assert_eq!(shadow.considered, 0);
    assert_eq!(gpu.view_stats().considered, 2);
}

#[test]
fn resident_upload_rejects_standalone_and_foreign_encoders() {
    use worldrunner_render_gpu::submission::TransactionError;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 2);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let handle = gpu.instance_handles().next().unwrap();
    gpu.set_instance_transform(handle, moved(4321)).unwrap();
    let mut foreign = context
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert_eq!(
        gpu.flush_instances_encoded(context.device(), &mut foreign)
            .unwrap_err(),
        FrameError::Transaction(TransactionError::Missing)
    );
    let rejected = context.submission().prepare(context.device(), |_, _| {
        gpu.flush_instances_encoded(context.device(), &mut foreign)
            .map(|_| ())
    });
    assert!(matches!(
        rejected,
        Err(PrepareError::Preparation(FrameError::Transaction(
            TransactionError::ForeignEncoder
        )))
    ));
    assert!(!pending_ranges(&gpu).is_empty());
    gpu.flush_instances(context.device(), context.submission())
        .unwrap();
    assert!(pending_ranges(&gpu).is_empty());
}

#[test]
fn abandoned_standalone_draw_does_not_publish_selection() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 2);
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    gpu.set_frame(context.submission(), frame_from(pose()));
    let mut target = retained_target(&context);
    let before = gpu.view_stats();
    let mut encoder = context
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert_eq!(
        record_scene(
            &mut encoder,
            target.color_view(),
            target.depth_view(),
            &gpu,
            &pipelines,
        ),
        Err(TransactionError::Missing)
    );
    assert_eq!(gpu.view_stats(), before);
    assert!(gpu.views[0].published.read().ranges.is_empty());
    drop(encoder);
    let unrelated = context
        .submission()
        .begin(context.device())
        .unwrap()
        .finish();
    submit_wait(&context, unrelated);
    assert!(
        gpu.instances
            .batches
            .values()
            .all(|batch| batch.history.has_pending())
    );
    assert_eq!(gpu.view_stats(), before);
    assert_eq!(gpu.shadow_view_stats().considered, 0);
    target.render(&context, &mut gpu, &pipelines).unwrap();
    assert_eq!(gpu.view_stats().considered, 2);
    assert!(!gpu.views[0].published.read().ranges.is_empty());
}

#[test]
fn foreign_raw_draw_does_not_publish_with_another_encoders_submission() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 2);
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    gpu.set_frame(context.submission(), frame_from(pose()));
    let mut target = retained_target(&context);
    let before = gpu.view_stats();
    assert!(
        gpu.instances
            .batches
            .values()
            .all(|batch| batch.history.has_pending())
    );
    let mut foreign = context
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let prepared = context
        .submission()
        .prepare(context.device(), |_, _| {
            assert_eq!(
                record_scene(
                    &mut foreign,
                    target.color_view(),
                    target.depth_view(),
                    &gpu,
                    &pipelines,
                ),
                Err(TransactionError::ForeignEncoder)
            );
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(gpu.view_stats(), before);
    drop(foreign);
    submit_wait(&context, prepared);
    assert_eq!(gpu.view_stats(), before);
    assert!(gpu.views[0].published.read().ranges.is_empty());
    assert_eq!(gpu.shadow_view_stats().considered, 0);
    assert!(
        gpu.instances
            .batches
            .values()
            .all(|batch| batch.history.has_pending())
    );
    target.render(&context, &mut gpu, &pipelines).unwrap();
    assert_eq!(gpu.view_stats().considered, 2);
    assert!(!gpu.views[0].published.read().ranges.is_empty());
}

fn submit_wait(context: &GpuContext, prepared: PreparedFrame) {
    let submission = prepared.submit().unwrap();
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission.index().unwrap()),
            timeout: None,
        })
        .unwrap();
}
