use super::{
    GameBuffer, GameBufferUsage, GameLevel, GameResourceError, GameResources, GameSampler,
    GameTexture,
};
use crate::compositor::game::level_import::{LevelAccess, import_level};
use std::ops::Range;
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{Import, ImportedIndices, ImportedVertexInput};

impl GameResources {
    /// The whole buffer for the binding sourced from `semantic`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle.
    pub fn import_buffer(
        &self,
        semantic: EngineSemantic,
        buffer: GameBuffer,
    ) -> Result<Import, GameResourceError> {
        let store = self.store.read();
        let declared = self.buffer(&store, buffer)?;
        Ok(Import::buffer(semantic, (*declared.buffer).clone()))
    }

    /// The texture, through its declared view, for the binding sourced from `semantic`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle.
    pub fn import_texture(
        &self,
        semantic: EngineSemantic,
        texture: GameTexture,
    ) -> Result<Import, GameResourceError> {
        let store = self.store.read();
        let declared = self.texture(&store, texture)?;
        Ok(Import::texture_view(
            semantic,
            wgpu::Texture::clone(&declared.texture),
            declared.view.clone(),
            declared.dimension,
        ))
    }

    /// Level `level.mip` of layer `level.layer` of a declared texture as a 2D view of exactly
    /// that level, for the binding sourced from `semantic`: a `texture_2d` the shader samples
    /// or loads at its level 0. [`GameTargets::import_level`](super::GameTargets::import_level)
    /// does the same for a target.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle, and
    /// [`GameResourceError::Import`], naming the texture, for a 3D texture, a mip or layer
    /// outside the texture, or a texture without the usage `access` needs: a declared texture
    /// is sampled, never a storage image.
    pub fn import_texture_level(
        &self,
        semantic: EngineSemantic,
        texture: GameTexture,
        level: GameLevel,
        access: LevelAccess,
    ) -> Result<Import, GameResourceError> {
        let store = self.store.read();
        let declared = self.texture(&store, texture)?;
        import_level(
            &declared.label,
            &declared.texture,
            semantic,
            level,
            access,
            wgpu::TextureViewDimension::D2,
        )
    }

    /// The sampler for the binding sourced from `semantic`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle.
    pub fn import_sampler(
        &self,
        semantic: EngineSemantic,
        sampler: GameSampler,
    ) -> Result<Import, GameResourceError> {
        let store = self.store.read();
        let declared = store
            .samplers
            .get(self.slot(sampler.store, sampler.index, GameSampler::KIND)?)
            .ok_or(GameResourceError::Foreign(GameSampler::KIND))?;
        Ok(Import::sampler(semantic, declared.clone()))
    }

    /// A vertex buffer as a draw reads it: `stride` bytes a step, feeding `attributes`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle and
    /// [`GameResourceError::Usage`] for a buffer not declared as vertex data.
    pub fn vertex_input(
        &self,
        buffer: GameBuffer,
        stride: u64,
        step: wgpu::VertexStepMode,
        attributes: Vec<wgpu::VertexAttribute>,
    ) -> Result<ImportedVertexInput, GameResourceError> {
        let store = self.store.read();
        let declared = self.buffer_as(&store, buffer, GameBufferUsage::Vertex)?;
        Ok(ImportedVertexInput {
            buffer: (*declared.buffer).clone(),
            stride,
            step,
            attributes,
        })
    }

    /// The indices `range` of an index buffer, of `format`.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's handle and
    /// [`GameResourceError::Usage`] for a buffer not declared as indices. A range past the
    /// buffer is the draw's to refuse.
    pub fn indices(
        &self,
        buffer: GameBuffer,
        format: wgpu::IndexFormat,
        range: Range<u32>,
    ) -> Result<ImportedIndices, GameResourceError> {
        let store = self.store.read();
        let declared = self.buffer_as(&store, buffer, GameBufferUsage::Index)?;
        Ok(ImportedIndices {
            buffer: (*declared.buffer).clone(),
            format,
            first: range.start,
            count: range.end.saturating_sub(range.start),
            base_vertex: 0,
        })
    }
}
