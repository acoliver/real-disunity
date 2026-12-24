use std::sync::atomic::{AtomicU32, Ordering};

use worldrunner_world_simulation::{
    World,
    graphics::{ComputeKernel, ShaderSource, WorldComputeShader},
};

use super::*;
use crate::abi::{disunity_world_create, disunity_world_destroy};

/// Counts its calls in the [`AtomicU32`] that `user` points to and takes no work.
unsafe extern "C" fn count(
    _world: u64,
    user: u64,
    _message: *mut u8,
    _capacity: u32,
    _length: *mut u32,
) -> DisunityResult {
    // SAFETY: the test registers a counter that outlives the world.
    let calls = unsafe { &*(user as *const AtomicU32) };
    calls.fetch_add(1, Ordering::SeqCst);
    DisunityResult::ok()
}

fn with_world(world: u64, change: impl FnOnce(&mut World)) {
    change(&mut lock_store().session_mut(world).unwrap().native);
}

fn dispatch(native: &mut World) {
    let shader = native
        .create_compute_shader(WorldComputeShader {
            name: "Flush".into(),
            source: ShaderSource {
                file: "flush.assets".into(),
                path_id: 1,
            },
            kernels: vec![ComputeKernel {
                name: "Main".into(),
                thread_group_size: None,
            }],
            generation: 0,
        })
        .unwrap();
    native.dispatch_compute(shader, 0, [1, 1, 1]).unwrap();
}

#[test]
fn a_host_flush_calls_the_callback_only_for_work_with_a_dispatch() {
    let mut world = 0;
    let calls = AtomicU32::new(0);
    // SAFETY: `world` is writable, and the counter stays alive until the world is destroyed.
    unsafe {
        assert_eq!(disunity_world_create(&mut world).code, 0);
        let user = std::ptr::from_ref(&calls) as u64;
        assert_eq!(
            disunity_gpu_flush_register(world, Some(count), user).code,
            0
        );
    }
    with_world(world, |native| {
        native
            .record_offscreen(OffscreenWork::DisableScissor)
            .unwrap();
    });

    assert!(!gpu_dispatch_pending(world).unwrap());
    assert_eq!(flush_gpu_dispatches(world).code, 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    with_world(world, dispatch);
    assert!(gpu_dispatch_pending(world).unwrap());
    assert_eq!(flush_gpu_dispatches(world).code, 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // SAFETY: the handle is the live world created above.
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}
