use crate::{
    graphics_snapshot::{
        disunity_graphics_snapshot, disunity_profile_graphics_update, stop_profile,
        take_graphics_snapshot,
    },
    profile::*,
};
use worldrunner_world_simulation::graphics::{
    ComputeBufferId, ComputeKernel, ComputeShaderId, GraphicsSnapshot, ShaderSource,
    WorldComputeShader,
};

/// Profiles the calling thread's updates until dropped, so the setting never leaks into the next
/// test that runs on the same thread.
struct Profiling;

impl Drop for Profiling {
    fn drop(&mut self) {
        stop_profile();
    }
}

const TAKE_PHASES: [&str; 17] = [
    "total",
    "drain",
    "attach",
    "textures",
    "changes",
    "cameras",
    "lights",
    "renderer_scan",
    "renderer_refresh",
    "renderer_rebuild",
    "materials",
    "buffers",
    "compute",
    "global_environment",
    "copy_renderers",
    "copy_resources",
    "ui_materials",
];

fn records_of_a_profiled_take() -> (u64, Vec<String>) {
    clear_profile_records();
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let _profiling = Profiling;
    assert_eq!(disunity_profile_graphics_update(world, 3).code, 0);
    take_graphics_snapshot(world).unwrap();
    let records = drain_profile_records(world);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
    (world, records)
}

/// The wire stages are absent from the in-process renderer take.
const WIRE_STAGES: [&str; 4] = [
    "snapshot_encode",
    "snapshot_copy",
    "snapshot_decode",
    "wire_bytes",
];

fn assert_no_wire_stage(records: &[String]) {
    for stage in WIRE_STAGES {
        let named = format!("stage={stage} ");
        assert!(
            !records.iter().any(|line| line.contains(&named)),
            "{stage} is reported"
        );
    }
}

#[test]
fn a_profiled_typed_take_reports_no_wire_stage() {
    let (_, records) = records_of_a_profiled_take();

    assert_no_wire_stage(&records);
}

#[test]
fn a_profiled_public_copy_measures_one_take_encode_and_copy() {
    clear_profile_records();
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let _profiling = Profiling;
    assert_eq!(disunity_profile_graphics_update(world, 3).code, 0);
    let mut length = 0;
    assert_eq!(
        unsafe { disunity_graphics_snapshot(world, 0, std::ptr::null_mut(), 0, &mut length) }.code,
        0
    );
    let mut bytes = vec![0; length as usize];
    assert_eq!(
        unsafe { disunity_graphics_snapshot(world, 0, bytes.as_mut_ptr(), length, &mut length) }
            .code,
        0
    );
    let records = drain_profile_records(world);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();

    assert_eq!(
        records
            .iter()
            .filter(|line| line.contains("stage=snapshot_take "))
            .count(),
        1,
        "the size query takes once and the copy reuses it"
    );
    for stage in ["snapshot_encode", "snapshot_copy", "wire_bytes"] {
        let name = format!("stage={stage} ");
        assert_eq!(
            records.iter().filter(|line| line.contains(&name)).count(),
            1
        );
    }
    assert!(
        !records
            .iter()
            .any(|line| line.contains("stage=snapshot_decode "))
    );
}

#[test]
fn a_profiled_take_reports_every_phase_next_to_snapshot_take() {
    let (world, records) = records_of_a_profiled_take();

    assert!(records.iter().any(|line| line.starts_with(&format!(
        "[native-phase] world={world} stage=snapshot_take ns="
    ))));
    for phase in TAKE_PHASES {
        let prefix = format!("[native-phase] world={world} stage=take_{phase} ns=");
        assert_eq!(
            records
                .iter()
                .filter(|line| line.starts_with(&prefix))
                .count(),
            1,
            "missing or repeated {prefix}"
        );
    }
}

#[test]
fn a_profiled_take_reports_the_bytes_it_cloned() {
    let (world, records) = records_of_a_profiled_take();

    for count in ["take_cbuf_bytes_cloned", "take_renderer_vec_cow_bytes"] {
        let prefix = format!("[native-count] world={world} stage={count} ns=");
        assert!(
            records.iter().any(|line| line.starts_with(&prefix)),
            "missing {prefix}"
        );
    }
}

/// The bytes one synthetic compute buffer holds: 64 elements of four bytes.
const LEN: usize = 256;

/// A compute shader with one kernel and one buffer bound to `_Output`, plus a second buffer no
/// dispatch or material names. Filling each buffer advances its generation from 1 to 2.
fn compute_scene() -> (u64, ComputeShaderId, ComputeBufferId, ComputeBufferId) {
    clear_profile_records();
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let mut store = crate::lock_store();
    let native = &mut store.session_mut(world).unwrap().native;
    let shader = native
        .create_compute_shader(WorldComputeShader {
            name: "Compute".into(),
            source: ShaderSource {
                file: "test.assets".into(),
                path_id: 1,
            },
            kernels: vec![ComputeKernel {
                name: "Main".into(),
                thread_group_size: Some([1, 1, 1]),
            }],
            generation: 0,
        })
        .unwrap();
    let mut filled = |byte| {
        let id = native
            .create_compute_buffer((LEN / 4) as u32, 4, 0)
            .unwrap();
        native.set_compute_buffer_data(id, 0, &[byte; LEN]).unwrap();
        id
    };
    let written = filled(2);
    let spare = filled(4);
    native
        .bind_compute_buffer(shader, 0, "_Output".into(), written)
        .unwrap();
    drop(store);
    assert_eq!(disunity_profile_graphics_update(world, 1).code, 0);
    (world, shader, written, spare)
}

/// Records one dispatch of the scene's kernel, which names the written buffer.
fn dispatch(world: u64, shader: ComputeShaderId) {
    let mut store = crate::lock_store();
    store
        .session_mut(world)
        .unwrap()
        .native
        .dispatch_compute(shader, 0, [1, 1, 1])
        .unwrap();
}

/// Writes `bytes` into `buffer` at `offset`, through the session's own world.
fn write_buffer(world: u64, buffer: ComputeBufferId, offset: usize, bytes: &[u8]) {
    let mut store = crate::lock_store();
    store
        .session_mut(world)
        .unwrap()
        .native
        .set_compute_buffer_data(buffer, offset, bytes)
        .unwrap();
}

/// The `take_cbuf_bytes_cloned` value one report holds, exactly.
fn cloned_count(world: u64, records: &[String]) -> u64 {
    let prefix = format!("[native-count] world={world} stage=take_cbuf_bytes_cloned ns=");
    let lines: Vec<_> = records
        .iter()
        .filter(|line| line.starts_with(&prefix))
        .collect();
    assert_eq!(lines.len(), 1, "missing or repeated {prefix}");
    lines[0][prefix.len()..]
        .parse()
        .expect("the count line ends in its number")
}

/// The snapshot of one frozen observation copy, which is the take encoded.
fn observation_copy(world: u64) -> GraphicsSnapshot {
    let mut length = 0;
    assert_eq!(
        unsafe { disunity_graphics_snapshot(world, 0, std::ptr::null_mut(), 0, &mut length) }.code,
        0
    );
    let mut bytes = vec![0; length as usize];
    assert_eq!(
        unsafe { disunity_graphics_snapshot(world, 0, bytes.as_mut_ptr(), length, &mut length) }
            .code,
        0
    );
    worldrunner_world_simulation::graphics::snapshot_wire::decode(&bytes).unwrap()
}

/// The caller regression the sharing change serves, through the typed take: the first take of a
/// frame whose dispatch names one buffer clones nothing; two partial writes between takes trigger
/// exactly one buffer's worth of copy-on-write while the first snapshot is still held, and a
/// write to a buffer no dispatch names costs nothing. A take with no write in between clones
/// nothing and hands out the very table it handed out before. The held and next snapshots keep
/// their exact bytes and generation.
#[test]
fn a_profiled_typed_take_counts_only_the_written_buffer_once() {
    let (world, shader, written, spare) = compute_scene();
    let _profiling = Profiling;

    dispatch(world, shader);
    let first = take_graphics_snapshot(world).unwrap();
    assert_eq!(cloned_count(world, &drain_profile_records(world)), 0);
    assert_eq!(first.compute_buffers[&written].contents[..], [2; LEN]);
    assert_eq!(first.compute_buffers[&written].generation, 2);

    // Two partial writes to the one buffer while `first` is still held: the first write copies
    // the buffer once. Neither the second write nor a write to the unshared spare copies it.
    write_buffer(world, written, 0, &[9; 4]);
    write_buffer(world, written, 4, &[8; 4]);
    write_buffer(world, spare, 0, &[7; 4]);
    dispatch(world, shader);
    let second = take_graphics_snapshot(world).unwrap();
    assert_eq!(
        cloned_count(world, &drain_profile_records(world)),
        LEN as u64,
        "one buffer, once"
    );
    assert_eq!(
        first.compute_buffers[&written].contents[..],
        [2; LEN],
        "the held snapshot keeps the bytes it was taken with"
    );
    assert_eq!(first.compute_buffers[&written].generation, 2);
    let mut expected = [2; LEN];
    expected[..4].fill(9);
    expected[4..8].fill(8);
    assert_eq!(second.compute_buffers[&written].contents[..], expected);
    assert_eq!(second.compute_buffers[&written].generation, 4);
    assert!(
        !second.compute_buffers.contains_key(&spare),
        "no record names the spare, so the take leaves it out"
    );

    dispatch(world, shader);
    let third = take_graphics_snapshot(world).unwrap();
    assert_eq!(cloned_count(world, &drain_profile_records(world)), 0);
    assert!(second.compute_buffers.ptr_eq(&third.compute_buffers));

    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

/// The same sharing through the byte path a managed reader observes: the frozen observation keeps
/// its exact bytes and generation over the write, and the write's one buffer's worth of
/// copy-on-write is reported once by the next take.
#[test]
fn a_profiled_observation_copy_counts_only_the_written_buffer_once() {
    let (world, shader, written, _spare) = compute_scene();
    let _profiling = Profiling;

    dispatch(world, shader);
    let first = observation_copy(world);
    assert_eq!(cloned_count(world, &drain_profile_records(world)), 0);
    assert_eq!(first.compute_buffers[&written].contents[..], [2; LEN]);

    write_buffer(world, written, 0, &[9; 4]);
    dispatch(world, shader);
    let second = observation_copy(world);
    assert_eq!(
        cloned_count(world, &drain_profile_records(world)),
        LEN as u64,
        "one buffer, once"
    );
    assert_eq!(first.compute_buffers[&written].contents[..], [2; LEN]);
    assert_eq!(first.compute_buffers[&written].generation, 2);
    let mut expected = [2; LEN];
    expected[..4].fill(9);
    assert_eq!(second.compute_buffers[&written].contents[..], expected);
    assert_eq!(second.compute_buffers[&written].generation, 3);

    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn an_unprofiled_take_reports_no_phases() {
    clear_profile_records();
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let mut length = 0;
    assert_eq!(
        unsafe { disunity_graphics_snapshot(world, 0, std::ptr::null_mut(), 0, &mut length) }.code,
        0
    );
    assert!(drain_profile_records(world).is_empty());
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn buffered_records_are_drained_once_for_the_requested_world() {
    clear_profile_records();
    record_profile(7, "phase", "snapshot_take", 12);
    record_profile(8, "phase", "snapshot_encode", 24);

    let records = drain_profile_records(7);

    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0],
        "[native-phase] world=7 stage=snapshot_take ns=12"
    );
    assert!(drain_profile_records(7).is_empty());
    assert_eq!(drain_profile_records(8).len(), 1);
}

#[test]
fn presentation_records_remain_buffered_until_the_report_drain() {
    clear_profile_records();
    record_profile(7, "presentation", "ui_snapshot", 9);

    assert_eq!(pending_profile_records(7), 1);
    assert_eq!(drain_profile_records(7).len(), 1);
    assert_eq!(pending_profile_records(7), 0);
}

#[test]
fn mutation_samples_are_grouped_by_world_and_api_family() {
    record_mutation_sample(7, "graphics", 3, 11);
    record_mutation_sample(8, "graphics", 5, 13);

    let samples = take_mutation_samples(7);

    assert_eq!(samples["graphics"].calls, 1);
    assert_eq!(samples["graphics"].lock_ns, 3);
    assert_eq!(samples["graphics"].work_ns, 11);
    assert_eq!(take_mutation_samples(7).len(), 0);

    let other_world = take_mutation_samples(8);
    assert_eq!(other_world["graphics"].calls, 1);
    assert_eq!(other_world["graphics"].lock_ns, 5);
    assert_eq!(other_world["graphics"].work_ns, 13);
}

#[test]
fn mutation_family_names_describe_api_families() {
    assert_eq!(mutation_family("/src/graphics.rs"), "graphics");
    assert_eq!(mutation_family("/src/camera.rs"), "presentation");
}
