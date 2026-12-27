//! Object materials on the program runtime, slice 2 of issue 450.
//!
//! Every object pass draws lit objects, foliage and impostors through [`program`] and
//! [`prepared`]: the forward passes (plain, velocity, SSAO, reflection and the shadow receivers
//! of each), the metadata prepass, the capture term replays and the shadow casters.
//! Celestial meshes (`sky::meshes`) still draw with fixed pipelines of their own.

mod blend;
mod casting;
pub(crate) mod contexts;
pub(crate) mod declared_layout;
pub(crate) mod game_material;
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

pub use game_material::{
    FrameConstantBlock, GameCullMode, GameImportSource, GameMaterialImports,
    GameMaterialInputUpdate, GameMaterialProgram, GameMaterialPrograms, GameStageSources,
    GroupData, GroupDraw, GroupId, InstanceGroup, InstanceStreams, RecordField, RecordStream,
    Winding,
};
pub use prepared::{
    ConstantsFault as GameConstantsFault, GameProgramError as GameMaterialProgramError,
};
