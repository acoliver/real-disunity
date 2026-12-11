//! Reading pixels back from a render texture through the ABI: the script records a request, the
//! host writes the texels and the script takes them once.
#[path = "common/frame.rs"]
mod frame;

use frame::snapshot;
use worldrunner_disunity_ffi::{abi::*, graphics::*, graphics_readback::*};
use worldrunner_world_simulation::graphics::{OffscreenWork, RenderTextureId};

fn new_world() -> u64 {
    let mut world = 0;
    unsafe { assert_eq!(disunity_world_create(&mut world).code, 0) };
    world
}

fn render_texture(world: u64) -> u64 {
    let desc = DisunityRenderTexture {
        width: 8,
        height: 4,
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

fn request(world: u64, texture: u64, rect: [u32; 4]) -> Result<u64, i32> {
    let mut id = 0;
    let result = unsafe {
        disunity_render_texture_read_pixels(
            world, texture, rect[0], rect[1], rect[2], rect[3], &mut id,
        )
    };
    if result.code == 0 {
        Ok(id)
    } else {
        Err(result.code)
    }
}

fn write(world: u64, request: u64, data: &[f32]) -> i32 {
    unsafe {
        disunity_render_texture_pixels_write(
            world,
            request,
            data.as_ptr(),
            u32::try_from(data.len()).unwrap(),
        )
    }
    .code
}

struct Visit {
    world: u64,
    count: usize,
    pixels: Vec<f32>,
}

unsafe extern "C" fn visit(context: *mut std::ffi::c_void, data: *const f32, count: u32) {
    let visit = unsafe { &mut *context.cast::<Visit>() };
    // Reenter the ABI: the answer must be detached before the visitor runs.
    let _ = snapshot(visit.world);
    visit.count += 1;
    visit
        .pixels
        .extend_from_slice(unsafe { std::slice::from_raw_parts(data, count as usize) });
}

fn take(world: u64, request: u64) -> (i32, usize, Vec<f32>) {
    let mut state = Visit {
        world,
        count: 0,
        pixels: Vec::new(),
    };
    let result = unsafe {
        disunity_render_texture_pixels_take(world, request, Some(visit), (&raw mut state).cast())
    };
    (result.code, state.count, state.pixels)
}

fn floats(count: usize) -> Vec<f32> {
    (0..count)
        .map(|i| f32::from(u16::try_from(i).unwrap()) + 0.25)
        .collect()
}

#[test]
fn a_request_returns_an_id_and_is_taken_with_its_detail() {
    let world = new_world();
    let texture = render_texture(world);
    let first = request(world, texture, [1, 2, 3, 1]).unwrap();
    let second = request(world, texture, [0, 0, 8, 4]).unwrap();
    assert!(first > 0 && second > first);

    let texture_id = RenderTextureId::from_bits(texture);
    assert_eq!(
        snapshot(world).work.as_slice(),
        [
            OffscreenWork::ReadPixels {
                request: first,
                texture: texture_id,
                x: 1,
                y: 2,
                width: 3,
                height: 1,
            },
            OffscreenWork::ReadPixels {
                request: second,
                texture: texture_id,
                x: 0,
                y: 0,
                width: 8,
                height: 4,
            },
        ]
    );
}

#[test]
fn a_rejected_request_leaves_the_id_alone_and_records_nothing() {
    let world = new_world();
    let texture = render_texture(world);
    for rect in [
        [0, 0, 0, 1],
        [0, 0, 1, 0],
        [0, 0, 9, 1],
        [7, 0, 2, 1],
        [0, 3, 1, 2],
    ] {
        assert!(request(world, texture, rect).is_err(), "{rect:?}");
    }
    assert!(request(world, texture + 1000, [0, 0, 1, 1]).is_err());
    let mut id = 55;
    let result =
        unsafe { disunity_render_texture_read_pixels(world, texture, 0, 0, 0, 1, &mut id) };
    assert_ne!(result.code, 0);
    assert_eq!(id, 55);
    let result = unsafe {
        disunity_render_texture_read_pixels(world, texture, 0, 0, 1, 1, std::ptr::null_mut())
    };
    assert_ne!(result.code, 0);
    assert!(snapshot(world).work.is_empty());
}

#[test]
fn the_host_answer_is_taken_once() {
    let world = new_world();
    let texture = render_texture(world);
    let id = request(world, texture, [0, 0, 2, 3]).unwrap();
    let pixels = floats(24);
    assert_eq!(write(world, id, &pixels), 0);
    assert_eq!(take(world, id), (0, 1, pixels));
    assert_eq!(take(world, id), (0, 0, Vec::new()));
}

#[test]
fn a_request_nobody_answered_takes_zero_floats() {
    let world = new_world();
    let texture = render_texture(world);
    let id = request(world, texture, [0, 0, 2, 2]).unwrap();
    assert_eq!(take(world, id), (0, 0, Vec::new()));
    assert_ne!(write(world, id, &floats(16)), 0);
}

#[test]
fn writes_are_checked_for_request_length_and_pointer() {
    let world = new_world();
    let texture = render_texture(world);
    let id = request(world, texture, [0, 0, 2, 2]).unwrap();
    assert_ne!(write(world, id + 1, &floats(16)), 0);
    assert_ne!(write(world, 0, &floats(16)), 0);
    assert_ne!(write(world, id, &floats(15)), 0);
    assert_ne!(write(world, id, &floats(17)), 0);
    assert_ne!(write(world, id, &[]), 0);
    let null = unsafe { disunity_render_texture_pixels_write(world, id, std::ptr::null(), 16) };
    assert_ne!(null.code, 0);
    assert_eq!(write(world, id, &floats(16)), 0);
}

#[test]
fn a_take_without_a_visitor_is_refused_and_keeps_the_answer() {
    let world = new_world();
    let texture = render_texture(world);
    let id = request(world, texture, [0, 0, 1, 1]).unwrap();
    assert_eq!(write(world, id, &floats(4)), 0);
    let result =
        unsafe { disunity_render_texture_pixels_take(world, id, None, std::ptr::null_mut()) };
    assert_ne!(result.code, 0);
    assert_eq!(take(world, id), (0, 1, floats(4)));
}
