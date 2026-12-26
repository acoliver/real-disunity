use super::validation::stream_layout_error;
use super::{
    DeclaredMaterial, GameProgramError, PreparedObjects, ResolvedImport, declared_imports_of,
    group_checks, groups, inputs, resolved_tables,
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
    let prepared_groups = group_checks::prepare_candidate(
        programs,
        &prepared.declared.group_geometry,
        prepared.declared.unpack.as_ref(),
        device,
        census,
    )?;
    let group_owner = (!prepared_groups.is_empty()).then(|| {
        let entries = prepared_groups
            .iter()
            .filter_map(|group| match &group.records {
                groups::PreparedGroupRecords::Empty => None,
                groups::PreparedGroupRecords::Resident(records) => Some(records.entry().clone()),
            })
            .collect();
        worldrunner_render_gpu::submission::FrameOwner::new(entries, prepared.authority())
    });
    let built = build_materials(prepared, programs, device, census, textures)?;
    prepared.declared.materials = built.materials;
    if let Some(owner) = prepared.declared.group_owner.take() {
        owner.detach();
    }
    prepared.declared.groups = prepared_groups;
    prepared.declared.group_owner = group_owner;
    prepared.declared.import_resolutions = built.import_resolutions;
    prepared.clear_declared_groups();
    prepared.declared.pipelines.get_mut().clear();
    prepared.declared.programs.get_mut().clear();
    Ok(())
}

/// The backings of the programs being installed and the imports they resolved.
struct BuiltMaterials {
    materials: BTreeMap<u16, Arc<DeclaredMaterial>>,
    import_resolutions: Vec<ResolvedImport>,
}

fn build_materials(
    prepared: &PreparedObjects,
    programs: &GameMaterialPrograms,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    textures: &[wgpu::Texture],
) -> Result<BuiltMaterials, GameProgramError> {
    let mut materials = BTreeMap::new();
    let mut import_resolutions = Vec::new();
    for (&id, program) in programs.iter() {
        let format = prepared
            .declared
            .formats
            .get(usize::from(id))
            .ok_or(GameProgramError::UnknownFormat(id))?
            .clone();
        let layout = declared_layout(&format, &program.streams)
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
            id,
            Arc::new(DeclaredMaterial {
                program: program.clone(),
                instance_data,
                frame_constants,
                layout,
                tables,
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
    let variants = std::iter::once(&program.stages).chain(program.slot_variants.values());
    for stages in variants {
        let modules = std::iter::once(&stages.vertex)
            .chain(std::iter::once(&stages.fragment))
            .chain(stages.masked_caster.iter());
        for module in modules {
            let parsed = StageProgram::new(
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
            })?;
            if parsed.reflected().iter().any(|resource| resource.set == 3) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
