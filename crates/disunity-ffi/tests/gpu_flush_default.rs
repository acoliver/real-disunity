//! The default GPU flush: a host that has no world yet registers the callback that every world
//! created afterwards starts with. This file holds the one test that changes the default, because
//! the default is process-wide.
use worldrunner_disunity_ffi::{abi::*, buffers::*, compute::*, gpu_flush::*};

static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

unsafe extern "C" fn count(_: u64, user: u64, _: *mut u8, _: u32, _: *mut u32) -> DisunityResult {
    CALLS.fetch_add(user as u32, std::sync::atomic::Ordering::SeqCst);
    DisunityResult { code: 0, detail: 0 }
}

fn new_world() -> u64 {
    let mut world = 0;
    unsafe { assert_eq!(disunity_world_create(&mut world).code, 0) };
    world
}

fn calls() -> u32 {
    CALLS.load(std::sync::atomic::Ordering::SeqCst)
}

/// Records one compute dispatch on `world`, so its next flush has work for the host to run. A
/// flush with nothing pending does not call the host.
fn record_work(world: u64) {
    let desc = DisunityComputeBufferDesc {
        count: 2,
        stride: 4,
        kind: 0,
    };
    let mut buffer = 0;
    unsafe {
        assert_eq!(
            disunity_compute_buffer_create(world, &desc, &mut buffer).code,
            0
        )
    };
    let blob = "ShaderA.assetsMain";
    let shader_desc = DisunityComputeShaderDesc {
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
    let mut shader = 0;
    let name = "_Output";
    unsafe {
        let created = disunity_compute_shader_create(
            world,
            &shader_desc,
            blob.as_ptr(),
            u32::try_from(blob.len()).unwrap(),
            kernels.as_ptr(),
            &mut shader,
        );
        assert_eq!(created.code, 0);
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

/// Flushes `world` after recording work on it, so the flush reaches its callback if it has one.
fn flush_with_work(world: u64) {
    record_work(world);
    assert_eq!(disunity_gpu_flush(world).code, 0);
}

#[test]
fn worlds_created_after_the_default_is_registered_start_with_it() {
    let before = new_world();
    unsafe { assert_eq!(disunity_gpu_flush_register_default(Some(count), 5).code, 0) };
    flush_with_work(before);
    assert_eq!(
        calls(),
        0,
        "a world made before the default does not get it"
    );

    let after = new_world();
    flush_with_work(after);
    assert_eq!(
        calls(),
        5,
        "a world made after it runs the callback with the default's word"
    );

    unsafe { assert_eq!(disunity_gpu_flush_register(after, None, 0).code, 0) };
    flush_with_work(after);
    assert_eq!(calls(), 5, "a world can drop the default for itself");

    unsafe { assert_eq!(disunity_gpu_flush_register_default(None, 0).code, 0) };
    let last = new_world();
    flush_with_work(last);
    assert_eq!(
        calls(),
        5,
        "clearing the default leaves later worlds without a callback"
    );
    let kept = new_world();
    unsafe { assert_eq!(disunity_gpu_flush_register(kept, Some(count), 2).code, 0) };
    flush_with_work(kept);
    assert_eq!(
        calls(),
        7,
        "a callback registered on the world itself still works"
    );
}
