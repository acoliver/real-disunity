//! Game material programs, which the objects draw the levels of a game-declared vertex format
//! with. A game registers one per declared format; until it does, nothing draws those levels.
use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_plan::DeclaredVertexFormat;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{
    GraphicsProgram, ImportTable, Keepalive, PipelineDraw, PreparedPipeline, PreparedSet,
    ProgramRuntime, VertexLayoutSpec,
};
use worldrunner_render_program::variant::FeatureSet;

use super::PreparedObjects;
use crate::object::declared_layout::declared_layout;
use crate::object::program::{Context, WeakContext};
use crate::object::{GameMaterialProgram, GameMaterialPrograms};
use crate::terrain::program::RuntimeTarget;

/// A game program with the scene's format it reads, the vertex layout made from that format and
/// the set-1 imports of each scene material it draws.
pub(crate) struct DeclaredMaterial {
    program: GameMaterialProgram,
    layout: VertexLayoutSpec,
    tables: BTreeMap<usize, Arc<ImportTable>>,
}

/// The context, pipeline index, material and declared format of a prepared declared pipeline.
type DeclaredKey = (u64, usize, usize, u16);

/// The context, declared format and program features of a built declared program.
type ProgramKey = (u64, u16, FeatureSet);

/// The declared formats of the scene and the programs registered for them.
#[derive(Default)]
pub(crate) struct Declared {
    formats: Vec<DeclaredVertexFormat>,
    materials: BTreeMap<u16, Arc<DeclaredMaterial>>,
    pipelines: parking_lot::RwLock<BTreeMap<DeclaredKey, (WeakContext, Arc<PreparedPipeline>)>>,
    /// One program per context, format and features, which every material's pipeline shares.
    programs: parking_lot::RwLock<BTreeMap<ProgramKey, (WeakContext, GraphicsProgram)>>,
}

/// A game program the scene cannot draw with.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GameProgramError {
    /// The scene declares no vertex format of this id.
    #[error(
        "game material program for declared vertex format {0}, which the scene does not declare"
    )]
    UnknownFormat(u16),
    /// The declared format cannot be read beside the engine's instance stream.
    #[error("declared vertex format {format}: {source}")]
    Layout {
        format: u16,
        #[source]
        source: ProgramError,
    },
}

impl std::fmt::Debug for Declared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Declared")
            .field("formats", &self.formats.len())
            .field("programs", &self.materials.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl PreparedObjects {
    /// These objects for a scene that declares `formats`, by id.
    #[must_use]
    pub(crate) fn declaring(mut self, formats: &[DeclaredVertexFormat]) -> Self {
        self.declared.formats = formats.to_vec();
        self
    }

    /// Takes `programs` as the ones declared levels draw with, replacing any registered before,
    /// and forgets the pipelines made from those.
    ///
    /// # Errors
    /// [`GameProgramError`] for a program whose format the scene does not declare or whose
    /// layout collides with the engine instance stream; nothing changes then.
    pub(crate) fn set_game_programs(
        &mut self,
        programs: &GameMaterialPrograms,
    ) -> Result<(), GameProgramError> {
        let mut materials = BTreeMap::new();
        for (&id, program) in programs.iter() {
            let format = self
                .declared
                .formats
                .get(usize::from(id))
                .ok_or(GameProgramError::UnknownFormat(id))?
                .clone();
            let layout = declared_layout(&format)
                .map_err(|source| GameProgramError::Layout { format: id, source })?;
            let tables = program
                .materials
                .iter()
                .map(|(&material, table)| (material, Arc::new(table.clone())))
                .collect();
            materials.insert(
                id,
                Arc::new(DeclaredMaterial {
                    program: program.clone(),
                    layout,
                    tables,
                }),
            );
        }
        self.declared.materials = materials;
        self.declared.pipelines.get_mut().clear();
        self.declared.programs.get_mut().clear();
        Ok(())
    }

    /// Whether `context` draws levels of declared format `id`: only casters do until the
    /// deferred route draws them in the camera passes, and only with a registered program.
    pub(crate) fn draws_declared(&self, context: &Context, id: u16) -> bool {
        context.is_caster() && self.declared.materials.contains_key(&id)
    }

    /// The vertex layout a draw of declared format `id` reads with.
    ///
    /// # Panics
    /// When no program is registered for `id`; the walk records no such draw.
    pub(crate) fn declared_layout(&self, id: u16) -> &VertexLayoutSpec {
        &self.declared.materials[&id].layout
    }

    /// The prepared pipeline of the game program of format `id` for the pair, made on first use.
    ///
    /// # Errors
    /// Fails when the runtime refuses the program, the set or the pipeline.
    pub(crate) fn declared_pipeline(
        &self,
        context: &Context,
        index: usize,
        material: usize,
        id: u16,
    ) -> Result<Arc<PreparedPipeline>, ProgramError> {
        let key = (context.id(), index, material, id);
        if let Some((_, ready)) = self.declared.pipelines.read().get(&key) {
            return Ok(ready.clone());
        }
        let game = self.declared.materials[&id].clone();
        let made = context.family().with_objects(
            RuntimeTarget {
                device: context.device(),
                authority: &self.authority,
            },
            |runtime| {
                let program = self.declared_program(runtime, context, index, id)?;
                prepare(runtime, context, (index, material), (&program, &game))
            },
        )?;
        let made = Arc::new(made);
        let mut pipelines = self.declared.pipelines.write();
        pipelines.retain(|_, (owner, _)| owner.alive());
        pipelines.insert(key, (context.downgrade(), made.clone()));
        Ok(made)
    }

    /// The game program of format `id` for pipeline `index` in `context`, built once per
    /// features and shared by every material's pipeline.
    fn declared_program(
        &self,
        runtime: &ProgramRuntime,
        context: &Context,
        index: usize,
        id: u16,
    ) -> Result<GraphicsProgram, ProgramError> {
        let key = crate::pipeline::material_key(index);
        let cache = (context.id(), id, context.program_features(key));
        if let Some((_, program)) = self.declared.programs.read().get(&cache) {
            return Ok(program.clone());
        }
        let game = &self.declared.materials[&id].program;
        let program = context.declared_program(runtime, key, game)?;
        let mut programs = self.declared.programs.write();
        programs.retain(|_, (owner, _)| owner.alive());
        programs.insert(cache, (context.downgrade(), program.clone()));
        Ok(program)
    }
}

fn prepare(
    runtime: &mut ProgramRuntime,
    context: &Context,
    (index, material): (usize, usize),
    (program, game): (&GraphicsProgram, &DeclaredMaterial),
) -> Result<PreparedPipeline, ProgramError> {
    let key = crate::pipeline::material_key(index);
    let mut owners: Vec<Keepalive> = Vec::new();
    let set: Option<PreparedSet> = if program.set_layout(1).is_some() {
        let table = game
            .tables
            .get(&material)
            .ok_or(ProgramError::UnsupportedState {
                what: "a game material program has no set-1 imports for this material",
            })?;
        owners.push(table.clone());
        Some(runtime.prepare_set(program, 1, table, owners.clone())?)
    } else {
        None
    };
    let sets: Vec<&PreparedSet> = set.iter().collect();
    let mut state = context.state(key);
    super::mirror(&mut state, index);
    runtime.prepare_pipeline(
        &PipelineDraw {
            program,
            state: &state,
            layout: &game.layout,
            bindings: &[],
            imports: &[],
            sets: &sets,
            owners: &owners,
        },
        context.signature()?,
    )
}
