//! The serialized bytes of a `Cubemap`.

use worldrunner_unity_serialized::write::ObjectWriter;

/// The size, `TextureFormat`, mip levels and byte size of the faces of a cube.
#[derive(Clone, Copy)]
pub struct Shape {
    pub side: i32,
    pub format: i32,
    pub mips: i32,
    pub complete: u32,
}

/// 2x2 faces in `TextureFormat` 4 with one mip level.
pub const RGBA32_2X2: Shape = Shape {
    side: 2,
    format: 4,
    mips: 1,
    complete: 16,
};

/// A cube of 2x2 faces in `TextureFormat` 4 with one mip level and `images` faces, whose pixels
/// are `pixels`.
pub fn cube(name: &str, images: i32, pixels: &[u8]) -> Vec<u8> {
    cube_of(name, images, RGBA32_2X2, pixels)
}

/// A cube of the faces `shape` describes and `images` of them, whose pixels are `pixels`.
pub fn cube_of(name: &str, images: i32, shape: Shape, pixels: &[u8]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string(name).unwrap().u8(1).align();
    w.i32(shape.side)
        .i32(shape.side)
        .u32(shape.complete)
        .i32(0)
        .i32(shape.format)
        .i32(shape.mips);
    w.u8(1)
        .u8(0)
        .u8(0)
        .align()
        .string("")
        .unwrap()
        .u8(0)
        .align()
        .i32(0);
    w.i32(images)
        .i32(2)
        .i32(2)
        .i32(8)
        .f32(0.5)
        .i32(1)
        .i32(1)
        .i32(1);
    w.i32(0).i32(1).byte_array(&[]).unwrap();
    w.byte_array(pixels).unwrap();
    w.u64(0).u32(0).string("").unwrap().align();
    w.i32(0);
    w.finish()
}
