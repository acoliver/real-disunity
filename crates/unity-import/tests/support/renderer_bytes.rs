//! Serialized game objects, transforms and renderers for tests.

use worldrunner_unity_serialized::{object::PPtr, write::ObjectWriter};

#[path = "renderer_prefix.rs"]
mod renderer_prefix;
use renderer_prefix::write_renderer;
pub use renderer_prefix::{Settings, distinct};

fn ptr(file_id: i32, path_id: i64) -> PPtr {
    PPtr { file_id, path_id }
}

pub fn game_object(name: &str, components: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptrs(components).unwrap().u32(0).string(name).unwrap();
    w.u16(0).u8(1);
    w.finish()
}

pub fn transform(game_object: i64, father: PPtr, children: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, game_object)).floats(&[0.0, 0.0, 0.0, 1.0]);
    w.floats(&[0.0; 3]).floats(&[1.0; 3]);
    w.pptrs(children).unwrap().pptr(father);
    w.finish()
}

pub fn filter_bytes(owner: i64, mesh: PPtr) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, owner)).pptr(mesh);
    w.finish()
}

pub fn mesh_renderer_bytes(owner: i64, s: &Settings, materials: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    write_renderer(&mut w, owner, s, materials);
    w.pptr(ptr(0, 0)).pptr(ptr(0, 0));
    w.finish()
}

/// The bones a skinned renderer names: its bone transforms and its root bone, null for none.
pub struct Rig<'a> {
    pub bones: &'a [PPtr],
    pub root_bone: PPtr,
}

impl Default for Rig<'_> {
    fn default() -> Self {
        Self {
            bones: &[],
            root_bone: ptr(0, 0),
        }
    }
}

pub fn skinned_bytes(
    owner: i64,
    s: &Settings,
    mesh: PPtr,
    materials: &[PPtr],
    rig: &Rig,
) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    write_renderer(&mut w, owner, s, materials);
    w.i32(4).u8(1).u8(0).align().pptr(mesh);
    w.pptrs(rig.bones).unwrap();
    w.i32(0).pptr(rig.root_bone);
    w.floats(&[0.0; 6]).u8(0).align();
    w.finish()
}
