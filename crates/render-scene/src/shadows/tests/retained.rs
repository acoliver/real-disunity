use super::*;
use crate::offscreen::OffscreenTarget;

#[test]
fn resident_edits_reach_both_shadow_and_color_passes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let baseline = capture_scene(&context, &source, &view()).unwrap();
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let initial = target.read_rgba8(&context).unwrap();
    assert_shadow(&initial, &baseline, Vec3::new(-0.75, 0.0, 0.0));
    let handles: Vec<_> = renderer.scene_mut().instance_handles().collect();
    let occluder = handles[1];
    let original = *renderer
        .scene_mut()
        .instance(occluder)
        .unwrap()
        .0
        .transform();
    let moved = SceneTransform {
        position_millimeters: [100_000, 0, 1_000],
        ..original
    };
    renderer
        .scene_mut()
        .set_instance_transform(occluder, moved)
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let relocated = target.read_rgba8(&context).unwrap();
    assert_lit(&relocated, &baseline, Vec3::new(-0.75, 0.0, 0.0));
    renderer
        .scene_mut()
        .set_instance_transform(occluder, original)
        .unwrap();
    renderer
        .scene_mut()
        .set_instance_visible(occluder, false)
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(target.read_rgba8(&context).unwrap(), relocated);
    renderer
        .scene_mut()
        .set_instance_visible(occluder, true)
        .unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(target.read_rgba8(&context).unwrap(), initial);
    assert!(
        renderer
            .scene_mut()
            .flush_instances(context.device(), context.submission())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_shadowed_frame_whose_batch_cannot_grow_returns_a_memory_error() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let before = target.read_rgba8(&context).unwrap();
    let gpu = renderer.scene_mut();
    let occluder = gpu.instance_handles().nth(1).unwrap();
    let object = gpu.instance(occluder).unwrap().0;
    let mut moved = *object.transform();
    moved.position_millimeters[1] += 1_500;
    gpu.add_instance(object.with_transform(moved), true)
        .unwrap();
    let census = context.submission().census().clone();
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap());
    match render_target(&mut renderer, &mut scheduler, &context, &view(), &target) {
        Err(ShadowError::Schedule(worldrunner_render_post::FrameError::Memory(refusal))) => {
            assert_eq!(refusal.owner, "retained instances");
        }
        other => panic!("expected a memory refusal, got {other:?}"),
    }
    census.set_capacity(0);
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_ne!(target.read_rgba8(&context).unwrap().pixels, before.pixels);
}

#[test]
fn shadow_growth_survives_later_preparation_failure() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let before = target.read_rgba8(&context).unwrap();
    let keys = add_shifted_caster(&mut renderer);
    let buffers = [
        batch_buffer(&renderer, keys[0]),
        batch_buffer(&renderer, keys[1]),
    ];
    let bytes = [
        crate::draw::tests::buffer_bytes(&context, &buffers[0], buffers[0].size()),
        crate::draw::tests::buffer_bytes(&context, &buffers[1], buffers[1].size()),
    ];
    assert!(buffers[1].size() < renderer.gpu.instances.batches[&keys[1]].bytes.len() as u64);
    let pending = renderer.gpu.instances.batches[&keys[1]].pending_ranges();
    assert_eq!(pending, vec![1..2]);
    let fail = std::sync::Arc::new(crossbeam_utils::atomic::AtomicCell::new(true));
    let sentinel = crate::draw::tests::register_failure(&context, &mut scheduler, &fail);
    let census = instance_census(&context);
    submit_failed_frame(&context, &mut renderer, &mut scheduler, &target);
    assert_failed_growth(&context, &renderer, keys, &buffers, &pending, census);
    assert_eq!(renderer.scene_mut().instance_handles().count(), 3);
    assert_eq!(
        crate::draw::tests::buffer_bytes(&context, &sentinel, 4),
        [0; 4]
    );
    for (buffer, prior) in buffers.iter().zip(bytes) {
        assert_eq!(
            crate::draw::tests::buffer_bytes(&context, buffer, buffer.size()),
            prior
        );
    }
    fail.store(false);
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let retried = target.read_rgba8(&context).unwrap();
    let reference = scene(&[[0, 0, 1_000], [0, 1_500, 1_000]], 600_000, None);
    assert_eq!(retried, fresh_shadowed_image(&context, &reference));
    assert_ne!(retried.pixels, before.pixels);
    assert!(
        renderer.gpu.instances.batches[&keys[1]]
            .pending_ranges()
            .is_empty()
    );
}

fn add_shifted_caster(renderer: &mut ShadowedScene) -> [crate::instances::BatchKey; 2] {
    let handles: Vec<_> = renderer.scene_mut().instance_handles().collect();
    assert_eq!(handles.len(), 2);
    let caster = renderer.scene_mut().instance(handles[1]).unwrap().0;
    let mut shifted = *caster.transform();
    shifted.position_millimeters[1] += 1_500;
    renderer
        .scene_mut()
        .add_instance(caster.with_transform(shifted), true)
        .unwrap();
    let key = |handle| renderer.gpu.instances.location(handle).unwrap().0;
    [key(handles[0]), key(handles[1])]
}

fn fresh_shadowed_image(context: &GpuContext, source: &RenderScene) -> crate::offscreen::RgbaImage {
    let mut renderer = shadowed(context, source, settings()).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
    target.read_rgba8(context).unwrap()
}

fn submit_failed_frame(
    context: &GpuContext,
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    target: &OffscreenTarget,
) {
    let mut encoder = context.submission().begin(context.device()).unwrap();
    assert!(matches!(
        renderer.encode_with(
            context,
            &view(),
            crate::compositor::ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment(),
            },
            &mut encoder,
            scheduler,
        ),
        Err(ShadowError::Schedule(
            worldrunner_render_post::FrameError::UnsupportedEffect("injected")
        ))
    ));
    encoder.finish().submit().unwrap().index().unwrap();
}

fn batch_buffer(renderer: &ShadowedScene, key: crate::instances::BatchKey) -> wgpu::Buffer {
    renderer.gpu.instances.batches[&key]
        .buffer
        .as_deref()
        .unwrap()
        .clone()
}

fn instance_census(context: &GpuContext) -> u64 {
    context
        .submission()
        .census()
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::Instance)
}

fn assert_failed_growth(
    context: &GpuContext,
    renderer: &ShadowedScene,
    keys: [crate::instances::BatchKey; 2],
    buffers: &[wgpu::Buffer; 2],
    pending: &[std::ops::Range<u32>],
    census: u64,
) {
    let ground = &renderer.gpu.instances.batches[&keys[0]];
    let caster = &renderer.gpu.instances.batches[&keys[1]];
    assert_eq!(ground.buffer.as_deref().unwrap(), &buffers[0]);
    assert_eq!(caster.buffer.as_deref().unwrap(), &buffers[1]);
    assert!(ground.pending_ranges().is_empty());
    assert_eq!(caster.pending_ranges(), pending);
    assert_eq!(instance_census(context), census);
}
