//! Pathless GPU rendering for validated, wholly owned scenes.
//!
//! Static content arrives through [`RenderScene`]; runtime sprite and UI quads
//! arrive through [`dynamic`]. Both use the same resident scene and pipelines.
//! Geometry, textures, materials, terrain, and effects are pathless inputs; the renderer has no
//! asset resolver, package reader, filesystem input, or content adapter.
//!
//! [`RenderScene`]: worldrunner_render_plan::RenderScene

pub mod compositor;
mod contours;
mod foliage_bend;
mod frame_hold;
pub use contours::ContourStatistics;
pub use post::settings as post_settings;
pub mod device;
pub mod draw;
pub mod dynamic;
pub mod frame;
pub mod geometry;
mod instances;
pub mod light_clusters;
mod object;
pub use object::{
    FrameConstantBlock, GameConstantsFault, GameCullMode, GameImportSource, GameMaterialImports,
    GameMaterialInputUpdate, GameMaterialProgram, GameMaterialProgramError, GameMaterialPrograms,
    GameStageSources, GroupData, GroupDraw, GroupId, InstanceGroup, InstanceStreams, RecordField,
    RecordStream, Winding,
};
pub mod offscreen;
pub mod pipeline;
pub mod renderer;
mod sampling;
mod scene_metadata;
pub mod shader;
pub mod shadows;
mod skinning;
mod ssao;
mod ssr;
pub mod terrain;
pub mod terrain_uniform;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod texture;
pub mod upload;
mod velocity;
pub mod view;
pub mod water;

/// GPU API types used by scene construction and capture.
pub use wgpu;

pub use view::{CameraPose, OrthographicLens, SceneView, ViewError, Viewport};

#[cfg(test)]
mod light_clusters_tests;
#[cfg(test)]
mod lit_model_tests;
#[cfg(test)]
mod msaa_tests;
mod post;
mod post_bloom;
#[cfg(test)]
mod post_bloom_tests;
#[cfg(test)]
mod post_fxaa_tests;
#[cfg(test)]
mod post_smaa_tests;
#[cfg(test)]
mod post_taa_tests;
#[cfg(test)]
mod quality_metrics;
#[cfg(test)]
mod tolerance_tests;

pub mod simulation;
pub mod sky;

#[cfg(test)]
mod blend_work_tests;
