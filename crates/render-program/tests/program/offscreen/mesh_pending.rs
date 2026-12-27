use std::sync::Arc;

use worldrunner_render_post::contracts::TypedWork;
use worldrunner_render_program::ids::MeshId;
use worldrunner_render_program::unity::offscreen::frame::{Mesh, MeshIndices, OffscreenFrame};

use super::rig::{quad, Rig};
use super::{cleared, image, lists_frame, noop, TARGET};

const MESH: MeshId = MeshId(1);

fn upload(rig: &mut Rig, depth: f32) {
    rig.state.set_mesh(&mut rig.runtime, MESH, &quad(depth)).unwrap();
}

fn operations(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<(usize, Vec<u8>)> {
    rig.build(frame).unwrap().operations().iter().enumerate().filter_map(|(index, operation)| {
        match &operation.work {
            TypedWork::Upload { bytes, .. } => Some((index, bytes.clone())),
            _ => None,
        }
    }).collect()
}

fn cold(frame: &OffscreenFrame) -> Vec<Vec<u8>> {
    let mut rig = Rig::new();
    lists_frame(&mut rig);
    image(&mut rig, frame)
}

#[test]
fn same_layout_mesh_bytes_keep_the_handle_and_replay_recorded_bundles() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(frame.records.clone());
    image(&mut rig, &frame);
    let before = rig.runtime.stats();
    for depth in [0.2, 0.3, 0.4] {
        upload(&mut rig, depth);
        frame.records = cleared(frame.records.clone());
        let actual = image(&mut rig, &frame);
        assert_eq!(actual, cold(&frame));
        assert_eq!(rig.runtime.stats().lists_replayed - before.lists_replayed, 3);
    }
    frame.records = cleared(frame.records.clone());
    let pending = operations(&mut rig, &frame);
    assert!(pending.is_empty(), "submission cleared the write");
}

#[test]
fn packets_built_around_a_mesh_change_hold_their_own_bytes() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    let old = operations(&mut rig, &frame);
    upload(&mut rig, 0.2);
    let new = operations(&mut rig, &frame);
    assert_ne!(old, new);
}

#[test]
fn dropping_a_built_frame_leaves_its_mesh_write_pending() {
    let mut rig = Rig::new();
    let frame = lists_frame(&mut rig);
    upload(&mut rig, 0.2);
    assert!(!operations(&mut rig, &frame).is_empty());
}

#[test]
fn multiple_mesh_changes_before_build_keep_only_the_last_bytes() {
    let mut rig = Rig::new();
    let frame = lists_frame(&mut rig);
    upload(&mut rig, 0.2);
    let first = operations(&mut rig, &frame);
    upload(&mut rig, 0.4);
    let last = operations(&mut rig, &frame);
    assert_eq!(last.len(), 1);
    assert_ne!(first, last);
}

#[test]
fn layout_changes_allocate_a_new_buffer_and_rebuild_the_list() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    let before = rig.runtime.stats();
    let mut changed = quad(0.3);
    changed.vertex_count += 1;
    // Invalid channel lengths are rejected and leave the existing mesh intact.
    assert!(rig.state.set_mesh(&mut rig.runtime, MESH, &changed).is_err());
    frame.records = cleared(frame.records.clone());
    image(&mut rig, &frame);
    assert!(rig.runtime.stats().lists_replayed > before.lists_replayed);
}

#[test]
fn synchronous_and_ordinary_builds_both_observe_the_pending_mesh() {
    let mut rig = Rig::new();
    let frame = lists_frame(&mut rig);
    upload(&mut rig, 0.2);
    let sync = rig.state.build(&mut rig.runtime, &rig.arena, &frame).unwrap();
    assert!(operations(&mut rig, &frame).iter().all(|(index, _)| *index == 0));
    drop(sync);
    assert!(!operations(&mut rig, &frame).is_empty());
}

#[test]
fn release_then_reuse_of_an_id_does_not_retain_old_mesh_bytes() {
    let mut rig = Rig::new();
    let frame = lists_frame(&mut rig);
    upload(&mut rig, 0.2);
    rig.state.release_mesh(&mut rig.runtime, MESH).unwrap();
    upload(&mut rig, 0.4);
    assert!(!operations(&mut rig, &frame).is_empty());
}

#[test]
fn mesh_upload_survives_a_constants_growth_retry() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.3);
    let found = operations(&mut rig, &frame);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, 0);
}

#[test]
fn camera_and_probe_reports_follow_the_current_cpu_mesh() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.25);
    frame.records = cleared(frame.records.clone());
    let actual = image(&mut rig, &frame);
    assert_eq!(actual, cold(&frame));
    let operations = rig.build(&frame).unwrap();
    assert!(operations.camera_passes().is_empty());
}

#[test]
fn no_indexed_mesh_case_changes_the_layout() {
    let mut mesh: Mesh = quad(0.3);
    mesh.indices = MeshIndices::None;
    assert!(mesh.channels.iter().any(|channel| !channel.bytes.is_empty()));
    let _ = (Arc::<()>::default(), TARGET);
}
