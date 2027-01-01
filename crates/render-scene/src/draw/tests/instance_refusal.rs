//! A census that refuses an instance buffer fails the frame or upload with a typed error, and one
//! that refuses a gather buffer leaves the view drawing by range. Neither panics, neither changes
//! what is resident, and the same work succeeds once there is room.
use super::compaction::{Rig, placement, pose_at, unlit};
use super::skinning_gather::{self, SKINNED, pose_of, skinned};
use super::*;
use crate::geometry::INSTANCE_BYTES;
use crate::skinning::SKIN_INSTANCE_BYTES;
use worldrunner_render_gpu::census::{MemoryCensus, MemoryRefusal, ResourceClass};
use worldrunner_render_gpu::submission::PrepareError;
use worldrunner_render_post::FrameError;

fn held(census: &MemoryCensus) -> u64 {
    u64::try_from(census.snapshot().total()).unwrap()
}

fn instance_bytes(census: &MemoryCensus) -> u64 {
    census.snapshot().get(ResourceClass::Instance)
}

fn owns(census: &MemoryCensus, owner: &str) -> bool {
    census
        .snapshot()
        .owners()
        .iter()
        .any(|(name, _)| name == owner)
}

/// Waits for every submitted frame, so the next one reuses their staging and the free room a test
/// measures is not spent on a new chunk.
fn settle(context: &GpuContext) {
    let encoder = context.submission().begin(context.device()).unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
}

/// Lets the census admit everything the device can hold again.
fn restore_room(census: &MemoryCensus) {
    census.set_capacity(0);
}

fn refused_frame(rig: &mut Rig, frame: &FrameUniform) -> MemoryRefusal {
    let error = match rig.try_prepare(frame) {
        Ok(_) => panic!("frame preparation admitted a candidate despite the capacity limit"),
        Err(PrepareError::Preparation(error)) => error,
        Err(other) => panic!("unexpected frame acquisition error: {other:?}"),
    };
    match error.downcast_ref::<FrameError>() {
        Some(FrameError::Memory(refusal)) => refusal.clone(),
        other => panic!("expected a memory refusal, got {other:?}: {error}"),
    }
}

/// The sizes of every batch's instance buffer, in key order.
fn batch_sizes(gpu: &SceneGpu) -> Vec<u64> {
    gpu.instances
        .batches
        .values()
        .map(|batch| batch.buffer.as_deref().expect("flushed batch").size())
        .collect()
}

/// Doubles the batch of the even cards (`parity` 0) or of the odd ones (1), with a copy above each
/// card where the camera sees it.
fn double_batch(rig: &mut Rig, parity: i64) {
    for index in (0..8).filter(|index| index % 2 == parity) {
        let card = placement(index);
        let mut raised = *card.transform();
        raised.position_millimeters[2] += 1_500;
        rig.gpu
            .add_instance(card.with_transform(raised), true)
            .unwrap();
    }
}

#[test]
fn a_frame_whose_batch_cannot_grow_is_refused_and_draws_once_there_is_room() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let frame = unlit(pose_at(0));
    let mut rig = Rig::new(false);
    let before = rig.render(&frame);
    let census = rig.context.submission().census().clone();
    let (sizes, instances) = (batch_sizes(&rig.gpu), instance_bytes(&census));
    double_batch(&mut rig, 0);
    let grown = sizes[0] * 2;
    settle(&rig.context);
    census.set_capacity(held(&census) + grown - 1);
    for _ in 0..2 {
        let refusal = refused_frame(&mut rig, &frame);
        assert_eq!(refusal.owner, "retained instances");
        assert_eq!(refusal.bytes, grown);
        assert_eq!(batch_sizes(&rig.gpu), sizes);
        assert_eq!(instance_bytes(&census), instances);
    }
    restore_room(&census);
    let drawn = rig.render(&frame);
    assert_ne!(drawn.pixels, before.pixels);
    let mut reference = Rig::new(false);
    double_batch(&mut reference, 0);
    assert_eq!(drawn.pixels, reference.render(&frame).pixels);
}

fn double_both(rig: &mut Rig) {
    for parity in [0, 1] {
        double_batch(rig, parity);
    }
}

fn buffers(gpu: &SceneGpu) -> Vec<wgpu::Buffer> {
    gpu.instances
        .batches
        .values()
        .map(|batch| batch.buffer.as_deref().unwrap().clone())
        .collect()
}

fn assert_retry_pixels(rig: &mut Rig, frame: &FrameUniform, before: &[u8]) {
    let drawn = rig.render(frame);
    restore_room(rig.context.submission().census());
    assert_ne!(drawn.pixels.as_slice(), before);
    for batch in rig.gpu.instances.batches.values() {
        assert!(batch.pending_ranges().is_empty());
    }
    let mut reference = Rig::new(false);
    double_both(&mut reference);
    assert_eq!(drawn.pixels, reference.render(frame).pixels);
}

#[test]
fn a_later_batch_refusal_keeps_both_buffers_and_pending_edits_for_retry() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let frame = unlit(pose_at(0));
    let mut rig = Rig::new(false);
    let before = rig.render(&frame);
    let census = rig.context.submission().census().clone();
    let old = buffers(&rig.gpu);
    assert_eq!(old.len(), 2);
    assert_eq!(old[0].size(), old[1].size());
    double_both(&mut rig);
    settle(&rig.context);
    let live = census.snapshot();
    let grown = old[0].size() * 2;
    census.set_capacity(held(&census) + grown);
    let refusal = refused_frame(&mut rig, &frame);
    assert_eq!(refusal.owner, "retained instances");
    assert_eq!(refusal.bytes, grown);
    assert!(refusal.cause.is_none());
    assert_eq!(buffers(&rig.gpu), old);
    assert_eq!(refusal.free, 0);
    assert_eq!(census.snapshot(), live);
    assert_eq!(census.free(), Some(grown));
    for batch in rig.gpu.instances.batches.values() {
        assert_eq!(batch.pending_ranges(), vec![4..8]);
    }
    restore_room(&census);
    assert_retry_pixels(&mut rig, &frame, &before.pixels);
}

#[test]
fn borrowed_growth_needs_both_replacements_beside_the_live_buffers() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let frame = unlit(pose_at(0));
    let mut rig = Rig::new(false);
    let before = rig.render(&frame);
    let census = rig.context.submission().census().clone();
    let old = buffers(&rig.gpu);
    double_both(&mut rig);
    settle(&rig.context);
    let live = census.snapshot();
    let grown = old[0].size() * 2;
    assert_eq!(old.len(), 2);
    assert_eq!(old[0].size(), 512);
    assert_eq!(old[1].size(), 512);
    assert_eq!(grown, 1_024);
    let peak = held(&census) + 2 * grown;
    census.set_capacity(peak - 1);
    assert_eq!(census.free(), Some(2_047));
    let refusal = refused_frame(&mut rig, &frame);
    assert_eq!(refusal.owner, "retained instances");
    assert_eq!(refusal.bytes, grown);
    assert_eq!(refusal.free, grown - 1);
    assert_eq!(buffers(&rig.gpu), old);
    assert_eq!(census.snapshot(), live);
    assert_eq!(census.free(), Some(2 * grown - 1));
    census.set_capacity(peak);
    assert_retry_pixels(&mut rig, &frame, &before.pixels);
    assert_eq!(batch_sizes(&rig.gpu), [grown, grown]);
}

#[test]
fn direct_flush_keeps_partial_progress_on_submit_and_retries_the_refused_batch() {
    assert_direct_flush_partial_progress(true);
}

#[test]
fn direct_flush_cancel_keeps_edits_and_retries_partial_progress() {
    assert_direct_flush_partial_progress(false);
}

fn assert_direct_flush_partial_progress(submit: bool) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let frame = unlit(pose_at(0));
    let mut rig = Rig::new(false);
    let before = rig.render(&frame);
    let census = rig.context.submission().census().clone();
    let old = buffers(&rig.gpu);
    double_both(&mut rig);
    settle(&rig.context);
    let grown = old[0].size() * 2;
    census.set_capacity(held(&census) + grown);
    let device = rig.context.device();
    let mut encoder = rig.context.submission().begin(device).unwrap();
    let error = rig
        .gpu
        .flush_instances_encoded(device, &mut encoder)
        .unwrap_err();
    assert!(matches!(error, FrameError::Memory(refusal)
        if refusal.owner == "retained instances" && refusal.bytes == grown));
    let prepared = encoder.finish();
    let current = buffers(&rig.gpu);
    assert_ne!(current[0], old[0]);
    assert_eq!(current[0].size(), grown);
    assert_eq!(current[1], old[1]);
    if submit {
        prepared.submit().unwrap().index().unwrap();
    } else {
        prepared.cancel();
    }
    restore_room(&census);
    let batches: Vec<_> = rig.gpu.instances.batches.values().collect();
    if submit {
        assert!(batches[0].pending_ranges().is_empty());
        let len = batches[0].bytes.len() as u64;
        assert_eq!(
            super::buffer_bytes(&rig.context, &current[0], len),
            batches[0].bytes
        );
    } else {
        assert_eq!(batches[0].pending_ranges(), vec![4..8]);
    }
    assert_eq!(batches[1].pending_ranges(), vec![4..8]);
    assert_retry_pixels(&mut rig, &frame, &before.pixels);
}

#[test]
fn a_flush_refused_any_buffer_of_a_batch_keeps_all_of_its_old_ones() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let scene = skinning_gather::scene();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    gpu.track_previous_transforms(true);
    gpu.flush_instances(context.device(), context.submission())
        .unwrap();
    for index in 0..SKINNED {
        gpu.add_instance(skinned(index, pose_of(index + 1)), true)
            .unwrap();
    }
    let census = context.submission().census().clone();
    let (sizes, instances) = (batch_sizes(&gpu), instance_bytes(&census));
    let batch = gpu
        .instances
        .batches
        .values()
        .find(|batch| batch.skin.is_some())
        .expect("a skinned batch");
    let current = batch.buffer.as_deref().unwrap().size() * 2;
    let skin = current / INSTANCE_BYTES as u64 * SKIN_INSTANCE_BYTES as u64;
    settle(&context);
    for (owner, needed) in [
        ("retained instances", current),
        ("retained previous instances", current * 2),
        ("retained skin instances", current * 2 + skin),
    ] {
        census.set_capacity(held(&census) + needed - 1);
        match gpu.flush_instances(context.device(), context.submission()) {
            Err(DrawError::Memory(refusal)) => assert_eq!(refusal.owner, owner),
            other => panic!("{owner}: expected a memory refusal, got {other:?}"),
        }
        assert_eq!(batch_sizes(&gpu), sizes, "{owner}");
        assert_eq!(instance_bytes(&census), instances, "{owner}");
    }
    restore_room(&census);
    let writes = gpu
        .flush_instances(context.device(), context.submission())
        .unwrap();
    assert!(!writes.is_empty(), "the refused edits were lost");
    assert!(instance_bytes(&census) > instances);
}

#[test]
fn an_upload_whose_instances_do_not_fit_returns_a_memory_error() {
    let _session = crate::test_support::SceneTestSession::acquire();
    // The instance buffer must be larger than the staging the earlier uploads leave behind.
    let scene = scene(SceneAlphaMode::Opaque, false, 8_192);
    let upload = |context: &GpuContext| {
        let pipelines =
            ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1))
                .unwrap();
        upload_scene(context.device(), context.submission(), &scene, &pipelines)
    };
    let roomy = context();
    let uploaded = upload(&roomy).unwrap();
    let snapshot = roomy.submission().census().snapshot();
    let without_staging =
        u64::try_from(snapshot.total()).unwrap() - snapshot.get(ResourceClass::Staging);
    drop(uploaded);

    let tight = context();
    let census = tight.submission().census().clone();
    census.set_capacity(without_staging - 1);
    match upload(&tight) {
        Err(DrawError::Memory(refusal)) => assert_eq!(refusal.owner, "retained instances"),
        Err(other) => panic!("expected a memory refusal, got {other:?}"),
        Ok(_) => panic!("an upload over the free room was admitted"),
    }
    assert_eq!(instance_bytes(&census), 0);
    restore_room(&census);
    upload(&tight).unwrap();
}

/// Renders a frame with room, lets `discard` drop the buffer named `refused`, and leaves no free
/// byte to make it again. The view must draw the same picture by range, stage no gather and keep
/// the buffers in `kept`, then gather again once there is room.
fn assert_draws_by_range_without(refused: &str, kept: [&str; 2], discard: fn(&mut SceneGpu)) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let frame = unlit(pose_at(0));
    let mut rig = Rig::new(false);
    let reference = rig.render(&frame);
    let census = rig.context.submission().census().clone();
    assert!(owns(&census, refused));
    settle(&rig.context);
    discard(&mut rig.gpu);
    assert!(!owns(&census, refused));
    census.set_capacity(held(&census));
    let mirror = rig.gpu.committed_mirror();
    let (draws, staged) = (rig.compacted_draws(), rig.staged());
    let ranged = rig.render(&frame);
    assert_eq!(ranged.pixels, reference.pixels);
    assert_eq!((rig.compacted_draws(), rig.staged()), (draws, staged));
    assert!(!owns(&census, refused));
    for owner in kept {
        assert!(owns(&census, owner), "{owner} was dropped");
    }
    assert_eq!(rig.gpu.committed_mirror(), mirror);
    restore_room(&census);
    assert_eq!(rig.render(&frame).pixels, reference.pixels);
    assert!(rig.compacted_draws() > draws && rig.staged() > staged);
    assert!(owns(&census, refused));
}

#[test]
fn a_view_without_room_for_its_gathered_instances_draws_by_range() {
    assert_draws_by_range_without("view instances", ["gather mirror", "gather runs"], |gpu| {
        gpu.discard_view_buffers(0);
    });
}

#[test]
fn a_view_without_room_for_the_gather_mirror_draws_by_range() {
    assert_draws_by_range_without("gather mirror", ["view instances", "gather runs"], |gpu| {
        gpu.discard_gather_mirror(0);
    });
}

#[test]
fn a_view_without_room_for_its_run_list_draws_by_range() {
    assert_draws_by_range_without("gather runs", ["view instances", "gather mirror"], |gpu| {
        gpu.discard_run_list(0);
    });
}
