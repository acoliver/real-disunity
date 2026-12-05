//! Synthetic class-212 renderer and the material it can name.

#[path = "renderer_prefix.rs"]
mod renderer_prefix;

use worldrunner_unity_serialized::{object::PPtr, write::ObjectWriter};

pub fn sprite_renderer(owner: i64, sprite: PPtr, materials: &[PPtr], draw_mode: i32) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    let mut settings = renderer_prefix::distinct();
    settings.sorting_layer_id = -123;
    renderer_prefix::write_renderer(&mut w, owner, &settings, materials);
    w.pptr(sprite).floats(&[0.25, 0.5, 0.75, 1.0]);
    w.u8(1).u8(1).align().i32(draw_mode);
    w.floats(&[2.0, 3.0]).f32(0.5).i32(0).u8(1).align().i32(0);
    w.finish()
}

pub fn material() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string("Crest Ink").unwrap().pptr(PPtr {
        file_id: 0,
        path_id: 0,
    });
    w.i32(0).i32(0).u32(0).u8(0).u8(0).align().i32(3100);
    for _ in 0..7 {
        w.i32(0);
    }
    w.finish()
}
