use super::*;
use crate::compositor::PrefixScene;
use crate::test_support::upload_scene;
use std::sync::Arc;
use worldrunner_render_post::{
    BufferReadback, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PassEntry, PassSlot,
    PrepareContext, PreparedFeature,
};

struct FailingFeature {
    fail: Arc<crossbeam_utils::atomic::AtomicCell<bool>>,
    sentinel: wgpu::Buffer,
}
impl FrameFeature for FailingFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration::new(PassSlot::Opaque)
    }
    fn build(
        &self,
        _: &worldrunner_render_post::BuildContext<'_>,
    ) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Self {
            fail: self.fail.clone(),
            sentinel: self.sentinel.clone(),
        }))
    }
}
impl PreparedFeature for FailingFeature {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        context.upload_buffer(&self.sentinel, 0, &[255; 4]);
        if self.fail.load() {
            return Err(FrameError::UnsupportedEffect("injected"));
        }
        Ok(())
    }
    fn draw(
        &self,
        _: &DrawContext,
        _: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}

pub(crate) fn buffer_bytes(context: &GpuContext, buffer: &wgpu::Buffer, bytes: u64) -> Vec<u8> {
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let mut readback = BufferReadback::new(context.device(), bytes, 4096).unwrap();
    readback.encode(&mut encoder, buffer).unwrap();
    let submission = encoder.finish().submit().unwrap();
    readback
        .read_encoded(context.device(), Some(submission.index().unwrap()))
        .unwrap()
}

#[test]
fn stock_growth_survives_later_preparation_failure_without_encoder_commands() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 2);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let target = OffscreenTarget::new(
        context.device(),
        crate::Viewport {
            width: 64,
            height: 64,
        },
    )
    .unwrap();
    let mut renderer = crate::compositor::FrameRenderer::new(context.device());
    let fail = Arc::new(crossbeam_utils::atomic::AtomicCell::new(true));
    let sentinel = register_failure(&context, &mut renderer, &fail);
    let handle = gpu.instance_handles().next().unwrap();
    let old_buffer = gpu
        .instances
        .batches
        .values()
        .next()
        .unwrap()
        .buffer
        .as_deref()
        .cloned()
        .unwrap();
    let old_bytes = buffer_bytes(&context, &old_buffer, old_buffer.size());
    gpu.set_instance_transform(handle, moved(1234)).unwrap();
    for _ in 0..8 {
        gpu.add_instance(source.geometry().objects()[0], true)
            .unwrap();
    }
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let frame = frame_from(pose());
    assert_eq!(
        renderer.encoding().encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines
            },
            crate::compositor::ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment()
            },
            frame
        ),
        Err(FrameError::UnsupportedEffect("injected"))
    );
    let batch = gpu.instances.batches.values().next().unwrap();
    assert_eq!(batch.buffer.as_deref().unwrap(), &old_buffer);
    assert_eq!(batch.pending_ranges(), [0..1, 2..10]);
    assert_eq!(gpu.frame.load(), None);
    // Submitting the failed encoder proves that even staged uploads were not appended.
    encoder.finish().submit().unwrap().index().unwrap();
    assert_eq!(buffer_bytes(&context, &sentinel, 4), [0; 4]);
    assert_eq!(
        buffer_bytes(&context, &old_buffer, old_buffer.size()),
        old_bytes
    );
    discard_failed_frame(&context, &mut gpu, &pipelines, &mut renderer, &target);
    fail.store(false);
    assert_retry(&context, &mut gpu, &pipelines, &mut renderer, &target);
}

fn assert_failed_edit_untouched(
    context: &GpuContext,
    gpu: &SceneGpu,
    sentinel: &wgpu::Buffer,
    buffer: &wgpu::Buffer,
    old_bytes: &[u8],
) {
    let batch = gpu.instances.batches.values().next().unwrap();
    assert_eq!(batch.buffer.as_deref().unwrap(), buffer);
    assert_eq!(batch.pending_ranges(), vec![0..1]);
    assert_eq!(gpu.frame.load(), None);
    assert_eq!(buffer_bytes(context, sentinel, 4), [0; 4]);
    assert_eq!(buffer_bytes(context, buffer, buffer.size()), old_bytes);
}

#[test]
fn a_failed_later_feature_does_not_publish_an_edit_when_its_encoder_is_submitted() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 2);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let target = OffscreenTarget::new(
        context.device(),
        crate::Viewport {
            width: 64,
            height: 64,
        },
    )
    .unwrap();
    let mut renderer = crate::compositor::FrameRenderer::new(context.device());
    let fail = Arc::new(crossbeam_utils::atomic::AtomicCell::new(true));
    let sentinel = register_failure(&context, &mut renderer, &fail);
    let handle = gpu.instance_handles().next().unwrap();
    let batch = gpu.instances.batches.values().next().unwrap();
    let buffer = batch.buffer.as_deref().unwrap().clone();
    let old_bytes = buffer_bytes(&context, &buffer, buffer.size());
    gpu.set_instance_transform(handle, moved(1234)).unwrap();
    assert_eq!(
        gpu.instances
            .batches
            .values()
            .next()
            .unwrap()
            .pending_ranges(),
        vec![0..1]
    );
    let mut encoder = context.submission().begin(context.device()).unwrap();
    assert_eq!(
        renderer.encoding().encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines
            },
            crate::compositor::ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment(),
            },
            frame_from(pose()),
        ),
        Err(FrameError::UnsupportedEffect("injected"))
    );
    encoder.finish().submit().unwrap().index().unwrap();
    assert_failed_edit_untouched(&context, &gpu, &sentinel, &buffer, &old_bytes);
    fail.store(false);
    assert_retry(&context, &mut gpu, &pipelines, &mut renderer, &target);
}

#[test]
fn published_slots_leave_the_dirty_set() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 4);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let target = OffscreenTarget::new(
        context.device(),
        crate::Viewport {
            width: 64,
            height: 64,
        },
    )
    .unwrap();
    let mut renderer = crate::compositor::FrameRenderer::new(context.device());
    let mut publish = |gpu: &mut SceneGpu| {
        let mut encoder = context.submission().begin(context.device()).unwrap();
        renderer
            .encoding()
            .encode_scene(
                context.device(),
                &mut encoder,
                PrefixScene {
                    gpu,
                    pipelines: &pipelines,
                },
                crate::compositor::ColorDepth {
                    color: &target.color_attachment(),
                    depth: &target.depth_attachment(),
                },
                frame_from(pose()),
            )
            .unwrap();
        encoder.finish().submit().unwrap().index().unwrap();
    };
    let handles: Vec<_> = gpu.instance_handles().collect();
    for handle in &handles {
        gpu.set_instance_transform(*handle, moved(500)).unwrap();
    }
    publish(&mut gpu);
    publish(&mut gpu);
    let batch = gpu.instances.batches.values().next().unwrap();
    assert_eq!(batch.dirty_count(), 0);
    gpu.set_instance_transform(handles[2], moved(900)).unwrap();
    let batch = gpu.instances.batches.values().next().unwrap();
    assert_eq!(batch.pending_ranges(), vec![2..3]);
    publish(&mut gpu);
    publish(&mut gpu);
    let batch = gpu.instances.batches.values().next().unwrap();
    assert_eq!(batch.dirty_count(), 0);
    assert_eq!(
        buffer_bytes(
            &context,
            batch.buffer.as_deref().unwrap(),
            batch.bytes.len() as u64
        ),
        batch.bytes
    );
}

#[test]
fn invalid_plain_contract_does_not_publish_frame_or_consume_uploads() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(SceneAlphaMode::Opaque, false, 1);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    let target = OffscreenTarget::new(
        context.device(),
        crate::Viewport {
            width: 64,
            height: 64,
        },
    )
    .unwrap();
    let wrong = worldrunner_render_post::color_texture(
        context.device(),
        "wrong",
        [16, 16],
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let color = worldrunner_render_post::AttachmentView::new(
        worldrunner_render_post::ResourceRef::new("scene color"),
        &wrong,
    )
    .unwrap();
    let handle = gpu.instance_handles().next().unwrap();
    gpu.set_instance_transform(handle, moved(1234)).unwrap();
    let mut renderer = crate::compositor::FrameRenderer::new(context.device());
    let before = buffer_bytes(&context, &gpu.frame_buffer, gpu.frame_buffer.size());
    let mut encoder = context.submission().begin(context.device()).unwrap();
    assert!(matches!(
        renderer.encoding().encode_scene(context.device(), &mut encoder, PrefixScene { gpu: &mut gpu, pipelines: &pipelines }, crate::compositor::ColorDepth { color: &color, depth: &target.depth_attachment() }, frame_from(pose())),
        Err(FrameError::AttachmentContract(entry)) if entry == PassEntry::new(PassSlot::Opaque)
    ));
    assert_eq!(gpu.frame.load(), None);
    encoder.finish().submit().unwrap().index().unwrap();
    assert_eq!(
        buffer_bytes(&context, &gpu.frame_buffer, gpu.frame_buffer.size()),
        before
    );
    assert!(gpu.instances.batches.values().next().unwrap().has_pending());
}

fn assert_retry(
    context: &GpuContext,
    gpu: &mut SceneGpu,
    pipelines: &ScenePipelines,
    renderer: &mut crate::compositor::FrameRenderer,
    target: &OffscreenTarget,
) {
    let mut encoder = context.submission().begin(context.device()).unwrap();
    renderer
        .encoding()
        .encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene { gpu, pipelines },
            crate::compositor::ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment(),
            },
            frame_from(pose()),
        )
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    let batch = gpu.instances.batches.values().next().unwrap();
    assert!(batch.pending_ranges().is_empty());
    assert_eq!(
        buffer_bytes(
            context,
            batch.buffer.as_deref().unwrap(),
            batch.bytes.len() as u64
        ),
        batch.bytes
    );
}

pub(crate) fn register_failure(
    context: &GpuContext,
    renderer: &mut crate::compositor::FrameRenderer,
    fail: &Arc<crossbeam_utils::atomic::AtomicCell<bool>>,
) -> wgpu::Buffer {
    let sentinel = context.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    renderer
        .register(
            context.device(),
            Box::new(FailingFeature {
                fail: fail.clone(),
                sentinel: sentinel.clone(),
            }),
        )
        .unwrap();
    sentinel
}

fn discard_failed_frame(
    context: &GpuContext,
    gpu: &mut SceneGpu,
    pipelines: &ScenePipelines,
    renderer: &mut crate::compositor::FrameRenderer,
    target: &OffscreenTarget,
) {
    let mut encoder = context.submission().begin(context.device()).unwrap();
    assert_eq!(
        renderer.encoding().encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene { gpu, pipelines },
            crate::compositor::ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment()
            },
            frame_from(pose())
        ),
        Err(FrameError::UnsupportedEffect("injected"))
    );
    drop(encoder);
}

mod stock_growth_registered_recorder_refusal {
    use super::*;
    use worldrunner_render_post::{
        AttachmentView, FeaturePass, PassDeclaration, PlanningViews, PreparedAccess,
        PreparedCommands, PreparedCompute, PreparedRefusal, PreparedWrite, ResourceRef,
        StorageWrite,
    };
    /// The compute pass a feature with a storage target plans for itself.
    const OWN_PASS: PassEntry = PassEntry::nth(PassSlot::ScreenSpaceAfterTransparent, 1);
    const OWN_WRITE: ResourceRef = ResourceRef::new("refusing recorder target");
    type Flag = Arc<crossbeam_utils::atomic::AtomicCell<bool>>;
    type Count = Arc<crossbeam_utils::atomic::AtomicCell<usize>>;
    type Fixture = (
        GpuContext,
        SceneGpu,
        ScenePipelines,
        OffscreenTarget,
        crate::compositor::FrameRenderer,
        Flag,
        Count,
        Count,
    );

    #[derive(Debug, thiserror::Error)]
    #[error("recorder refused after close")]
    struct RecorderRefusal;

    struct RefusingRecorder {
        fail: Flag,
        calls: Count,
        /// What the commands write in the feature's own compute pass, if it plans one.
        target: Option<wgpu::Texture>,
    }
    impl RefusingRecorder {
        fn refuse_or_count(&self) -> Result<(), PreparedRefusal> {
            self.calls.store(self.calls.load() + 1);
            if self.fail.load() {
                Err(PreparedRefusal::new(RecorderRefusal))
            } else {
                Ok(())
            }
        }
    }
    impl PreparedCompute for RefusingRecorder {
        fn record_in_pass(
            &self,
            _: &mut wgpu::ComputePass<'_>,
            _: &str,
        ) -> Result<(), PreparedRefusal> {
            self.refuse_or_count()
        }
    }
    impl PreparedCommands for RefusingRecorder {
        fn writes(&self) -> Vec<PreparedWrite> {
            self.target
                .iter()
                .map(|target| PreparedWrite::layer(target, 0, 0))
                .collect()
        }
        fn compute(&self) -> Option<&dyn PreparedCompute> {
            self.target.is_some().then_some(self as _)
        }
        fn retain(&self, _: &wgpu::CommandEncoder) -> Result<(), PreparedRefusal> {
            Ok(())
        }
        fn record(&self, _: &mut wgpu::CommandEncoder, _: &str) -> Result<(), PreparedRefusal> {
            self.refuse_or_count()
        }
    }

    struct RecorderFeature {
        fail: Flag,
        commits: Count,
        calls: Count,
        target: Option<wgpu::Texture>,
    }
    impl FrameFeature for RecorderFeature {
        fn declare(&self) -> FeatureDeclaration {
            FeatureDeclaration::new(PassSlot::Opaque)
        }
        fn plan(
            &self,
            passes: &mut Vec<PassDeclaration>,
            views: &mut PlanningViews<'_>,
        ) -> Result<FeatureDeclaration, FrameError> {
            let Some(target) = &self.target else {
                return Ok(self.declare());
            };
            let view = AttachmentView::new(OWN_WRITE, target)?;
            passes.push(PassDeclaration::compute_pass(
                OWN_PASS.slot(),
                OWN_PASS.occurrence(),
                vec![StorageWrite::new(OWN_WRITE, view.format(), view.size())],
            ));
            views.push(view);
            Ok(FeatureDeclaration {
                passes: vec![FeaturePass::nth(OWN_PASS.slot(), OWN_PASS.occurrence())],
                effects: Vec::new(),
            })
        }
        fn build(
            &self,
            _: &worldrunner_render_post::BuildContext<'_>,
        ) -> Result<Box<dyn PreparedFeature>, FrameError> {
            Ok(Box::new(Self {
                fail: self.fail.clone(),
                commits: self.commits.clone(),
                calls: self.calls.clone(),
                target: self.target.clone(),
            }))
        }
    }
    impl PreparedFeature for RecorderFeature {
        fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
            let label = "refusing recorder";
            let commands = Box::new(RefusingRecorder {
                fail: self.fail.clone(),
                calls: self.calls.clone(),
                target: self.target.clone(),
            });
            if self.target.is_none() {
                return context.record_prepared(label, PreparedAccess::default(), commands);
            }
            let access = PreparedAccess {
                reads: &[],
                writes: &[OWN_WRITE],
            };
            context.record_in_compute_pass(OWN_PASS, label, access, commands)
        }
        fn commit(&mut self, _: &mut PrepareContext<'_>) {
            self.commits.store(self.commits.load() + 1);
        }
        fn draw(
            &self,
            _: &DrawContext,
            _: &mut wgpu::RenderPass<'_>,
        ) -> worldrunner_render_post::DrawRecord {
            worldrunner_render_post::DrawRecord::none()
        }
    }

    fn storage_target(device: &wgpu::Device) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("refusing recorder target"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        })
    }

    fn fixture(own_pass: bool) -> Fixture {
        let context = context();
        let source = scene(SceneAlphaMode::Opaque, false, 2);
        let pipelines =
            ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1))
                .unwrap();
        let gpu =
            upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
        let target = retained_target(&context);
        let mut renderer = crate::compositor::FrameRenderer::new(context.device());
        let fail = Arc::new(crossbeam_utils::atomic::AtomicCell::new(true));
        let commits = Arc::new(crossbeam_utils::atomic::AtomicCell::new(0));
        let calls = Arc::new(crossbeam_utils::atomic::AtomicCell::new(0));
        renderer
            .register(
                context.device(),
                Box::new(RecorderFeature {
                    fail: fail.clone(),
                    commits: commits.clone(),
                    calls: calls.clone(),
                    target: own_pass.then(|| storage_target(context.device())),
                }),
            )
            .unwrap();
        (
            context, gpu, pipelines, target, renderer, fail, commits, calls,
        )
    }

    fn assert_preserved(context: &GpuContext, gpu: &SceneGpu, growth: &Growth) {
        let batch = gpu.instances.batches.values().next().unwrap();
        let held = context
            .submission()
            .census()
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::Instance);
        assert_eq!(
            (batch.buffer.as_deref(), held),
            (Some(&growth.buffer), growth.charge)
        );
        assert_eq!(batch.pending_ranges(), [0..1, 2..10]);
    }

    fn assert_refusal(result: Result<(), FrameError>, calls: &Count) {
        let Err(FrameError::PreparedRefused { label, refusal }) = result else {
            panic!("registered final recorder did not refuse: {result:?}");
        };
        assert_eq!(label, "refusing recorder");
        assert!(refusal.downcast_ref::<RecorderRefusal>().is_some());
        assert_eq!(calls.load(), 1, "final recorder did not run");
    }

    struct Growth {
        buffer: wgpu::Buffer,
        old_bytes: Vec<u8>,
        charge: u64,
    }

    fn grow(context: &GpuContext, gpu: &mut SceneGpu) -> Growth {
        let source = scene(SceneAlphaMode::Opaque, false, 2);
        let handle = gpu.instance_handles().next().unwrap();
        let buffer = gpu
            .instances
            .batches
            .values()
            .next()
            .unwrap()
            .buffer
            .as_deref()
            .unwrap()
            .clone();
        let old_bytes = buffer_bytes(context, &buffer, buffer.size());
        let charge = context
            .submission()
            .census()
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::Instance);
        gpu.set_instance_transform(handle, moved(1234)).unwrap();
        for _ in 0..8 {
            gpu.add_instance(source.geometry().objects()[0], true)
                .unwrap();
        }
        let bytes = gpu.instances.batches.values().next().unwrap().bytes.len() as u64;
        assert!(
            bytes > buffer.size(),
            "fixture must grow the instance buffer"
        );
        Growth {
            buffer,
            old_bytes,
            charge,
        }
    }

    #[test]
    fn stock_growth_with_registered_recorder_refusal_preserves_cancelled_work_for_retry() {
        refuse_cancel_and_retry(false);
    }

    #[test]
    fn stock_growth_with_own_compute_pass_refusal_preserves_cancelled_work_for_retry() {
        refuse_cancel_and_retry(true);
    }

    fn refuse_cancel_and_retry(own_pass: bool) {
        let _session = crate::test_support::SceneTestSession::acquire();
        let (context, mut gpu, pipelines, target, mut renderer, fail, commits, calls) =
            fixture(own_pass);
        let growth = grow(&context, &mut gpu);
        assert_preserved(&context, &gpu, &growth);
        let mut encoder = context.submission().begin(context.device()).unwrap();
        let result = renderer.encoding().encode_scene(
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
        );
        assert_refusal(result, &calls);
        assert_preserved(&context, &gpu, &growth);
        encoder.finish().cancel();
        assert_preserved(&context, &gpu, &growth);
        assert_eq!(
            buffer_bytes(&context, &growth.buffer, growth.buffer.size()),
            growth.old_bytes
        );
        let committed_before_retry = commits.load();
        fail.store(false);
        assert_retry(&context, &mut gpu, &pipelines, &mut renderer, &target);
        assert_eq!(
            commits.load(),
            committed_before_retry + 1,
            "successful retry must commit exactly once"
        );
        assert_eq!(calls.load(), 2, "successful retry must record exactly once");
        assert_ne!(
            gpu.instances
                .batches
                .values()
                .next()
                .unwrap()
                .buffer
                .as_deref()
                .unwrap(),
            &growth.buffer
        );
    }
}
