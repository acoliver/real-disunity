use super::validation::stream_layout_error;
use super::{
    ActiveGroups, DeclaredMaterial, GameProgramError, PreparedObjects, ResolvedImport,
    declared_imports_of, group_checks, groups, inputs, resolved_tables, uniform,
};
use crate::object::declared_layout::declared_layout;
use crate::object::{GameMaterialProgram, GameMaterialPrograms};
use std::collections::BTreeMap;
use std::sync::Arc;
use worldrunner_render_program::module::{StageDeclarations, StageProgram};

pub(super) fn set_game_programs(
    prepared: &mut PreparedObjects,
    programs: &GameMaterialPrograms,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    textures: &[wgpu::Texture],
) -> Result<(), GameProgramError> {
    group_checks::validate_programs(programs, &prepared.declared.formats, device)?;
    groups::refuse_records_placements(programs, &prepared.declared.group_geometry)?;
    let blocks = uniform::GroupBlocks::of(programs)?;
    // Buffers of the replaced programs do not return to the new pool.
    let block_pool = Arc::default();
    let prepared_groups = group_checks::prepare_candidate(
        programs,
        &blocks,
        &block_pool,
        &prepared.declared,
        device,
        census,
    )?;
    let group_owner = (!prepared_groups.is_empty()).then(|| {
        let entries = prepared_groups
            .iter()
            .map(|group| group.records.clone())
            .collect();
        worldrunner_render_gpu::submission::FrameOwner::new(entries, prepared.authority())
    });
    let built = build_materials(prepared, programs, &blocks, device, census, textures)?;
    prepared.declared.materials = built.materials;
    prepared.declared.group_blocks = blocks;
    let active = Arc::new(ActiveGroups {
        groups: prepared_groups.into_iter().map(Arc::new).collect(),
        sourced: false,
        owner: group_owner,
    });
    *prepared.declared.registered.write() = None;
    *prepared.declared.active.write() = active;
    prepared.declared.block_pool = block_pool;
    prepared.declared.import_resolutions = built.import_resolutions;
    prepared.clear_declared_groups();
    prepared.declared.pipelines.get_mut().clear();
    prepared.declared.programs.get_mut().clear();
    prepared.declared.early.get_mut().clear();
    Ok(())
}

/// The backings of the programs being installed and the imports they resolved.
struct BuiltMaterials {
    materials: BTreeMap<(u16, u16), Arc<DeclaredMaterial>>,
    import_resolutions: Vec<ResolvedImport>,
}

fn build_materials(
    prepared: &PreparedObjects,
    programs: &GameMaterialPrograms,
    blocks: &uniform::GroupBlocks,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    textures: &[wgpu::Texture],
) -> Result<BuiltMaterials, GameProgramError> {
    let mut materials = BTreeMap::new();
    let mut import_resolutions = Vec::new();
    for (&(id, choice), program) in programs.iter() {
        let format = prepared
            .declared
            .formats
            .get(usize::from(id))
            .ok_or(GameProgramError::UnknownFormat(id))?
            .clone();
        let mut view = format;
        if let Some(attributes) = &program.vertex_attributes {
            view.attributes.clone_from(attributes);
        }
        let layout = declared_layout(&view, &program.streams)
            .map_err(|fault| stream_layout_error(id, program, fault))?;
        import_resolutions.extend(declared_imports_of(program.format_id, &program.imports));
        let reads_set_three = program_reads_set_three(id, program)?;
        let instance_data = instance_buffer(program, reads_set_three, device, census)?;
        let frame_constants = inputs::frame_constants_buffer(device, census, program)?;
        let tables = resolved_tables(
            program,
            textures,
            frame_constants.as_ref(),
            prepared.skin_palette().as_deref(),
        )?;
        materials.insert(
            (id, choice),
            Arc::new(DeclaredMaterial {
                program: program.clone(),
                instance_data,
                frame_constants,
                layout,
                tables,
                zeroed_blocks: blocks.zeroed((id, choice), device, census)?,
            }),
        );
    }
    Ok(BuiltMaterials {
        materials,
        import_resolutions,
    })
}

fn instance_buffer(
    program: &GameMaterialProgram,
    reads_set_three: bool,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<Option<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>, GameProgramError> {
    if !reads_set_three {
        return Ok(None);
    }
    let contents = if program.instance_data.is_empty() {
        &[0_u8; 16][..]
    } else {
        &program.instance_data
    };
    census
        .create_buffer_init(
            device,
            "declared instance data",
            worldrunner_render_gpu::census::ResourceClass::Instance,
            &wgpu::util::BufferInitDescriptor {
                label: Some("declared instance data"),
                contents,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
            },
        )
        .map(Some)
        .map_err(GameProgramError::from)
}

pub(super) fn program_reads_set_three(
    id: u16,
    program: &GameMaterialProgram,
) -> Result<bool, GameProgramError> {
    for stage in parsed_stages(id, program) {
        if stage?.reflected().iter().any(|resource| resource.set == 3) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The stages of `program` and its slot variants, each parsed when the iterator reaches it.
pub(super) fn parsed_stages(
    id: u16,
    program: &GameMaterialProgram,
) -> impl Iterator<Item = Result<StageProgram, GameProgramError>> + '_ {
    std::iter::once(&program.stages)
        .chain(program.slot_variants.values())
        .flat_map(|stages| {
            [
                Some(&stages.vertex),
                Some(&stages.fragment),
                stages.masked_caster.as_ref(),
            ]
        })
        .flatten()
        .map(move |module| {
            StageProgram::new(
                module.clone(),
                StageDeclarations {
                    resources: program.material_layout.clone(),
                    constants: Vec::new(),
                },
            )
            .map_err(|error| GameProgramError::StreamLayout {
                format: id,
                slot: None,
                entry_point: module.entry_point.clone(),
                field: "stage reflection".into(),
                reason: error.to_string(),
            })
        })
}
