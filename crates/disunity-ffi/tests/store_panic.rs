//! A panic that a host catches while it reads a world ends that world, and the library stays usable.
//! The store is global to the process, so this file holds a single test.
use std::panic::catch_unwind;

use worldrunner_disunity_ffi::abi::{disunity_world_create, disunity_world_destroy};
use worldrunner_disunity_ffi::{result_code, store_statistics, with_native_world};

fn make_world() -> u64 {
    let mut world = 0;
    // SAFETY: `world` is a local u64, writable for the whole call.
    let result = unsafe { disunity_world_create(&mut world) };
    assert_eq!(result.code, result_code::OK);
    world
}

fn destroy_world(world: u64) -> i32 {
    // SAFETY: the call takes a handle by value and refuses one that names no live world. No other
    // thread uses the world.
    unsafe { disunity_world_destroy(world) }.code
}

#[test]
fn a_caught_panic_ends_the_open_worlds_and_later_calls_work() {
    let world = make_world();
    let caught = catch_unwind(|| with_native_world(world, |_| panic!("the host's reader failed")));
    assert!(caught.is_err());

    let error = with_native_world(world, |_| ()).expect_err("the world ended with the panic");
    assert!(error.to_string().contains("panic"), "{error}");
    assert_ne!(destroy_world(world), result_code::OK);
    assert_eq!(store_statistics().0, 0);

    let next = make_world();
    assert_ne!(next, world);
    with_native_world(next, |_| ()).expect("a new world is usable");
    assert_eq!(destroy_world(next), result_code::OK);
}
