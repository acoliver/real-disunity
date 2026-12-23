//! Reads the world's frame through the linked Rust host's typed take.
use worldrunner_disunity_ffi::graphics_snapshot::take_graphics_snapshot;
use worldrunner_world_simulation::graphics::GraphicsSnapshot;

/// Drains the frame into a typed snapshot.
pub fn snapshot(world: u64) -> GraphicsSnapshot {
    take_graphics_snapshot(world).unwrap()
}
