//! Buffer reuse, writes, and retirement through one host across updates.

use super::super::{MaterialId, OffscreenHost, PlayerKernels, World, world};
use super::{
    FIRST, HEIGHT, SECOND, color_bytes, compute_buffer, copy_object, dispatch, host, material_over,
    scaling, snapshot, stored, target, write_compute,
};
use crate::offscreen::Settling;
use worldrunner_world_simulation::graphics::GraphicsSnapshot;

fn material_snapshot(world: &mut World, material: MaterialId) -> GraphicsSnapshot {
    let mut snap = snapshot(world);
    snap.include_materials(world, [material]);
    snap
}

fn flush(host: &mut OffscreenHost, snapshot: &GraphicsSnapshot) {
    let outcome = host.flush(snapshot, &stored([])).unwrap();
    assert!(outcome.report.failures.is_empty());
}

fn game_bytes(host: &mut OffscreenHost) -> u64 {
    host.runtime_mut()
        .holdings()
        .iter()
        .filter(|holding| holding.label == "compute buffer")
        .map(|holding| holding.bytes)
        .sum()
}

#[test]
fn an_unchanged_game_buffer_keeps_its_handle_without_an_upload() {
    let mut host = host(PlayerKernels::new(std::path::Path::new(".")));
    let mut world = world();
    let (material, id) = material_over(&mut world, &[FIRST]);
    let snap = material_snapshot(&mut world, material);
    flush(&mut host, &snap);
    assert_eq!(host.game_buffer_uploads(), [1, 0]);
    let first = host.game_buffer(id).unwrap();
    flush(&mut host, &snap);
    assert_eq!(host.game_buffer_uploads(), [0, 0]);
    assert_eq!(host.game_buffer(id), Some(first));
}

#[test]
fn a_changed_game_buffer_of_the_same_size_is_written_once_in_place() {
    let mut host = host(PlayerKernels::new(std::path::Path::new(".")));
    let mut world = world();
    let (material, id) = material_over(&mut world, &[FIRST]);
    flush(&mut host, &material_snapshot(&mut world, material));
    let first = host.game_buffer(id).unwrap();
    world
        .set_compute_buffer_data(id, 0, &color_bytes(&[SECOND]))
        .unwrap();
    flush(&mut host, &material_snapshot(&mut world, material));
    assert_eq!(host.game_buffer_uploads(), [0, 1]);
    assert_eq!(host.game_buffer(id), Some(first));
}

#[test]
fn growth_replaces_the_handle_and_keeps_old_storage_until_its_copy_completes() {
    let mut host = host(PlayerKernels::new(std::path::Path::new(".")));
    let mut world = world();
    let (material, id) = material_over(&mut world, &[FIRST]);
    let mut snap = material_snapshot(&mut world, material);
    flush(&mut host, &snap);
    let first = host.game_buffer(id).unwrap();
    let initial = game_bytes(&mut host);
    assert_eq!(initial, 16, "the first allocation must survive its flush");

    let authority = host.authority().clone();
    let device = host.runtime_mut().device().clone();
    let mut encoder = authority.begin(&device).unwrap();
    let read = host.runtime_mut().read_buffer(&mut encoder, first).unwrap();
    let submitted = encoder.finish().submit().unwrap();
    let index = submitted.index().unwrap();
    assert!(authority.completed_serial() < submitted.serial());

    let grown = snap.compute_buffers.make_mut().get_mut(&id).unwrap();
    grown.contents.extend(color_bytes(&[SECOND]));
    grown.count *= 2;
    grown.generation += 1;
    // An offer does not settle the GPU, so the older submission is still outstanding.
    host.frame((&snap).into(), &stored([]), Settling::Poll, &[])
        .unwrap();
    assert_eq!(host.game_buffer_uploads(), [1, 0]);
    assert_ne!(host.game_buffer(id).unwrap(), first);
    assert!(authority.completed_serial() < submitted.serial());
    assert!(
        !host.runtime_mut().collect(),
        "old allocation cannot be reclaimed yet"
    );
    assert_eq!(game_bytes(&mut host), initial + 32, "old and new");
    assert_eq!(read.resolve(index).unwrap(), color_bytes(&[FIRST]));
    host.settle();
    assert_eq!(game_bytes(&mut host), 32, "only the grown buffer remains");
}

#[test]
fn a_destroyed_game_buffer_is_released_even_if_its_material_still_names_it() {
    let mut host = host(PlayerKernels::new(std::path::Path::new(".")));
    let mut world = world();
    let (material, id) = material_over(&mut world, &[FIRST]);
    flush(&mut host, &material_snapshot(&mut world, material));
    assert_eq!(game_bytes(&mut host), 16);
    world.destroy_compute_buffer(id).unwrap();
    flush(&mut host, &material_snapshot(&mut world, material));
    assert_eq!(host.game_buffer(id), None);
    assert_eq!(game_bytes(&mut host), 0);
}

#[test]
fn an_unused_game_buffer_survives_one_gap_but_is_eventually_released() {
    let mut host = host(PlayerKernels::new(std::path::Path::new(".")));
    let mut world = world();
    let (material, id) = material_over(&mut world, &[FIRST]);
    let mut snap = material_snapshot(&mut world, material);
    flush(&mut host, &snap);
    let first = host.game_buffer(id).unwrap();
    snap.materials.make_mut().clear();
    snap.compute_buffers.make_mut().clear();
    flush(&mut host, &snap);
    assert_eq!(host.game_buffer(id), Some(first));
    for _ in 0..3 {
        flush(&mut host, &snap);
    }
    assert_eq!(host.game_buffer(id), None);
    assert_eq!(game_bytes(&mut host), 0);
}

#[test]
fn a_later_flush_reads_back_only_what_its_dispatch_changed_from_the_snapshot() {
    use super::super::super::flush::{camera_render, expected};

    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = super::super::super::flush::host(directory.path());
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    let shader = scaling(&mut world);
    let buffer = compute_buffer(&mut world, 16);
    camera_render(&mut world, heights);
    dispatch(&mut world, shader, (heights, buffer), [2, 2, 1]);
    let first = host
        .flush(&snapshot(&mut world), &super::super::super::gpu::Quad)
        .unwrap();
    assert_eq!(first.writes[0].id, buffer);
    // The host did not apply the first flush's BufferWrite. The next dispatch only touches a
    // quarter of the buffer, so untouched words must start with the snapshot's zeros.
    dispatch(&mut world, shader, (heights, buffer), [1, 1, 1]);
    let snap = snapshot(&mut world);
    let run =
        |host: &mut OffscreenHost| host.flush(&snap, &super::super::super::gpu::Quad).unwrap();
    let actual = run(&mut host);
    let full = expected();
    let mut partial = [0.0_f32; 16];
    for i in [0, 1, 4, 5] {
        partial[i] = full[i];
    }
    let bytes: Vec<_> = partial.into_iter().flat_map(f32::to_le_bytes).collect();
    assert_eq!(actual.writes.len(), 1);
    assert_eq!(actual.writes[0].id, buffer);
    assert_eq!(actual.writes[0].bytes, bytes);
    actual.apply(&mut world).unwrap();
    dispatch(&mut world, shader, (heights, buffer), [1, 1, 1]);
    let repeat = host
        .flush(&snapshot(&mut world), &super::super::super::gpu::Quad)
        .unwrap();
    assert!(repeat.writes.is_empty());
    assert!(repeat.report.traces[0].read_back);
}
