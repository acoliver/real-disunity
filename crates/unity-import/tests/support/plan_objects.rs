//! Object bytes shared by the player scene plan tests.

use worldrunner_unity_serialized::{ClassId, object::PPtr, write::ObjectWriter};

use super::player_file::ptr;

pub const TYPES: [ClassId; 11] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::MONO_BEHAVIOUR,
    ClassId::MONO_SCRIPT,
    ClassId::LIGHT,
    ClassId::TAG_MANAGER,
    ClassId::CAMERA,
    ClassId::AUDIO_LISTENER,
    ClassId::CANVAS_GROUP,
    ClassId::CANVAS_RENDERER,
    ClassId::RENDER_TEXTURE,
];

pub fn game_object(name: &str, tag: u16, components: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptrs(components)
        .unwrap()
        .u32(8)
        .string(name)
        .unwrap()
        .u16(tag)
        .u8(1);
    w.finish()
}

pub fn transform(game_object: i64, father: PPtr, children: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, game_object)).floats(&[0.0, 0.0, 0.0, 1.0]);
    w.floats(&[1.0, 2.0, 3.0]).floats(&[1.0; 3]);
    w.pptrs(children).unwrap().pptr(father);
    w.finish()
}

/// A light with the given kind and shadow mode; a spot of 30 and 20 degrees, cookie size
/// 4 by 4, color temperature 5000 K, baked.
pub fn light_bytes(kind: i32, shadows: i32, cookie: PPtr, flare: PPtr) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 0))
        .u8(1)
        .align()
        .i32(kind)
        .floats(&[1.0, 0.5, 0.25, 1.0]);
    w.floats(&[2.0, 12.0, 30.0, 20.0]).floats(&[4.0, 4.0]);
    w.i32(shadows)
        .i32(-1)
        .i32(512)
        .floats(&[0.75, 0.0625, 0.5, 0.25]);
    w.floats(&[0.0; 16]).u8(0).align();
    w.pptr(cookie).u8(0).align();
    w.i32(-1).i32(0).i32(2).i32(0).u8(0).align();
    w.pptr(flare)
        .i32(0)
        .u32(0xff)
        .u32(3)
        .i32(2)
        .i32(0)
        .floats(&[1.0, 1.0])
        .f32(1.5);
    w.f32(5_000.0)
        .u8(1)
        .align()
        .floats(&[0.0; 4])
        .bytes(&[0, 0, 0])
        .align();
    w.i32(0).f32(1.0).u8(0).align();
    w.finish()
}
