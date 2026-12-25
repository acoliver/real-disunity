use super::{
    Arc, BTreeMap, FrameConstants, GameImportSource, GameMaterialImports, GameMaterialProgram,
    GameProgramError, Import, ImportTable, ImportedResource, ImportedTexture, ResolvedImport,
};

/// The declared imports of `format_id`, one resolution per declared entry.
pub(super) fn declared_imports_of(
    format_id: u16,
    imports: &BTreeMap<usize, GameMaterialImports>,
) -> Vec<ResolvedImport> {
    imports
        .iter()
        .flat_map(|(&material, declared)| {
            declared
                .iter()
                .map(move |(semantic, source)| ResolvedImport {
                    format_id,
                    material,
                    semantic: semantic.name().to_owned(),
                    identity: resource_identity(*source),
                    uploaded: false,
                })
        })
        .collect()
}

/// The set-1 tables of `program`, with each declared import resolved for its material.
/// Resident resources are lent by handle, so resolution uploads nothing.
pub(super) fn resolved_tables(
    program: &GameMaterialProgram,
    textures: &[wgpu::Texture],
    frame_constants: Option<&FrameConstants>,
    palette: Option<&wgpu::Buffer>,
) -> Result<BTreeMap<usize, Arc<ImportTable>>, GameProgramError> {
    let mut tables: BTreeMap<usize, Arc<ImportTable>> = program
        .materials
        .iter()
        .map(|(&material, table)| (material, Arc::new(table.clone())))
        .collect();
    for (material, declared) in &program.imports {
        let table = tables
            .entry(*material)
            .or_insert_with(|| Arc::new(ImportTable::default()));
        let mut table = (**table).clone();
        for (semantic, source) in declared.iter() {
            let resource = resolve_import(
                program.format_id,
                semantic,
                *source,
                textures,
                frame_constants,
                palette,
            )?;
            table.insert(Import {
                semantic: semantic.clone(),
                resource,
            });
        }
        tables.insert(*material, Arc::new(table));
    }
    Ok(tables)
}

pub(super) fn resource_identity(source: GameImportSource) -> (u8, u32) {
    match source {
        GameImportSource::ResidentTexture(handle) => (0, handle.raw()),
        GameImportSource::ResidentSkinPalette => (1, 0),
        GameImportSource::FrameConstants(block) => (2, block),
    }
}

/// The resource a declared import resolves to, naming the semantic when its handle is absent
/// or incompatible with the resident tables.
pub(super) fn resolve_import(
    format_id: u16,
    semantic: &worldrunner_render_program::binding::EngineSemantic,
    source: GameImportSource,
    textures: &[wgpu::Texture],
    frame_constants: Option<&FrameConstants>,
    palette: Option<&wgpu::Buffer>,
) -> Result<ImportedResource, GameProgramError> {
    match source {
        GameImportSource::ResidentTexture(handle) => {
            let texture = textures.get(handle.raw() as usize).ok_or(
                GameProgramError::UnknownResidentTexture {
                    semantic: semantic.name().to_owned(),
                    texture: handle.raw(),
                },
            )?;
            Ok(ImportedResource::Texture(ImportedTexture::whole(
                texture.clone(),
                texture.create_view(&wgpu::TextureViewDescriptor::default()),
            )))
        }
        GameImportSource::ResidentSkinPalette => palette
            .map(|buffer| ImportedResource::Buffer(buffer.clone()))
            .ok_or_else(|| GameProgramError::MissingResidentSkinPalette {
                semantic: semantic.name().to_owned(),
            }),
        GameImportSource::FrameConstants(block) => {
            let range = frame_constants
                .and_then(|constants| constants.blocks.get(&block))
                .ok_or(GameProgramError::UnknownFrameConstantBlock {
                    format: format_id,
                    block,
                })?;
            let constants = frame_constants.expect("resolved frame block has a backing");
            Ok(ImportedResource::BufferRange {
                buffer: constants.buffer.resource(),
                offset: range.0,
                size: range.1,
            })
        }
    }
}
