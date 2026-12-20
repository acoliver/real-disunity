//! Object materials on the program runtime, slice 2 of issue 450.
//!
//! Every object pass draws lit objects, foliage and impostors through [`program`] and
//! [`prepared`]: the forward passes (plain, velocity, SSAO, reflection and the shadow receivers
//! of each), the metadata prepass, the capture term replays and the shadow casters.
//! Celestial meshes (`sky::meshes`) still draw with fixed pipelines of their own.

mod blend;
mod casting;
mod declared_layout;
mod game_material;
// The composer has no production caller until the digest composes recorded contexts; the tests
// use it.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) mod compose;
pub(crate) mod contexts;
pub(crate) mod layout;
pub(crate) mod prepared;
pub(crate) mod program;
pub(crate) mod skin_source;

#[cfg(test)]
mod capture_tests;
#[cfg(test)]
pub(crate) mod cost_tests;
#[cfg(test)]
mod program_tests;

pub use game_material::{GameMaterialProgram, GameMaterialPrograms};
pub use prepared::GameProgramError as GameMaterialProgramError;
