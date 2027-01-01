//! Replaced textures and meshes stay counted until the GPU has finished with them.
use super::*;
use crate::retained::resource_edits::tests::{mesh, texture};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::time::Duration;
use worldrunner_render_gpu::test_support::HeldPoller;
use worldrunner_render_scene::draw::DrawError;

const LARGE: u64 = 1024 * 1024 * 4;
const SMALL: u64 = 4;
const MARGIN: u64 = 1024 * 1024;
/// Longer than an append that does not wait for the completion record takes to be refused.
pub(super) const RELEASE_DELAY: Duration = Duration::from_millis(500);

fn capped_fixture(headroom: u64) -> Budgeted {
    Budgeted::new(headroom)
}

impl Budgeted {
    /// Runs the renderer's per-frame publication once, with nothing queued.
    fn publish_frame(&mut self) {
        self.host.stage_render();
        self.streaming
            .publish(
                &self.context,
                &mut self.resident,
                &mut self.presentation,
                &mut self.host.render,
                None,
            )
            .unwrap();
        self.host.apply_render_effects();
    }

    /// Bytes the census holds or has reserved.
    pub(super) fn held(&self) -> u64 {
        let census = self.context.submission().census();
        census.capacity().unwrap() - census.free().unwrap()
    }

    pub(super) fn set_capacity(&self, bytes: u64) {
        self.context.submission().census().set_capacity(bytes);
    }

    /// Submits work and holds its completion record, although the GPU is done with it.
    pub(super) fn hold_submitted_work(&self) -> HeldPoller {
        let authority = self.context.submission();
        let recording = authority.begin(self.context.device()).unwrap();
        recording.finish().submit().unwrap().index().unwrap();
        authority.wait_submitted().unwrap();
        HeldPoller::start(self.context.device())
    }

    fn assert_work_in_flight(&self) {
        let authority = self.context.submission();
        assert!(authority.completed_serial() < authority.submitted_serial());
    }
}

/// Runs `body` while `held` keeps the completion record, which arrives `delay` after `body`
/// starts, or after it ends when there is no delay.
pub(super) fn while_held(held: HeldPoller, delay: Option<Duration>, body: impl FnOnce()) {
    let early = delay.map(|delay| held.release_after(delay));
    let result = catch_unwind(AssertUnwindSafe(body));
    early
        .unwrap_or_else(|| held.release_after(Duration::ZERO))
        .join()
        .unwrap();
    held.join();
    if let Err(panic) = result {
        resume_unwind(panic);
    }
}

fn with_large_texture() -> (Budgeted, TextureHandle) {
    let mut fixture = capped_fixture(256 * 1024 * 1024);
    let (image, _) = next_handles(&fixture);
    fixture
        .apply(RetainedUpdate::AppendResources(large_append(image.raw())))
        .unwrap();
    fixture.retire();
    (fixture, image)
}

fn shrink(handle: TextureHandle) -> RetainedUpdate {
    RetainedUpdate::ReplaceTexture {
        handle,
        texture: texture(120),
    }
}

/// Replaces a resource with one of `fresh` bytes while submitted work may still read the old one.
fn assert_counted_until_complete(fixture: &mut Budgeted, update: RetainedUpdate, fresh: u64) {
    let before = fixture.scene_storage();
    let held = fixture.hold_submitted_work();
    while_held(held, None, || {
        fixture.apply(update).unwrap();
        fixture.publish_frame();
        fixture.assert_work_in_flight();
        assert_eq!(
            fixture.scene_storage(),
            before + fresh,
            "old and new storage while the work is in flight"
        );
    });
    fixture.publish_frame();
    assert_eq!(
        fixture.scene_storage(),
        fixture.resident(),
        "only the new storage once the work completed"
    );
}

/// The handles the next appended texture and mesh get.
pub(super) fn next_handles(fixture: &Budgeted) -> (TextureHandle, MeshHandle) {
    let scene = fixture.host.scene();
    let raw = |len: usize| u32::try_from(len).unwrap();
    (
        TextureHandle::from_raw(raw(scene.resources().textures().len())),
        MeshHandle::from_raw(raw(scene.geometry().meshes().len())),
    )
}

#[test]
fn replaced_texture_and_mesh_release_their_reservations_on_retire() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped_fixture(256 * 1024 * 1024);
    let (image, shape) = next_handles(&fixture);
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![large_texture()],
            materials: vec![material_on(image.raw())],
            meshes: vec![mesh(500)],
        }))
        .unwrap();
    let large = fixture.resident();
    assert_eq!(fixture.scene_storage(), large, "after the append");

    let held = fixture.hold_submitted_work();
    while_held(held, None, || {
        fixture
            .apply(RetainedUpdate::ReplaceTexture {
                handle: image,
                texture: texture(120),
            })
            .unwrap();
        assert!(
            fixture.scene_storage() > large,
            "the replaced texture stays reserved until the queue is done with it"
        );
        fixture
            .apply(RetainedUpdate::ReplaceMesh {
                handle: shape,
                mesh: mesh(300),
            })
            .unwrap();
        fixture.assert_work_in_flight();
        let small = fixture.resident();
        assert!(small < large);
    });
    let small = fixture.resident();
    fixture.retire();
    assert_eq!(
        fixture.scene_storage(),
        small,
        "after the replaced storage retires"
    );
}

#[test]
fn repeated_replacements_do_not_grow_the_reserved_total() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped_fixture(256 * 1024 * 1024);
    let (image, shape) = next_handles(&fixture);
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![texture(200)],
            materials: vec![material_on(image.raw())],
            meshes: vec![mesh(500)],
        }))
        .unwrap();
    let start = fixture.scene_storage();
    for round in 0..4 {
        for (contents, half) in [(large_texture(), 300), (texture(200), 500)] {
            fixture
                .apply(RetainedUpdate::ReplaceTexture {
                    handle: image,
                    texture: contents,
                })
                .unwrap();
            fixture
                .apply(RetainedUpdate::ReplaceMesh {
                    handle: shape,
                    mesh: mesh(half),
                })
                .unwrap();
            fixture.retire();
            assert_eq!(fixture.scene_storage(), fixture.resident(), "round {round}");
        }
        assert_eq!(fixture.scene_storage(), start, "round {round}");
    }
}

/// Appends two squares, which share buffers, and returns the first handle and the bytes of one.
pub(super) fn append_two_squares(fixture: &mut Budgeted) -> (MeshHandle, u64) {
    let (_, first) = next_handles(fixture);
    let before = fixture.resident();
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: Vec::new(),
            materials: Vec::new(),
            meshes: vec![mesh(500), mesh(250)],
        }))
        .unwrap();
    (first, (fixture.resident() - before) / 2)
}

/// The device frees the shared buffers of an append when the last of its meshes goes.
#[test]
fn a_replaced_mesh_stays_reserved_while_another_mesh_shares_its_buffers() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped_fixture(256 * 1024 * 1024);
    let (first, square) = append_two_squares(&mut fixture);
    let appended = fixture.scene_storage();
    fixture
        .apply(RetainedUpdate::ReplaceMesh {
            handle: first,
            mesh: mesh(300),
        })
        .unwrap();
    fixture.retire();
    assert_eq!(
        fixture.scene_storage(),
        appended + square,
        "the second mesh still reads the shared buffers"
    );
}

#[test]
fn replacing_every_mesh_of_an_append_releases_its_buffers() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped_fixture(256 * 1024 * 1024);
    let (first, _) = append_two_squares(&mut fixture);
    let appended = fixture.scene_storage();
    for round in 0..3 {
        for raw in [first.raw(), first.raw() + 1] {
            fixture
                .apply(RetainedUpdate::ReplaceMesh {
                    handle: MeshHandle::from_raw(raw),
                    mesh: mesh(300),
                })
                .unwrap();
        }
        fixture.retire();
        assert_eq!(fixture.scene_storage(), appended, "round {round}");
    }
}

#[test]
fn a_texture_replaced_in_flight_stays_counted_until_the_work_completes() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut fixture, image) = with_large_texture();
    assert_counted_until_complete(&mut fixture, shrink(image), SMALL);
}

#[test]
fn a_mesh_replaced_in_flight_stays_counted_until_the_work_completes() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut fixture = capped_fixture(256 * 1024 * 1024);
    let (_, shape) = next_handles(&fixture);
    let before = fixture.resident();
    fixture
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: Vec::new(),
            materials: Vec::new(),
            meshes: vec![mesh(500)],
        }))
        .unwrap();
    fixture.retire();
    let square = fixture.resident() - before;
    let update = RetainedUpdate::ReplaceMesh {
        handle: shape,
        mesh: mesh(300),
    };
    assert_counted_until_complete(&mut fixture, update, square);
}

#[test]
fn an_append_uses_the_room_of_a_replaced_texture_whose_work_finished() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut fixture, image) = with_large_texture();
    fixture.set_capacity(fixture.held() + MARGIN);
    fixture.apply(shrink(image)).unwrap();
    fixture.context.submission().wait_submitted().unwrap();
    fixture
        .context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let (next, _) = next_handles(&fixture);
    fixture
        .apply(RetainedUpdate::AppendResources(large_append(next.raw())))
        .unwrap();
    assert_eq!(fixture.scene_storage(), fixture.resident());
}

#[test]
fn an_append_waits_for_replaced_storage_that_is_still_in_flight() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut fixture, image) = with_large_texture();
    fixture.set_capacity(fixture.held() + MARGIN);
    let held = fixture.hold_submitted_work();
    while_held(held, Some(RELEASE_DELAY), || {
        fixture.apply(shrink(image)).unwrap();
        fixture.assert_work_in_flight();
        assert!(fixture.scene_storage() > fixture.resident());
        assert!(fixture.reserved() > fixture.resident());
        let (next, _) = next_handles(&fixture);
        fixture
            .apply(RetainedUpdate::AppendResources(large_append(next.raw())))
            .unwrap();
        assert_eq!(fixture.scene_storage(), fixture.resident());
        assert_eq!(fixture.reserved(), fixture.resident());
    });
}

#[test]
fn an_append_that_never_fits_is_refused_after_the_wait() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut fixture, image) = with_large_texture();
    let full = fixture.held();
    let held = fixture.hold_submitted_work();
    while_held(held, Some(RELEASE_DELAY), || {
        fixture.apply(shrink(image)).unwrap();
        fixture.assert_work_in_flight();
        assert!(fixture.scene_storage() > fixture.resident());
        // Retirement frees the old texture, but the remaining margin cannot fit this append.
        let capacity = full - MARGIN;
        fixture.set_capacity(capacity);
        let retiring = fixture.scene_storage() - fixture.resident();
        // `shrink` leaves one RGBA8 texel.
        let replacement_bytes = 4;
        let post_retirement_held = full - retiring + replacement_bytes;
        let expected_free = capacity - post_retirement_held;
        let append_bytes = LARGE + MATERIAL_UNIFORM_BYTES as u64;
        let before = fixture.resident.scene_mut().statistics();
        let base = fixture.resident.scene_mut().resource_base();
        let (next, _) = next_handles(&fixture);
        let error = fixture
            .apply(RetainedUpdate::AppendResources(large_append(next.raw())))
            .unwrap_err();
        let crate::ViewerError::Draw(DrawError::Memory(refusal)) = error else {
            panic!("the append failed for another reason: {error}");
        };
        assert_eq!(
            (refusal.free, refusal.bytes),
            (expected_free, append_bytes),
            "post-retirement capacity and appended texture storage: {refusal}"
        );
        assert!(refusal.bytes > refusal.free, "{refusal}");
        assert_eq!(fixture.resident.scene_mut().statistics(), before);
        assert_eq!(fixture.resident.scene_mut().resource_base(), base);
        assert_eq!(
            fixture.scene_storage(),
            fixture.resident(),
            "the refused append waited for the replaced storage and counts nothing"
        );
        assert!(fixture.host.preparations_for_test()[0].edit.is_some());
        assert_eq!(fixture.reserved(), fixture.resident());
    });
}
