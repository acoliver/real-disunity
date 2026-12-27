//! Behavior of the program crate through its public interface.

mod arena;
mod budget;
mod common;
mod compute;
mod compute_kernel;
mod constants;
mod conventions;
mod drawn_state;
mod fixtures;
mod frames;
mod layout;
mod module;
mod offscreen;
mod ownership;
mod packet;
mod pass;
mod patch;
mod player_constants;
mod player_layout;
mod player_struct_block;
mod player_structs;
mod ranges;
mod read_texture;
mod reflected_layout;
mod release_race;
mod rig;
mod runtime_census;
mod state;
mod storage_images;
mod surface;

mod texel_buffer;
mod variant_required_group;
mod variant_state_mask;
