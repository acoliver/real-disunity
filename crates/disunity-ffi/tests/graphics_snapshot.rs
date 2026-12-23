//! The linked Rust graphics take reads resources and drains recorded work once, in order.
use worldrunner_disunity_ffi::{
    abi::*, compute::*, graphics::*, graphics_offscreen::*,
    graphics_snapshot::take_graphics_snapshot,
};
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork};

fn new_world() -> u64 {
    let mut world = 0;
    unsafe { assert_eq!(disunity_world_create(&mut world).code, 0) };
    world
}

fn render_texture(world: u64) -> u64 {
    let desc = DisunityRenderTexture {
        width: 8,
        height: 8,
        format: 8,
        mip_count: 1,
        filter: 1,
        aniso_level: 1,
        dimension: 2,
        volume_depth: 1,
        ..Default::default()
    };
    let mut id = 0;
    unsafe {
        assert_eq!(
            disunity_render_texture_create(world, &desc, &mut id).code,
            0
        )
    };
    id
}

/// Records a blit with the given pass into `target`.
fn blit(world: u64, target: u64, pass: i32) {
    let record = DisunityOffscreenWork {
        kind: 1,
        target,
        pass,
        ..Default::default()
    };
    unsafe { assert_eq!(disunity_offscreen_record(world, &record).code, 0) };
}

fn passes(snapshot: &GraphicsSnapshot) -> Vec<i32> {
    snapshot
        .work
        .iter()
        .map(|record| match record {
            OffscreenWork::Blit { pass, .. } => *pass,
            other => panic!("unexpected {other:?}"),
        })
        .collect()
}

#[test]
fn a_typed_take_drains_the_records_once_in_call_order() {
    let world = new_world();
    let target = render_texture(world);
    blit(world, target, 1);
    blit(world, target, -1);
    let taken = take_graphics_snapshot(world).unwrap();
    assert_eq!(passes(&taken), [1, -1]);
    assert_eq!(taken.render_textures.len(), 1);
    assert!(take_graphics_snapshot(world).unwrap().work.is_empty());
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn a_world_without_work_has_a_snapshot_with_no_records_that_lists_its_render_textures() {
    let world = new_world();
    render_texture(world);
    let idle = take_graphics_snapshot(world).unwrap();
    assert_eq!(
        GraphicsSnapshot {
            render_textures: Default::default(),
            ..idle.clone()
        },
        GraphicsSnapshot::default()
    );
    assert_eq!(
        idle.render_textures.len(),
        1,
        "the host retains what the world holds"
    );
    assert_eq!(take_graphics_snapshot(world).unwrap(), idle);
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

/// A compute shader with one kernel and a buffer bound to it, and a dispatch recorded.
fn dispatch_with_buffer(world: u64) {
    let blob = "Readbackresources.assetsRead";
    let desc = DisunityComputeShaderDesc {
        path_id: 8167,
        name_length: 8,
        file_length: 16,
        kernel_count: 1,
    };
    let kernels = [DisunityComputeKernel {
        name_offset: 24,
        name_length: 4,
        size_x: 8,
        size_y: 8,
        size_z: 1,
    }];
    let buffer_desc = DisunityComputeBufferDesc {
        count: 4,
        stride: 4,
        kind: 0,
    };
    let (mut shader, mut buffer) = (0, 0);
    let name = "_Output";
    unsafe {
        let blob_length = u32::try_from(blob.len()).unwrap();
        let made = disunity_compute_shader_create(
            world,
            &desc,
            blob.as_ptr(),
            blob_length,
            kernels.as_ptr(),
            &mut shader,
        );
        assert_eq!(made.code, 0);
        let made = disunity_compute_buffer_create(world, &buffer_desc, &mut buffer);
        assert_eq!(made.code, 0);
        let name_length = u32::try_from(name.len()).unwrap();
        let bound =
            disunity_compute_buffer_bind(world, shader, 0, name.as_ptr(), name_length, buffer);
        assert_eq!(bound.code, 0);
        assert_eq!(disunity_compute_dispatch(world, shader, 0, 2, 1, 1).code, 0);
    }
}

#[test]
fn the_snapshot_carries_a_dispatch_with_its_shader_and_buffers() {
    let world = new_world();
    dispatch_with_buffer(world);
    let taken = take_graphics_snapshot(world).unwrap();
    assert_eq!(taken.work.len(), 1);
    assert_eq!(taken.compute_shaders.len(), 1);
    assert_eq!(taken.compute_buffers.len(), 1);
    let buffer = taken.compute_buffers.values().next().unwrap();
    assert_eq!(buffer.contents.len(), 16);
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn a_typed_take_of_an_unknown_or_destroyed_world_is_refused_and_drains_nothing() {
    let world = new_world();
    let target = render_texture(world);
    blit(world, target, 1);
    assert!(take_graphics_snapshot(world + 1000).is_err());
    let stale = new_world();
    unsafe { assert_eq!(disunity_world_destroy(stale).code, 0) };
    let error = take_graphics_snapshot(stale).unwrap_err();
    assert_eq!(error.to_string(), "world handle is stale");
    assert_eq!(passes(&take_graphics_snapshot(world).unwrap()), [1]);
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}
