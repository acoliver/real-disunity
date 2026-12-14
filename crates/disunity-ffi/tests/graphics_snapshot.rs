//! The graphics snapshot through the ABI: a size query never drains, a copy hands the records out
//! once, and a buffer that is too small leaves them where they are.
use worldrunner_disunity_ffi::{
    abi::*, compute::*, graphics::*, graphics_offscreen::*, graphics_snapshot::*, scheduling::*,
};
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork, snapshot_wire};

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

fn query(world: u64) -> u32 {
    let mut length = u32::MAX;
    unsafe {
        let result = disunity_graphics_snapshot(world, 0, std::ptr::null_mut(), 0, &mut length);
        assert_eq!(result.code, 0);
    }
    length
}

fn copy(world: u64, capacity: u32) -> (DisunityResult, Vec<u8>, u32) {
    let mut bytes = vec![0_u8; capacity as usize];
    let mut length = u32::MAX;
    let result =
        unsafe { disunity_graphics_snapshot(world, 0, bytes.as_mut_ptr(), capacity, &mut length) };
    (result, bytes, length)
}

/// Asks for the size, then copies the snapshot out and decodes it.
fn snapshot(world: u64) -> GraphicsSnapshot {
    let length = query(world);
    let (result, bytes, written) = copy(world, length);
    assert_eq!(result.code, 0);
    assert_eq!(written, length);
    snapshot_wire::decode(&bytes).unwrap()
}

fn section_tags(bytes: &[u8]) -> Vec<[u8; 4]> {
    assert_eq!(&bytes[..4], b"DGSN");
    assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 31);
    let mut cursor = 12;
    let mut tags = Vec::new();
    while cursor < bytes.len() {
        let tag = bytes[cursor..cursor + 4].try_into().unwrap();
        let length =
            u32::from_le_bytes(bytes[cursor + 6..cursor + 10].try_into().unwrap()) as usize;
        tags.push(tag);
        cursor += 10 + length;
    }
    tags
}

fn assert_core_sections(bytes: &[u8]) {
    let tags = section_tags(bytes);
    for tag in [
        *b"WORK", *b"SHDR", *b"MATL", *b"RTEX", *b"GLOB", *b"ENVR", *b"CAMR", *b"LGHT", *b"REND",
        *b"SETS", *b"CNVS", *b"CSHD", *b"CBUF",
    ] {
        assert!(tags.contains(&tag), "missing section {tag:?}");
    }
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
fn a_size_query_then_a_copy_returns_the_records_once() {
    let world = new_world();
    let target = render_texture(world);
    blit(world, target, 1);
    blit(world, target, -1);
    let first = query(world);
    assert_eq!(
        query(world),
        first,
        "asking again does not drain or change the size"
    );
    let (result, bytes, written) = copy(world, first);
    assert_eq!((result.code, written), (0, first));
    let taken = snapshot_wire::decode(&bytes).unwrap();
    assert_core_sections(&bytes);
    assert_eq!(passes(&taken), [1, -1]);
    assert_eq!(taken.render_textures.len(), 1);
    assert!(
        snapshot(world).work.is_empty(),
        "a second snapshot has no records"
    );
}

#[test]
fn a_world_without_work_has_a_snapshot_with_no_records_that_lists_its_render_textures() {
    let world = new_world();
    render_texture(world);
    let idle = snapshot(world);
    let idle_bytes = copy(world, query(world)).1;
    assert_core_sections(&idle_bytes);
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
    assert_eq!(snapshot(world), idle);
}

#[test]
fn a_buffer_that_is_too_small_fails_without_draining() {
    let world = new_world();
    let target = render_texture(world);
    blit(world, target, 3);
    let length = query(world);
    let (result, bytes, written) = copy(world, length - 1);
    assert_ne!(result.code, 0);
    assert_eq!(
        written, length,
        "the failed call still reports the size that is needed"
    );
    assert!(bytes.iter().all(|byte| *byte == 0), "nothing was copied");
    assert_eq!(passes(&snapshot(world)), [3], "the records are still there");
    assert!(snapshot(world).work.is_empty());
}

#[test]
fn work_recorded_after_a_query_comes_with_the_next_snapshot() {
    let world = new_world();
    let target = render_texture(world);
    blit(world, target, 1);
    query(world);
    blit(world, target, 2);
    let first = copy(world, query(world)).1;
    assert_eq!(passes(&snapshot_wire::decode(&first).unwrap()), [1]);
    assert_eq!(
        passes(&snapshot(world)),
        [2],
        "no record is lost or repeated"
    );
    assert!(snapshot(world).work.is_empty());
}

#[test]
fn a_snapshot_nobody_copied_is_dropped_when_the_world_advances() {
    let world = new_world();
    let target = render_texture(world);
    blit(world, target, 1);
    query(world);
    let mut advance = DisunityAdvance::default();
    unsafe { assert_eq!(disunity_world_advance(world, 0, 1, &mut advance).code, 0) };
    assert!(snapshot(world).work.is_empty());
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
    let taken = snapshot(world);
    assert_eq!(taken.work.len(), 1);
    assert_eq!(taken.compute_shaders.len(), 1);
    assert_eq!(taken.compute_buffers.len(), 1);
    let buffer = taken.compute_buffers.values().next().unwrap();
    assert_eq!(buffer.contents.len(), 16);
}

#[test]
fn bad_arguments_are_refused_and_drain_nothing() {
    let world = new_world();
    let target = render_texture(world);
    blit(world, target, 1);
    let mut length = 0;
    unsafe {
        assert_ne!(
            disunity_graphics_snapshot(world, 0, std::ptr::null_mut(), 0, std::ptr::null_mut())
                .code,
            0
        );
        assert_ne!(
            disunity_graphics_snapshot(world, 0, std::ptr::null_mut(), 8, &mut length).code,
            0
        );
        assert_ne!(
            disunity_graphics_snapshot(world + 1000, 0, std::ptr::null_mut(), 0, &mut length).code,
            0
        );
    }
    assert_eq!(passes(&snapshot(world)), [1]);
}

/// Runs each step in two worlds and checks, after every step, that the typed take of one equals the
/// full bytes of the other: the in-process value describes the frame the byte path would have sent.
fn assert_typed_take_matches_bytes(steps: &[fn(u64)]) {
    let (typed, bytes) = (new_world(), new_world());
    for step in steps {
        step(typed);
        step(bytes);
        let taken = take_graphics_snapshot(typed).unwrap();
        assert_eq!(taken, snapshot(bytes));
    }
}

fn blit_into_new_target(world: u64, pass: i32) {
    let target = render_texture(world);
    blit(world, target, pass);
}

#[test]
fn the_typed_take_equals_the_decoded_bytes_of_the_same_scene_after_each_change() {
    let steps: [fn(u64); 5] = [
        |world| blit_into_new_target(world, 1),
        |world| blit_into_new_target(world, -1),
        |world| {
            render_texture(world);
        },
        dispatch_with_buffer,
        |_| {},
    ];
    assert_typed_take_matches_bytes(&steps);
}

#[test]
fn the_typed_take_drains_the_records_once_as_the_byte_path_does() {
    let world = new_world();
    let target = render_texture(world);
    blit(world, target, 1);
    assert_eq!(passes(&take_graphics_snapshot(world).unwrap()), [1]);
    assert!(take_graphics_snapshot(world).unwrap().work.is_empty());
    assert!(snapshot(world).work.is_empty());
}

#[test]
fn records_split_between_a_typed_take_and_a_pending_size_query_are_each_delivered_once() {
    let world = new_world();
    let target = render_texture(world);
    blit(world, target, 1);
    let length = query(world);
    blit(world, target, 2);
    assert_eq!(passes(&take_graphics_snapshot(world).unwrap()), [2]);
    let (result, bytes, written) = copy(world, length);
    assert_eq!((result.code, written), (0, length));
    assert_eq!(passes(&snapshot_wire::decode(&bytes).unwrap()), [1]);
    assert!(snapshot(world).work.is_empty());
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
    let mut length = 0;
    let abi = unsafe { disunity_graphics_snapshot(stale, 0, std::ptr::null_mut(), 0, &mut length) };
    assert_ne!(abi.code, 0, "the ABI refuses the same handle");
    assert_eq!(passes(&take_graphics_snapshot(world).unwrap()), [1]);
}
