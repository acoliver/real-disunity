use super::*;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use worldrunner_render_gpu::test_support::HeldPoller;

#[test]
fn pending_completion_keeps_reclaimed_texture_charged_until_settled() {
    let base = base_bytes();
    let mut room = Room::new(base + TEXTURE_BYTES + 8192);
    room.submit_for_viewer(&blitting_from(A, 4));

    let live = room.runtime.live_bytes();
    let serial = room.device.1.submitted_serial();
    let b_only = naming(&[B], 4);
    // Hold completion bookkeeping after native work is done, before anything polls again.
    let held = HeldPoller::start(room.runtime.device());
    let pending = catch_unwind(AssertUnwindSafe(|| {
        assert_pending_reclaim(&mut room, live, serial, &b_only);
    }));

    let releaser = held.release_after(std::time::Duration::ZERO);
    releaser.join().unwrap();
    held.join();
    if let Err(panic) = pending {
        resume_unwind(panic);
    }

    assert!(room.device.1.settled_through(serial));
    room.runtime.collect();
    assert_eq!(room.runtime.live_bytes(), live - TEXTURE_BYTES);

    let stored = room.adapt_for_viewer(&b_only).report;
    assert_eq!(over_budget(&stored), 0, "{:?}", stored.causes);
    assert_eq!(stored.reclaimed, Reclaimed::default());
    assert!(
        room.state
            .texture_handle(ids::stored_texture(B).unwrap())
            .is_some()
    );
    assert_eq!(room.runtime.live_bytes(), live);
}

fn assert_pending_reclaim(room: &mut Room, live: u64, serial: u64, b_only: &GraphicsSnapshot) {
    assert!(serial > 0);
    assert!(room.device.1.completed_serial() < serial);
    assert!(!room.device.1.settled_through(serial));

    let refused = room.adapt_for_viewer(b_only).report;
    assert_eq!(over_budget(&refused), 1, "{:?}", refused.causes);
    assert_eq!(
        (
            refused.reclaimed.textures,
            refused.reclaimed.meshes,
            refused.reclaimed.targets,
            refused.reclaimed.bytes,
        ),
        (1, 0, 0, TEXTURE_BYTES)
    );
    assert!(
        room.state
            .texture_handle(ids::stored_texture(A).unwrap())
            .is_none()
    );
    assert!(
        room.state
            .texture_handle(ids::stored_texture(B).unwrap())
            .is_none()
    );
    assert_eq!(room.runtime.live_bytes(), live);
    assert!(!room.device.1.settled_through(serial));
}

/// Longer than a collection that does not wait for the completion record takes to run.
const RELEASE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

#[test]
fn settle_frees_released_storage_whose_completion_record_another_thread_holds() {
    let mut room = Room::new(64 << 20);
    room.submit_for_viewer(&blitting_from(A, 4));
    let live = room.runtime.live_bytes();
    assert_eq!(
        room.state
            .release_source_texture(&mut room.runtime, ids::stored_texture(A).unwrap()),
        Some(TEXTURE_BYTES),
    );
    let Room {
        runtime,
        adapter,
        state: _state,
        device: (device, authority, arena),
        ..
    } = room;
    let serial = authority.submitted_serial();
    let kernels = tempfile::tempdir().unwrap();
    let compute = ComputeAdapter::new(PlayerKernels::new(kernels.path()));
    let mut host = OffscreenHost::new(runtime, arena, adapter, compute);

    let held = HeldPoller::start(&device);
    let releaser = held.release_after(RELEASE_DELAY);
    let settled = catch_unwind(AssertUnwindSafe(|| {
        assert!(!authority.settled_through(serial));
        host.settle();
        assert_eq!(host.live_bytes(), live - TEXTURE_BYTES);
    }));

    releaser.join().unwrap();
    held.join();
    if let Err(panic) = settled {
        resume_unwind(panic);
    }
}

#[test]
fn a_waiting_upload_retry_succeeds_when_another_thread_holds_the_completion_record() {
    let base = base_bytes();
    // Room for one stored texture and the first frame's storage, and not for a second texture.
    let mut room = Room::new(base + TEXTURE_BYTES + 8192);
    room.submit_for_viewer(&blitting_from(A, 4));
    let live = room.runtime.live_bytes();
    let serial = room.device.1.submitted_serial();
    let b_only = naming(&[B], 4);

    let held = HeldPoller::start(room.runtime.device());
    let releaser = held.release_after(RELEASE_DELAY);
    let uploaded = catch_unwind(AssertUnwindSafe(|| {
        assert!(!room.device.1.settled_through(serial));
        let next = room.adapt(&b_only);
        assert_eq!(over_budget(&next), 0, "{:?}", next.causes);
        assert_eq!(
            (
                next.reclaimed.textures,
                next.reclaimed.bytes,
                next.reclaimed.waits,
            ),
            (1, TEXTURE_BYTES, 1)
        );
        let stored = ids::stored_texture(B).unwrap();
        assert!(room.state.texture_handle(stored).is_some());
        assert_eq!(room.runtime.live_bytes(), live);
    }));

    releaser.join().unwrap();
    held.join();
    if let Err(panic) = uploaded {
        resume_unwind(panic);
    }
}

#[test]
fn viewer_offers_collect_only_newly_completed_storage() {
    let mut room = Room::new(64 << 20);
    for _ in 0..3 {
        room.adapter.collect_ready(&room.runtime);
    }
    let idle = room.adapter.collections();
    room.submit_for_viewer(&blitting_from(A, 4));
    let holding = room.runtime.live_bytes();
    assert_eq!(
        room.state
            .release_source_texture(&mut room.runtime, ids::stored_texture(A).unwrap()),
        Some(TEXTURE_BYTES),
    );
    room.runtime
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    assert_eq!(room.runtime.live_bytes(), holding);
    room.adapter.collect_ready(&room.runtime);
    assert_eq!(room.runtime.live_bytes(), holding - TEXTURE_BYTES);
    room.adapter.collect_ready(&room.runtime);
    assert_eq!((idle, room.adapter.collections()), (0, 1));
}

#[test]
fn viewer_pressure_collects_even_without_a_new_completion() {
    let base = base_bytes();
    let mut room = Room::new(base + TEXTURE_BYTES + 1024);
    room.adapt_for_viewer(&naming(&[A], 4));
    let before = room.adapter.collections();
    let next = room.adapt_for_viewer(&naming(&[B], 4)).report;
    assert_eq!(over_budget(&next), 0);
    assert_eq!(next.reclaimed.bytes, TEXTURE_BYTES);
    assert_eq!(room.runtime.live_bytes(), base + TEXTURE_BYTES);
    assert_eq!(room.adapter.collections() - before, 1);
}
