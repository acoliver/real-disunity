//! ABI session ownership and transport over the typed native simulation world.

pub mod abi;
#[cfg(test)]
mod allocation;
pub mod animation;
pub mod assets;
mod bindings;
pub mod buffers;
#[cfg(test)]
mod callback_tests;
pub mod callbacks;
pub mod camera;
pub mod camera_data;
pub mod camera_layers;
pub mod canvas;
pub mod canvas_geometry;
pub mod canvas_group;
pub mod canvas_renderer;
pub mod cloning;
#[cfg(test)]
mod cloning_tests;
mod commands;
#[cfg(test)]
mod component_destroy_tests;
pub mod compute;
pub mod construction;
#[cfg(test)]
mod construction_tests;
pub mod environment;
pub mod errors;
pub mod exports;
pub mod faces;
pub mod gpu_flush;
pub mod graphics;
pub mod graphics_batch;
pub mod graphics_commands;
pub mod graphics_context;
pub mod graphics_offscreen;
pub mod graphics_properties;
pub mod graphics_readback;
pub mod graphics_renderer_lists;
pub mod graphics_snapshot;
pub mod hierarchy;
pub mod input;
pub mod input_axes;
pub mod input_text;
#[cfg(test)]
mod job_tests;
pub mod jobs;
pub mod light;
pub mod mesh_channels;
pub mod mesh_renderer;
#[cfg(test)]
mod mesh_renderer_skin_tests;
pub mod meshes;
pub mod object_api;
mod object_ids;
pub mod physics;
#[cfg(test)]
mod physics_material_tests;
pub mod physics_materials;
#[cfg(test)]
mod physics_tests;
pub mod presentation;
pub mod presentation_camera;
mod presentation_decide;
pub mod presentation_lights;
pub mod presentation_profile;
#[cfg(test)]
mod presentation_revisions_tests;
pub mod presentation_ui;
mod profile;
pub mod scheduling;
pub mod script_messages;
pub mod shadow_gather;
pub mod shadows;
pub mod signal_stack;
pub mod sorting_group;
pub mod sprites;
mod store;
#[cfg(feature = "test-support")]
pub mod test_support;
#[cfg(test)]
mod text_input_tests;
pub mod text_style;
#[cfg(test)]
mod texture_tests;
pub mod textures;
pub mod tilemap;
#[cfg(test)]
mod time_input_tests;
pub mod ui;
mod views;

/// Every ABI record and the error reasons under one flat name, generated from the ABI sources.
/// A host that calls the exports directly names the records through this module.
pub mod records {
    include!(concat!(env!("OUT_DIR"), "/records.g.rs"));
}

pub use abi::{DISUNITY_ABI_VERSION, DisunityResult, abi_revision, result_code};
pub use exports::pinned_export_count;
pub use store::{store_statistics, with_native_world};
pub use views::{DisunityObject, DisunityWorld, export_object_states, with_world};

use commands::submit_commands;
use store::{create_object, create_world, destroy_object, destroy_world, lock_store, record_error};

/// Maximum commands accepted by a single foreign submission.
pub const MAX_COMMANDS_PER_SUBMIT: u32 = 1 << 20;

pub mod command_kind {
    pub const SET_POSITION: u32 = 0;
    pub const SET_ROTATION_Y: u32 = 1;
    pub const SET_MATERIAL_SLOT: u32 = 2;
}

/// A blittable frame intent: `object` is the target handle, `kind` selects the
/// operation, and `x`/`y`/`z` carry the operands. `SET_POSITION` uses all
/// three; `SET_ROTATION_Y` and `SET_MATERIAL_SLOT` use `x` (slots stay exact
/// because they are small integers).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisunityCommand {
    pub object: u64,
    pub kind: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// A blittable snapshot of one live object, for bulk extraction by a host
/// renderer. Batched like the command buffer: one call, no per-object FFI.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisunityObjectState {
    pub object: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub rotation_y_radians: f32,
    pub material_slot: u32,
}

#[cfg(test)]
mod generated_layouts {
    include!(concat!(env!("OUT_DIR"), "/NativeLayouts.g.rs"));
}
