//! The synchronous GPU flush: the host's callback runs with no world lock held, so it can call
//! the ABI on the same world while the flush is in progress.
use std::sync::mpsc;
use std::time::Duration;

use worldrunner_disunity_ffi::{
    abi::*,
    buffers::*,
    compute::*,
    gpu_flush::*,
    graphics_snapshot::take_graphics_snapshot,
    scheduling::{DisunityAdvance, disunity_world_advance},
};
use worldrunner_world_simulation::graphics::OffscreenWork;

fn new_world() -> u64 {
    let mut world = 0;
    unsafe { assert_eq!(disunity_world_create(&mut world).code, 0) };
    world
}

fn buffer(world: u64, count: u32) -> u64 {
    let desc = DisunityComputeBufferDesc {
        count,
        stride: 4,
        kind: 0,
    };
    let mut id = 0;
    unsafe {
        assert_eq!(
            disunity_compute_buffer_create(world, &desc, &mut id).code,
            0
        )
    };
    id
}

/// One compute shader with one kernel whose size is unknown.
fn shader(world: u64) -> u64 {
    let blob = "ShaderA.assetsMain";
    let desc = DisunityComputeShaderDesc {
        path_id: 1,
        name_length: 6,
        file_length: 8,
        kernel_count: 1,
    };
    let kernels = [DisunityComputeKernel {
        name_offset: 14,
        name_length: 4,
        ..Default::default()
    }];
    let mut id = 0;
    let result = unsafe {
        disunity_compute_shader_create(
            world,
            &desc,
            blob.as_ptr(),
            u32::try_from(blob.len()).unwrap(),
            kernels.as_ptr(),
            &mut id,
        )
    };
    assert_eq!(result.code, 0);
    id
}

fn dispatch(world: u64, shader: u64, buffer: u64) {
    let name = "_Output";
    unsafe {
        let bind = disunity_compute_buffer_bind(
            world,
            shader,
            0,
            name.as_ptr(),
            u32::try_from(name.len()).unwrap(),
            buffer,
        );
        assert_eq!(bind.code, 0);
        assert_eq!(disunity_compute_dispatch(world, shader, 0, 3, 1, 1).code, 0);
    }
}

fn read_buffer(world: u64, id: u64, length: u32) -> Vec<u8> {
    let mut bytes = vec![0_u8; length as usize];
    unsafe {
        assert_eq!(
            disunity_compute_buffer_read(world, id, 0, bytes.as_mut_ptr(), length).code,
            0
        );
    }
    bytes
}

fn last_error(world: u64) -> String {
    unsafe {
        let mut owned = DisunityBuffer::default();
        assert_eq!(disunity_error_take(world, &mut owned).code, 0);
        let mut bytes = vec![0_u8; owned.length as usize];
        let mut written = 0;
        let copy =
            disunity_buffer_copy(owned.handle, bytes.as_mut_ptr(), owned.length, &mut written);
        assert_eq!(copy.code, 0);
        assert_eq!(disunity_buffer_free(owned.handle).code, 0);
        String::from_utf8(bytes).unwrap()
    }
}

/// What the callbacks below record and the flush they run in, borrowed through the `user` word.
#[derive(Default)]
struct Probe {
    calls: u32,
    world: u64,
    buffer: u64,
    taken: Vec<OffscreenWork>,
    nested: Option<i32>,
    fail_with: Option<&'static str>,
}

fn probe<'a>(user: u64) -> &'a mut Probe {
    unsafe { &mut *(user as *mut Probe) }
}

fn write_message(text: &str, message: *mut u8, capacity: u32, length: *mut u32) {
    let bytes = text.as_bytes();
    let used = bytes.len().min(capacity as usize);
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), message, used);
        *length = u32::try_from(used).unwrap();
    }
}

/// Takes the work in-process and executes it without holding the store lock.
unsafe extern "C" fn executor(
    world: u64,
    user: u64,
    message: *mut u8,
    capacity: u32,
    length: *mut u32,
) -> DisunityResult {
    let state = probe(user);
    state.calls += 1;
    state.world = world;
    if let Some(text) = state.fail_with {
        write_message(text, message, capacity, length);
        return DisunityResult {
            code: result_code::ERROR,
            detail: 0,
        };
    }
    state.nested = Some(disunity_gpu_flush(world).code);
    match take_graphics_snapshot(world) {
        Ok(snapshot) => execute(world, state, snapshot.work),
        Err(error) => {
            write_message(&error.to_string(), message, capacity, length);
            DisunityResult {
                code: result_code::ERROR,
                detail: 0,
            }
        }
    }
}

/// Runs the records a flush took: each is kept for the test, and a dispatch grows its kernel and
/// writes the group count into the bound buffer.
fn execute(
    world: u64,
    state: &mut Probe,
    work: impl IntoIterator<Item = OffscreenWork>,
) -> DisunityResult {
    for record in work {
        state.taken.push(record.clone());
        let OffscreenWork::Dispatch {
            shader,
            kernel,
            groups,
            ..
        } = record
        else {
            continue;
        };
        let size = disunity_compute_kernel_size_write(world, shader.to_bits(), kernel, 8, 8, 1);
        if size.code != 0 {
            return size;
        }
        let value = (kernel + groups[0]).to_le_bytes();
        let written =
            unsafe { disunity_compute_buffer_write(world, state.buffer, 4, value.as_ptr(), 4) };
        if written.code != 0 {
            return written;
        }
    }
    DisunityResult {
        code: result_code::OK,
        detail: 0,
    }
}

/// The one dispatch of `compute` the flush took, with the kernel and thread groups it launched.
fn assert_one_dispatch(taken: &[OffscreenWork], compute: u64) {
    let [
        OffscreenWork::Dispatch {
            shader,
            kernel,
            groups,
            ..
        },
    ] = taken
    else {
        panic!("expected one dispatch, got {taken:?}");
    };
    assert_eq!(
        (shader.to_bits(), *kernel, *groups),
        (compute, 0, [3, 1, 1])
    );
}

fn register(world: u64, state: &mut Probe) {
    let result = unsafe {
        disunity_gpu_flush_register(world, Some(executor), std::ptr::from_mut(state) as u64)
    };
    assert_eq!(result.code, 0);
}

/// Runs the flush on another thread so that a lock held across the callback fails the test with
/// a timeout instead of hanging it.
fn flush_with_timeout(world: u64) -> DisunityResult {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        sender.send(disunity_gpu_flush(world)).ok();
    });
    receiver
        .recv_timeout(Duration::from_secs(20))
        .expect("the flush callback ran without the world lock held")
}

#[test]
fn without_a_registered_callback_the_flush_does_nothing_and_reads_see_the_cpu_contents() {
    let world = new_world();
    let id = buffer(world, 2);
    let data = [5_u8, 6, 7, 8];
    unsafe {
        assert_eq!(
            disunity_compute_buffer_write(world, id, 0, data.as_ptr(), 4).code,
            0
        )
    };
    assert_eq!(disunity_gpu_flush(world).code, 0);
    assert_eq!(read_buffer(world, id, 8), [5, 6, 7, 8, 0, 0, 0, 0]);
}

#[test]
fn the_flush_of_a_stale_world_is_refused() {
    let world = new_world();
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
    assert_ne!(disunity_gpu_flush(world).code, 0);
    let result = unsafe { disunity_gpu_flush_register(world, Some(executor), 0) };
    assert_ne!(result.code, 0);
}

#[test]
fn the_callback_runs_with_no_lock_held_and_reaches_the_world_through_the_abi() {
    let world = new_world();
    let id = buffer(world, 2);
    let compute = shader(world);
    dispatch(world, compute, id);
    let mut state = Probe {
        buffer: id,
        ..Default::default()
    };
    register(world, &mut state);

    assert_eq!(flush_with_timeout(world).code, 0);

    assert_eq!(state.calls, 1);
    assert_eq!(state.world, world);
    assert_one_dispatch(&state.taken, compute);
    assert_eq!(read_buffer(world, id, 8), [0, 0, 0, 0, 3, 0, 0, 0]);
    let mut info = DisunityComputeShaderInfo {
        kernel_count: 1,
        text_length: 32,
        ..Default::default()
    };
    let mut kernels = [DisunityComputeKernel::default(); 1];
    let mut text = [0_u8; 32];
    unsafe {
        let read = disunity_compute_shader_read(
            world,
            compute,
            &mut info,
            kernels.as_mut_ptr(),
            text.as_mut_ptr(),
        );
        assert_eq!(read.code, 0);
    }
    assert_eq!(
        (kernels[0].size_x, kernels[0].size_y, kernels[0].size_z),
        (8, 8, 1)
    );
}

#[test]
fn a_flush_started_inside_the_flush_is_refused_and_the_outer_flush_still_completes() {
    let world = new_world();
    let id = buffer(world, 2);
    let compute = shader(world);
    dispatch(world, compute, id);
    let mut state = Probe {
        buffer: id,
        ..Default::default()
    };
    register(world, &mut state);
    assert_eq!(flush_with_timeout(world).code, 0);
    assert_eq!(state.calls, 1);
    assert_ne!(state.nested, Some(0));
    assert!(state.nested.is_some());
}

#[test]
fn the_work_is_taken_once_so_a_second_flush_does_not_call_the_host() {
    let world = new_world();
    let id = buffer(world, 2);
    let compute = shader(world);
    dispatch(world, compute, id);
    let mut state = Probe {
        buffer: id,
        ..Default::default()
    };
    register(world, &mut state);
    assert_eq!(flush_with_timeout(world).code, 0);
    assert_eq!(flush_with_timeout(world).code, 0);
    assert_eq!(state.calls, 1);
    assert_one_dispatch(&state.taken, compute);
}

#[test]
fn a_flush_with_no_pending_work_does_not_call_the_host() {
    let world = new_world();
    let id = buffer(world, 2);
    let compute = shader(world);
    let mut state = Probe {
        buffer: id,
        ..Default::default()
    };
    register(world, &mut state);
    assert_eq!(flush_with_timeout(world).code, 0);
    assert_eq!(
        state.calls, 0,
        "nothing was recorded, so the host has nothing to run"
    );
    dispatch(world, compute, id);
    assert_eq!(flush_with_timeout(world).code, 0);
    assert_eq!(state.calls, 1, "a recorded dispatch runs the host");
    assert_eq!(flush_with_timeout(world).code, 0);
    assert_eq!(state.calls, 1, "the dispatch was taken by the first flush");
    assert_one_dispatch(&state.taken, compute);
}

#[test]
fn a_failing_callback_fails_the_flush_with_its_message() {
    let world = new_world();
    let id = buffer(world, 2);
    let compute = shader(world);
    dispatch(world, compute, id);
    let mut state = Probe {
        buffer: id,
        fail_with: Some("the executor lost the device"),
        ..Default::default()
    };
    register(world, &mut state);
    let result = flush_with_timeout(world);
    assert_ne!(result.code, 0);
    let message = last_error(world);
    assert!(message.contains("GPU flush"), "{message}");
    assert!(
        message.contains("the executor lost the device"),
        "{message}"
    );
    state.fail_with = None;
    assert_eq!(flush_with_timeout(world).code, 0);
}

#[test]
fn registering_nothing_removes_the_callback() {
    let world = new_world();
    let id = buffer(world, 2);
    let compute = shader(world);
    dispatch(world, compute, id);
    let mut state = Probe {
        buffer: id,
        ..Default::default()
    };
    register(world, &mut state);
    unsafe { assert_eq!(disunity_gpu_flush_register(world, None, 0).code, 0) };
    assert_eq!(flush_with_timeout(world).code, 0);
    assert_eq!(state.calls, 0);
}

#[test]
fn a_callback_belongs_to_the_world_it_was_registered_on() {
    let first = new_world();
    let second = new_world();
    let ids = [first, second].map(|world| {
        let id = buffer(world, 2);
        let compute = shader(world);
        dispatch(world, compute, id);
        id
    });
    let mut state = Probe {
        buffer: ids[0],
        ..Default::default()
    };
    register(first, &mut state);
    assert_eq!(flush_with_timeout(second).code, 0);
    assert_eq!(state.calls, 0);
    assert_eq!(flush_with_timeout(first).code, 0);
    assert_eq!((state.calls, state.world), (1, first));
}

/// Moves the world to its next frame, as the managed update does, so the next flush sees only the
/// work recorded since the last one.
fn advance(world: u64) {
    let mut output = DisunityAdvance::default();
    unsafe { assert_eq!(disunity_world_advance(world, 0, 1, &mut output).code, 0) };
}

#[test]
fn a_typed_take_inside_the_flush_drains_each_frames_work_once() {
    let world = new_world();
    let id = buffer(world, 2);
    let compute = shader(world);
    let mut state = Probe {
        buffer: id,
        ..Default::default()
    };
    register(world, &mut state);

    advance(world);
    dispatch(world, compute, id);
    assert_eq!(flush_with_timeout(world).code, 0);
    assert_one_dispatch(&state.taken, compute);
    assert_eq!(read_buffer(world, id, 8), [0, 0, 0, 0, 3, 0, 0, 0]);
    assert!(
        take_graphics_snapshot(world).unwrap().work.is_empty(),
        "the flush already took the frame's work"
    );

    advance(world);
    dispatch(world, compute, id);
    assert_eq!(flush_with_timeout(world).code, 0);
    assert_eq!(state.calls, 2);
    let dispatched: Vec<_> = state
        .taken
        .iter()
        .map(|record| match record {
            OffscreenWork::Dispatch {
                shader,
                kernel,
                groups,
                ..
            } => (shader.to_bits(), *kernel, *groups),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(dispatched, [(compute, 0, [3, 1, 1]); 2]);
    assert!(take_graphics_snapshot(world).unwrap().work.is_empty());
}
