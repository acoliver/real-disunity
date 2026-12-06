//! A format-neutral runtime for shader programs: stage modules, resource and constant layouts,
//! render state, pipeline caching, bind groups, draws and dispatches, recorded into frames of a
//! caller's submission authority.
//!
//! Everything at the root of this crate is described in engine terms. The `unity` module,
//! behind the default-off `unity` feature, converts Unity's serialized programs into those
//! descriptions and no other module names a Unity type.

mod arena;
mod batch;
mod bind;
pub mod binding;
mod block_transfer;
mod budget;
pub mod constants;
mod continuing;
mod create;
mod dispatch;
mod draw;
pub mod error;
mod external_group;
mod external_hold;
pub mod ids;
mod import;
pub mod layers;
pub mod layout;
pub mod material;
mod material_draw;
pub mod module;
mod nonfinite;
pub mod offscreen;
mod packet;
mod pipeline_key;
mod prepared_commands;
mod primitive;
mod program;
pub mod properties;
mod range;
mod readback;
pub mod record;
mod reflect;
pub mod registry;
mod resources;
pub mod runtime;
pub mod sampler;
mod schema;
mod set;
mod set_layout;
mod spirv;
mod spirv_rewrite;
pub mod state;
mod stats;
pub mod targets;
mod texel_buffer;
pub mod texels;
#[cfg(feature = "unity")]
pub mod unity;
pub mod variant;

/// The native guide's code blocks, compiled as doctests so the guide cannot drift from the API.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/render-program-native.md")]
pub struct NativeGuide;
