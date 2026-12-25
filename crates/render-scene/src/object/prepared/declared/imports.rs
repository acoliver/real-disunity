use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{Import, ImportTable, ImportedResource, ImportedTexture};

use super::GameProgramError;
use crate::object::{GameImportSource, GameMaterialProgram};

/// The set-1 tables of `program`, with each declared import resolved for its material.
/// Resident resources are lent by handle, so resolution uploads nothing.
pub(super) fn resolved_tables(
    program: &GameMaterialProgram,
    textures: &[wgpu::Texture],
) -> Result<BTreeMap<usize, Arc<ImportTable>>, GameProgramError> {
    let mut tables = program.materials.clone();
    for (&material, declared) in &program.imports {
        let table = tables.entry(material).or_default();
        for (semantic, source) in declared.iter() {
            table.insert(Import {
                semantic: semantic.clone(),
                resource: resolve_import(semantic, *source, textures)?,
            });
        }
    }
    Ok(tables
        .into_iter()
        .map(|(material, table)| (material, Arc::new(table)))
        .collect())
}

fn resolve_import(
    semantic: &EngineSemantic,
    source: GameImportSource,
    textures: &[wgpu::Texture],
) -> Result<ImportedResource, GameProgramError> {
    let GameImportSource::ResidentTexture(handle) = source;
    let texture = textures.get(handle.raw() as usize).ok_or_else(|| {
        GameProgramError::UnknownResidentTexture {
            semantic: semantic.name().to_owned(),
            texture: handle.raw(),
        }
    })?;
    Ok(ImportedResource::Texture(ImportedTexture::whole(
        texture.clone(),
        texture.create_view(&wgpu::TextureViewDescriptor::default()),
    )))
}
