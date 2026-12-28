//! Builds the pipelines of every choice a group can select before any group selects it.
//!
//! A frame source can select a choice for the first time in any frame, and building a pipeline
//! then would stall that frame.
use std::collections::BTreeMap;

use super::{
    Context, DeclaredMaterial, PreparedObjects, ProgramError, RuntimeTarget, WeakContext,
    draw_state,
};
use crate::pipeline::{material_key, with_winding};

/// The contexts whose pipelines are built, by id, with the pipeline index each scene material had.
pub(super) type EarlyContexts = BTreeMap<u64, (WeakContext, Box<[usize]>)>;

/// The mirrored and two-sided flags of the ordinary, mirrored and two-sided windings.
const WINDINGS: [(bool, bool); 3] = [(false, false), (true, false), (false, true)];

/// A registered choice whose pipelines cannot be built.
#[derive(Debug)]
pub(crate) struct ChoiceRefusal {
    format: u16,
    choice: u16,
    error: ProgramError,
}

impl std::fmt::Display for ChoiceRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "format {} choice {}: {}",
            self.format, self.choice, self.error
        )
    }
}

impl PreparedObjects {
    /// Builds the pipelines of every choice that groups can select, once for `context` and the
    /// pipeline index of each scene material in `pipelines`. No set is made here.
    ///
    /// # Errors
    /// Names the first choice whose program or pipeline the runtime refuses.
    pub(crate) fn prepare_every_choice(
        &self,
        context: &Context,
        pipelines: &[usize],
    ) -> Result<(), ChoiceRefusal> {
        let ready = self
            .declared
            .early
            .read()
            .get(&context.id())
            .is_some_and(|(_, held)| **held == *pipelines);
        if ready {
            return Ok(());
        }
        for (&(format, choice), game) in &self.declared.materials {
            // Groups cannot select a program that reads the engine's instance stream.
            if !game.program.streams.groups_only() {
                continue;
            }
            self.prepare_choice(context, pipelines, (format, choice), game)
                .map_err(|error| ChoiceRefusal {
                    format,
                    choice,
                    error,
                })?;
        }
        let mut early = self.declared.early.write();
        early.retain(|_, (owner, _)| owner.alive());
        early.insert(context.id(), (context.downgrade(), pipelines.into()));
        Ok(())
    }

    fn prepare_choice(
        &self,
        context: &Context,
        pipelines: &[usize],
        key: (u16, u16),
        game: &DeclaredMaterial,
    ) -> Result<(), ProgramError> {
        let signature = context.signature()?;
        let target = RuntimeTarget {
            device: context.device(),
            authority: &self.authority,
        };
        context.family().with_objects(target, |runtime| {
            for (index, material) in game.distinct_states(pipelines) {
                let program = self.declared_program(runtime, context, index, material, key)?;
                for (mirrored, two_sided) in WINDINGS {
                    let index = with_winding(index, mirrored);
                    let state = draw_state(context, &game.program, index, two_sided);
                    runtime.build_pipeline(&program, &state, &game.layout, signature)?;
                }
            }
            Ok(())
        })
    }
}

impl DeclaredMaterial {
    /// The pipeline index and number of one material for each distinct material key, over the
    /// scene materials the program can draw. A material with its own stages is always listed.
    fn distinct_states(&self, pipelines: &[usize]) -> Vec<(usize, usize)> {
        let every_material = !self.needs_material_imports();
        let mut states = BTreeMap::new();
        for (material, &index) in pipelines.iter().enumerate() {
            if every_material || self.tables.contains_key(&material) {
                let variant = self
                    .program
                    .slot_variants
                    .contains_key(&material)
                    .then_some(material);
                states
                    .entry((variant, material_key(index)))
                    .or_insert((index, material));
            }
        }
        states.into_values().collect()
    }
}
