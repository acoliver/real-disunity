use worldrunner_render_post::contracts::TypedWork;
use worldrunner_render_program::ids::{CameraId, MeshId};
use worldrunner_render_program::unity::offscreen::frame::{
    ChannelFormat, Mesh, MeshChannel, MeshIndices, OffscreenFrame, Record, SubMesh,
};

use super::camera::TARGET;
use super::retained_planning::{cleared, image, lists_frame};
use super::rig::{Rig, quad};

const MESH: MeshId = MeshId(1);

/// A quad over the lower `height` of its place, in the layout of `quad`. The targets have eight
/// rows and no depth buffer, so heights that differ by an eighth draw different texels, where a
/// change of depth alone draws the same ones.
fn raised(height: f32) -> Mesh {
    let mut mesh = quad(0.5);
    let top = (2.0 * height - 1.0).to_le_bytes();
    for vertex in [2, 3] {
        let y = vertex * 12 + 4;
        mesh.channels[0].bytes[y..y + 4].copy_from_slice(&top);
    }
    mesh
}

fn upload(rig: &mut Rig, height: f32) {
    rig.state
        .set_mesh(&mut rig.runtime, MESH, &raised(height))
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

fn submit_packet(
    rig: &mut Rig,
    operations: worldrunner_render_program::unity::offscreen::OffscreenOperations,
) {
    let authority = rig.gpu.authority.clone();
    let recording = authority.begin(&rig.gpu.device).unwrap();
    operations
        .admit(&recording)
        .unwrap()
        .prepare_authored(recording)
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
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

fn cold(frame: &OffscreenFrame, height: f32) -> Vec<Vec<u8>> {
    let mut rig = Rig::new();
    lists_frame(&mut rig);
    upload(&mut rig, height);
    image(&mut rig, frame)
}

#[test]
fn each_mesh_height_draws_different_pixels() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(frame.records.clone());
    let images = [0.25, 0.375, 0.5, 0.75].map(|height| cold(&frame, height).remove(0));
    for (index, image) in images.iter().enumerate() {
        assert!(!images[..index].contains(image), "image {index} repeats");
    }
}

#[test]
fn same_layout_content_changes_replay_lists_and_match_cold_pixels() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(frame.records.clone());
    image(&mut rig, &frame);
    for height in [0.25, 0.375, 0.5] {
        upload(&mut rig, height);
        let before = rig.runtime.stats();
        let writes = mesh_uploads(&mut rig, &frame);
        let after = rig.runtime.stats();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, 0);
        assert_eq!(writes[0].1, expected_bytes(&raised(height)));
        assert_eq!(
            (
                after.lists_replayed - before.lists_replayed,
                after.lists_built - before.lists_built
            ),
            (3, 0),
            "the first build after a mesh change must replay every retained list"
        );
        let before = rig.runtime.stats();
        assert_eq!(image(&mut rig, &frame), cold(&frame, height));
        let after = rig.runtime.stats();
        assert_eq!(
            (
                after.lists_replayed - before.lists_replayed,
                after.lists_built - before.lists_built
            ),
            (3, 0),
            "the submitted build replays every retained list"
        );
    }
    assert!(
        mesh_uploads(&mut rig, &frame).is_empty(),
        "submission clears pending writes"
    );
}

#[test]
fn an_older_packet_submitted_after_a_newer_one_does_not_restore_the_old_mesh() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    frame.records = cleared(frame.records.clone());
    upload(&mut rig, 0.25);
    let held = rig.build(&frame).unwrap();
    upload(&mut rig, 0.5);
    let newer = rig.build(&frame).unwrap();

    submit_packet(&mut rig, newer);
    submit_packet(&mut rig, held);
    let before = rig.runtime.stats();
    let pixels = image(&mut rig, &frame);
    let after = rig.runtime.stats();
    assert_eq!(pixels, cold(&frame, 0.5));
    assert_eq!(
        (
            after.lists_replayed - before.lists_replayed,
            after.lists_built - before.lists_built
        ),
        (3, 0),
        "the repeated write must not rebuild a list"
    );
}

#[test]
fn a_packet_held_across_two_mesh_changes_does_not_restore_the_old_mesh() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    frame.records = cleared(frame.records.clone());
    upload(&mut rig, 0.25);
    let held = rig.build(&frame).unwrap();
    for height in [0.5, 0.75] {
        upload(&mut rig, height);
        let newer = rig.build(&frame).unwrap();
        submit_packet(&mut rig, newer);
    }

    submit_packet(&mut rig, held);
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.75));
    assert!(mesh_uploads(&mut rig, &frame).is_empty());
}

#[test]
fn a_recorded_packet_counts_as_held_until_its_frame_is_submitted() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    frame.records = cleared(frame.records.clone());
    upload(&mut rig, 0.25);
    let held = rig.build(&frame).unwrap();
    upload(&mut rig, 0.5);
    let newer = rig.build(&frame).unwrap();
    submit_packet(&mut rig, newer);

    let authority = rig.gpu.authority.clone();
    let recording = authority.begin(&rig.gpu.device).unwrap();
    let prepared = held
        .admit(&recording)
        .unwrap()
        .prepare_authored(recording)
        .unwrap();
    assert_eq!(mesh_uploads(&mut rig, &frame).len(), 1);
    prepared.submit().unwrap().index().unwrap();
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.5));
    assert!(mesh_uploads(&mut rig, &frame).is_empty());
}

#[test]
fn a_packet_built_while_an_older_one_is_held_carries_the_newest_write() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    frame.records = cleared(frame.records.clone());
    upload(&mut rig, 0.25);
    let held = rig.build(&frame).unwrap();
    upload(&mut rig, 0.5);
    let newer = rig.build(&frame).unwrap();
    submit_packet(&mut rig, newer);
    let mut next = rig.build(&frame).unwrap();
    let next_read = next.read_back(TARGET, 0, 0).unwrap();

    submit_packet(&mut rig, held);
    submit_packet(&mut rig, next);
    assert_eq!(next_read.bytes(&rig.gpu.device), cold(&frame, 0.5)[0]);
}

#[test]
fn dropping_a_held_packet_ends_the_repeats() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    frame.records = cleared(frame.records.clone());
    upload(&mut rig, 0.25);
    let held = rig.build(&frame).unwrap();
    upload(&mut rig, 0.5);
    let newer = rig.build(&frame).unwrap();
    submit_packet(&mut rig, newer);

    let pending = mesh_uploads(&mut rig, &frame);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].1, expected_bytes(&raised(0.5)));
    drop(held);
    assert!(mesh_uploads(&mut rig, &frame).is_empty());
}

#[test]
fn earlier_and_later_packets_keep_their_mesh_content() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    upload(&mut rig, 0.25);
    frame.records = cleared(frame.records.clone());
    let mut earlier = rig.build(&frame).unwrap();
    let earlier_read = earlier.read_back(TARGET, 0, 0).unwrap();
    upload(&mut rig, 0.5);
    let mut later = rig.build(&frame).unwrap();
    let later_read = later.read_back(TARGET, 0, 0).unwrap();

    submit_packet(&mut rig, earlier);
    let earlier_pixels = earlier_read.bytes(&rig.gpu.device);
    submit_packet(&mut rig, later);
    let later_pixels = later_read.bytes(&rig.gpu.device);
    assert_eq!(
        earlier_pixels,
        cold(&frame, 0.25)[0],
        "packet A keeps old bytes"
    );
    assert_eq!(
        later_pixels,
        cold(&frame, 0.5)[0],
        "packet B keeps new bytes"
    );
}

#[test]
fn submitting_an_older_packet_does_not_clear_the_newer_mesh_write() {
    let mut rig = Rig::new();
    let frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    upload(&mut rig, 0.25);
    let earlier = rig.build(&frame).unwrap();
    let earlier_bytes = mesh_uploads(&mut rig, &frame);
    upload(&mut rig, 0.5);
    let later = rig.build(&frame).unwrap();
    let later_bytes = mesh_uploads(&mut rig, &frame);
    assert_ne!(earlier_bytes, later_bytes);

    submit_packet(&mut rig, earlier);
    let still_pending = mesh_uploads(&mut rig, &frame);
    assert_eq!(still_pending.len(), 1);
    assert_eq!(still_pending[0].1, expected_bytes(&raised(0.5)));
    submit_packet(&mut rig, later);
    assert!(mesh_uploads(&mut rig, &frame).is_empty());
}

#[test]
fn dropped_build_keeps_the_write_for_the_next_submission() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.25);
    drop(rig.build(&frame).unwrap());
    frame.records = cleared(frame.records.clone());
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.25));
}

#[test]
fn two_changes_before_build_upload_the_last_content() {
    let mut rig = Rig::new();
    let frame = lists_frame(&mut rig);
    upload(&mut rig, 0.25);
    upload(&mut rig, 0.5);
    let writes = mesh_uploads(&mut rig, &frame);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, 0);
    assert_eq!(writes[0].1, expected_bytes(&raised(0.5)));
}

#[test]
fn incompatible_layout_changes_rebuild_only_the_lists_that_draw_the_mesh() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(frame.records.clone());
    image(&mut rig, &frame);
    let before = rig.runtime.stats();
    let mut changed: Mesh = quad(0.3);
    changed.indices = MeshIndices::U32(vec![0, 1, 2, 0, 2, 3]);
    rig.state
        .set_mesh(&mut rig.runtime, MESH, &changed)
        .unwrap();
    image(&mut rig, &frame);
    let after = rig.runtime.stats();
    assert_eq!(
        (
            after.lists_built - before.lists_built,
            after.lists_replayed - before.lists_replayed
        ),
        (2, 1)
    );
}

#[test]
fn vertex_count_channel_format_submesh_and_buffer_size_changes_replan_lists() {
    let mut meshes = Vec::new();
    let mut vertex_count = quad(0.3);
    vertex_count.vertex_count = 5;
    vertex_count.channels[0].bytes.extend_from_slice(&[0; 12]);
    vertex_count.channels[1].bytes.extend_from_slice(&[0; 8]);
    meshes.push(vertex_count);
    let mut channel_format = quad(0.3);
    channel_format.channels[1].format = ChannelFormat::Float32x4;
    for _ in 0..8 {
        channel_format.channels[1]
            .bytes
            .extend_from_slice(&0.0_f32.to_le_bytes());
    }
    meshes.push(channel_format);
    let mut submesh = quad(0.3);
    submesh.sub_meshes = vec![SubMesh {
        first: 0,
        count: 3,
        base_vertex: 0,
    }];
    meshes.push(submesh);
    let mut buffer_size = quad(0.3);
    buffer_size.channels.push(MeshChannel {
        source: 7,
        format: ChannelFormat::Float32,
        bytes: vec![0; 16],
    });
    meshes.push(buffer_size);
    let mut index_format = quad(0.3);
    index_format.indices = MeshIndices::U32(vec![0, 1, 2, 0, 2, 3]);
    meshes.push(index_format);
    for mesh in meshes {
        let mut rig = Rig::new();
        let mut frame = lists_frame(&mut rig);
        frame.records = cleared(frame.records.clone());
        upload(&mut rig, 0.125);
        image(&mut rig, &frame);
        let original_handle = rig.state.mesh_buffer_id(MESH).unwrap();
        let before = rig.runtime.stats();
        rig.state.set_mesh(&mut rig.runtime, MESH, &mesh).unwrap();
        assert_ne!(rig.state.mesh_buffer_id(MESH).unwrap(), original_handle);
        let actual = image(&mut rig, &frame);
        assert_eq!(rig.runtime.stats().lists_built - before.lists_built, 2);
        let mut cold_rig = Rig::new();
        let mut cold_frame = lists_frame(&mut cold_rig);
        cold_rig
            .state
            .set_mesh(&mut cold_rig.runtime, MESH, &mesh)
            .unwrap();
        cold_frame.records = cleared(cold_frame.records.clone());
        assert_eq!(actual, image(&mut cold_rig, &cold_frame));
    }
}

#[test]
fn same_layout_content_changes_keep_the_buffer_handle() {
    let mut rig = Rig::new();
    upload(&mut rig, 0.125);
    let original_handle = rig.state.mesh_buffer_id(MESH).unwrap();
    upload(&mut rig, 0.5);
    assert_eq!(rig.state.mesh_buffer_id(MESH).unwrap(), original_handle);
}

#[test]
fn synchronous_segment_observes_changed_mesh() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.25);
    let mut sync = rig
        .state
        .build(&mut rig.runtime, &rig.arena, &frame)
        .unwrap();
    assert!(!sync.operations().is_empty());
    let synchronous = sync.read_back(TARGET, 0, 0).unwrap();
    submit_packet(&mut rig, sync);
    let cold_pixels = cold(&frame, 0.25);
    assert_eq!(synchronous.bytes(&rig.gpu.device), cold_pixels[0]);
    frame.records = cleared(frame.records.clone());
    assert_eq!(image(&mut rig, &frame), cold_pixels);
}

#[test]
fn cancelled_and_refused_frames_keep_mesh_writes_pending() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    let valid_frame = frame.clone();
    upload(&mut rig, 0.25);
    let operations = rig.build(&frame).unwrap();
    let authority = rig.gpu.authority.clone();
    let mut recording = authority.begin(&rig.gpu.device).unwrap();
    let admitted = operations.admit(&recording).unwrap();
    admitted.encode_authored(&mut recording).unwrap();
    recording.finish().cancel();
    frame.records = cleared(frame.records.clone());
    let pending = mesh_uploads(&mut rig, &frame);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].1, expected_bytes(&raised(0.25)));

    upload(&mut rig, 0.5);
    frame.records = vec![Record::CameraRender {
        camera: CameraId(999),
        target: TARGET,
    }];
    assert!(
        rig.state
            .build(&mut rig.runtime, &rig.arena, &frame)
            .is_err()
    );
    frame = valid_frame;
    let pending = mesh_uploads(&mut rig, &frame);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].1, expected_bytes(&raised(0.5)));

    let good = rig.build(&frame).unwrap();
    submit_packet(&mut rig, good);
    assert_eq!(
        mesh_uploads(&mut rig, &frame).len(),
        1,
        "a cancelled packet can be staged again, so it still holds its write"
    );
    drop(admitted);
    assert!(
        mesh_uploads(&mut rig, &frame).is_empty(),
        "dropped and refused builds no longer hold a write"
    );
}

#[test]
fn a_cancelled_mesh_write_packet_can_be_staged_and_submitted_again() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    frame.records = cleared(frame.records.clone());
    upload(&mut rig, 0.25);
    let operations = rig.build(&frame).unwrap();
    let authority = rig.gpu.authority.clone();
    let mut first = authority.begin(&rig.gpu.device).unwrap();
    let admitted = operations.admit(&first).unwrap();
    admitted.encode_authored(&mut first).unwrap();
    first.finish().cancel();

    let mut second = authority.begin(&rig.gpu.device).unwrap();
    admitted.retain(&second).unwrap();
    admitted.encode_authored(&mut second).unwrap();
    second.finish().submit().unwrap().index().unwrap();
    assert!(mesh_uploads(&mut rig, &frame).is_empty());
}

#[test]
fn mesh_writes_cannot_be_staged_twice_in_one_recording() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    frame.records = cleared(frame.records.clone());
    upload(&mut rig, 0.25);
    let operations = rig.build(&frame).unwrap();
    let authority = rig.gpu.authority.clone();
    let mut recording = authority.begin(&rig.gpu.device).unwrap();
    let admitted = operations.admit(&recording).unwrap();
    admitted.encode_authored(&mut recording).unwrap();
    let error = admitted.encode_authored(&mut recording).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("mesh writes were already staged")
    );
    recording.finish().cancel();
}

#[test]
fn submitted_mesh_writes_cannot_be_staged_again() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    frame.records = cleared(frame.records.clone());
    upload(&mut rig, 0.25);
    let operations = rig.build(&frame).unwrap();
    let authority = rig.gpu.authority.clone();
    let mut recording = authority.begin(&rig.gpu.device).unwrap();
    let admitted = operations.admit(&recording).unwrap();
    admitted.encode_authored(&mut recording).unwrap();
    recording.finish().submit().unwrap().index().unwrap();

    let mut later = authority.begin(&rig.gpu.device).unwrap();
    admitted.retain(&later).unwrap();
    let error = admitted.encode_authored(&mut later).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("mesh writes were already staged")
    );
    later.finish().cancel();
}

#[test]
fn a_packet_without_mesh_writes_can_be_staged_again() {
    let mut rig = Rig::new();
    let frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    assert!(mesh_uploads(&mut rig, &frame).is_empty());
    let operations = rig.build(&frame).unwrap();
    let authority = rig.gpu.authority.clone();
    let mut first = authority.begin(&rig.gpu.device).unwrap();
    let admitted = operations.admit(&first).unwrap();
    admitted.encode_authored(&mut first).unwrap();
    first.finish().cancel();

    let mut second = authority.begin(&rig.gpu.device).unwrap();
    admitted.retain(&second).unwrap();
    admitted.encode_authored(&mut second).unwrap();
    second.finish().submit().unwrap().index().unwrap();
}

#[test]
fn a_packet_without_a_mesh_write_submitted_late_draws_the_newer_mesh() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(frame.records.clone());
    upload(&mut rig, 0.25);
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.25));
    assert!(mesh_uploads(&mut rig, &frame).is_empty());
    let mut held = rig.build(&frame).unwrap();
    let late = held.read_back(TARGET, 0, 0).unwrap();
    upload(&mut rig, 0.5);
    let newer = rig.build(&frame).unwrap();
    submit_packet(&mut rig, newer);
    submit_packet(&mut rig, held);

    let expected = cold(&frame, 0.5);
    assert_eq!(
        late.bytes(&rig.gpu.device),
        expected[0],
        "the late packet reads the buffer as the newer one left it"
    );
    assert_eq!(image(&mut rig, &frame), expected);
    assert!(mesh_uploads(&mut rig, &frame).is_empty());
}

#[test]
fn release_and_same_id_reuse_discard_the_old_write() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    upload(&mut rig, 0.25);
    rig.state.release_mesh(&mut rig.runtime, MESH).unwrap();
    upload(&mut rig, 0.5);
    frame.records = cleared(frame.records.clone());
    let writes = mesh_uploads(&mut rig, &frame);
    assert!(writes.is_empty());
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.5));
}

#[test]
fn mesh_write_is_included_when_constants_growth_retries_the_build() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    image(&mut rig, &frame);
    upload(&mut rig, 0.375);
    frame.records = cleared(super::retained_planning::crowded(&frame, 80));
    let before = rig.runtime.stats();
    let found = mesh_uploads(&mut rig, &frame);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, 0);
    assert_eq!(found[0].1, expected_bytes(&raised(0.375)));
    assert_eq!(
        rig.runtime.stats().lists_built - before.lists_built,
        3,
        "retry replans every list"
    );
    assert_eq!(image(&mut rig, &frame), cold(&frame, 0.375));
}

#[test]
fn camera_and_probe_results_match_cold_mesh_content() {
    let mut rig = Rig::new();
    let mut frame = super::camera::halves(&mut rig, (1 << super::camera::LEFT) | 2);
    upload(&mut rig, 0.25);
    frame.probe.targets.insert(TARGET);
    let pixels = super::camera::render(&mut rig, &frame);
    let operations = rig.build(&frame).unwrap();
    let mut cold_rig = Rig::new();
    let mut cold_frame = super::camera::halves(&mut cold_rig, (1 << super::camera::LEFT) | 2);
    upload(&mut cold_rig, 0.25);
    cold_frame.probe.targets.insert(TARGET);
    let cold_pixels = super::camera::render(&mut cold_rig, &cold_frame);
    let cold_operations = cold_rig.build(&cold_frame).unwrap();
    assert_eq!(pixels, cold_pixels);
    let reports = operations.camera_passes();
    assert!(
        !reports.is_empty(),
        "the frame contains a probed camera render"
    );
    assert_eq!(reports, cold_operations.camera_passes());
}
