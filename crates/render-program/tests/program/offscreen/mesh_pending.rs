use worldrunner_render_post::contracts::TypedWork;
use worldrunner_render_program::ids::MeshId;
use worldrunner_render_program::unity::offscreen::frame::{
    Mesh, MeshIndices, OffscreenFrame, SubMesh,
};

use super::rig::{Rig, quad};
use super::{cleared, image, lists_frame};

const MESH: MeshId = MeshId(1);

fn upload(rig: &mut Rig, depth: f32) {
    rig.state
        .set_mesh(&mut rig.runtime, MESH, &quad(depth))
        .unwrap();
}

fn mesh_uploads(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<(usize, Vec<u8>)> {
    rig.build(frame)
        .unwrap()
        .operations()
        .iter()
        .enumerate()
        .filter_map(|(index, op)| match &op.work {
            TypedWork::Upload { destination, bytes }
                if op.id.stage.name == "offscreen mesh upload" =>
            {
                assert_eq!(destination.version(), 0);
                Some((index, bytes.clone()))
            }
            _ => None,
        })
        .collect()
}

fn expected_bytes(mesh: &Mesh) -> Vec<u8> {
    let mut bytes = Vec::new();
    for channel in &mesh.channels {
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes.extend_from_slice(&channel.bytes);
    }
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    match &mesh.indices {
        MeshIndices::None => {}
        MeshIndices::U16(indices) => {
            bytes.extend(indices.iter().flat_map(|value| value.to_le_bytes()));
        }
        MeshIndices::U32(indices) => {
            bytes.extend(indices.iter().flat_map(|value| value.to_le_bytes()));
        }
    }
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

fn cold(frame: &OffscreenFrame, depth: f32) -> Vec<Vec<u8>> {
    let mut rig = Rig::new();
    lists_frame(&mut rig);
    upload(&mut rig, depth);
    image(&mut rig, frame)
}

#[test]
fn same_layout_content_changes_replay_lists_and_match_cold_pixels() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(frame.records.clone());
    image(&mut rig, &frame);
    for depth in [0.2, 0.3, 0.4] {
        let before = rig.runtime.stats();
        upload(&mut rig, depth);
        frame.records = cleared(frame.records.clone());
        let writes = mesh_uploads(&mut rig, &frame);
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, 0);
        assert_eq!(writes[0].1, expected_bytes(&quad(depth)));
        assert_eq!(image(&mut rig, &frame), cold(&frame, depth));
        assert_eq!(
            rig.runtime.stats().lists_replayed - before.lists_replayed,
            3
        );
    }
    frame.records = cleared(frame.records.clone());
    assert!(
        mesh_uploads(&mut rig, &frame).is_empty(),
        "submission clears pending writes"
    );
}

#[test]
fn earlier_and_later_packets_keep_their_mesh_content() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    let old = image(&mut rig, &frame);
    upload(&mut rig, 0.2);
    frame.records = cleared(frame.records.clone());
    let new = image(&mut rig, &frame);
    assert_ne!(old, new);
    assert_eq!(new, cold(&frame, 0.2));
}

#[test]
fn dropped_build_keeps_the_write_for_the_next_submission() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.2);
    drop(rig.build(&frame).unwrap());
    frame.records = cleared(frame.records.clone());
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.2));
}

#[test]
fn two_changes_before_build_upload_the_last_content() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.2);
    upload(&mut rig, 0.4);
    let writes = mesh_uploads(&mut rig, &frame);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, 0);
}

#[test]
fn incompatible_layout_changes_rebuild_the_list() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    let before = rig.runtime.stats();
    let mut changed: Mesh = quad(0.3);
    changed.indices = MeshIndices::U32(vec![0, 1, 2, 0, 2, 3]);
    rig.state
        .set_mesh(&mut rig.runtime, MESH, &changed)
        .unwrap();
    frame.records = cleared(frame.records.clone());
    image(&mut rig, &frame);
    assert_eq!(rig.runtime.stats().lists_built - before.lists_built, 3);
}

#[test]
fn synchronous_segment_observes_changed_mesh() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.2);
    let sync = rig
        .state
        .build(&mut rig.runtime, &rig.arena, &frame)
        .unwrap();
    assert!(!sync.operations().is_empty());
    drop(sync);
    frame.records = cleared(frame.records.clone());
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.2));
}

#[test]
fn release_and_same_id_reuse_discard_the_old_write() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.2);
    rig.state.release_mesh(&mut rig.runtime, MESH).unwrap();
    upload(&mut rig, 0.4);
    frame.records = cleared(frame.records.clone());
    let writes = mesh_uploads(&mut rig, &frame);
    assert!(writes.is_empty());
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.4));
}

#[test]
fn mesh_write_is_included_when_constants_growth_retries_the_build() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.3);
    frame.records = cleared(frame.records.clone());
    let found = mesh_uploads(&mut rig, &frame);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, 0);
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.3));
}

#[test]
fn camera_and_probe_results_match_cold_mesh_content() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.25);
    frame.records = cleared(frame.records.clone());
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.25));
    let operations = rig.build(&frame).unwrap();
    assert!(!operations.camera_passes().is_empty());
}
