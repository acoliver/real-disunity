//! Placeholder surface for test-first streamed chunk draw coverage.
use super::resources::GameResources;
use crate::draw::TerrainChunkDraw;
use crate::wgpu;
use worldrunner_render_post::{FrameError, PassEntry, PrepareContext};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{ExternalSet, GraphicsProgram, Import};
use worldrunner_render_program::state::RenderState;

/// Placeholder API for cached streamed terrain chunk draws.
pub struct GameChunkDraws;

impl GameChunkDraws {
    /// Constructs the public chunk draw API surface.
    pub fn new(
        _: &'static str,
        _: GameResources,
        _: GraphicsProgram,
        _: Vec<wgpu::VertexAttribute>,
        _: ExternalSet,
        _: Vec<Import>,
    ) -> Result<Self, FrameError> {
        Ok(Self)
    }

    /// Declares textures sampled by the draw.
    pub fn reading(
        self,
        _: Vec<(EngineSemantic, worldrunner_render_post::ResourceRef)>,
    ) -> Result<Self, FrameError> {
        Ok(self)
    }

    /// Placeholder preparation returns no draws until the test-first run is complete.
    pub fn prepare(
        &mut self,
        _: &PrepareContext<'_>,
        _: PassEntry,
        _: &RenderState,
        _: &[Import],
        _: &[TerrainChunkDraw],
    ) -> Result<Vec<super::prepared_draw::ReadyDraw>, FrameError> {
        Ok(Vec::new())
    }
}
