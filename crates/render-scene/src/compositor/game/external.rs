//! Generation-local external bind groups: one immutable base overlaid with the frame's
//! effective imports, cached per layout and evicted by store, generation and input change.

use super::resources::GameResources;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{ExternalGroup, ExternalSet, Import, ImportTable};

/// The most recent groups one set keeps, one per frame slot plus one.
const RECENT_GROUPS: usize = 3;

/// A generation-local external set: the immutable base imports overlaid with each frame's
/// effective imports, with the groups the overlay produced.
///
/// The set is internal to the engine. A game names the layout and the base; the frame's
/// `current` imports overlay the base by semantic, and a group is built only when the exact
/// effective imports differ from every retained group of the generation. Uniform byte writes
/// alone never rebuild a group.
pub struct GameExternalSet {
    layout: ExternalSet,
    base: Vec<Import>,
    groups: Vec<(Vec<Import>, ExternalGroup)>,
    store: u64,
    generation: Option<u64>,
}

impl GameExternalSet {
    pub fn new(layout: ExternalSet, base: Vec<Import>) -> Self {
        Self {
            layout,
            base,
            groups: Vec::new(),
            store: u64::MAX,
            generation: None,
        }
    }

    pub fn layout(&self) -> &ExternalSet {
        &self.layout
    }

    /// The group for `current` overlaid on the base, built against `resources`' runtime when
    /// the effective imports miss every retained group of this generation.
    ///
    /// # Errors
    /// A `ProgramError` from `prepare_external_set` when the effective imports do not suit the
    /// layout. Nothing is published then, and the last retained group stays retained.
    pub fn resolve(
        &mut self,
        resources: &GameResources,
        current: &[Import],
    ) -> Result<ExternalGroup, ProgramError> {
        let store = resources.id();
        let generation = resources.renderer_generation();
        if store != self.store || generation != self.generation {
            self.groups.clear();
            self.store = store;
            self.generation = generation;
        }
        let effective = effective_imports(&self.base, current)?;
        let ordered = self
            .layout
            .bindings
            .bindings
            .iter()
            .filter_map(|binding| match &binding.source {
                worldrunner_render_program::binding::BindingSource::Engine(semantic) => {
                    effective.iter().find(|import| import.semantic == *semantic)
                }
                worldrunner_render_program::binding::BindingSource::Property(_) => None,
                _ => None,
            })
            .cloned()
            .collect::<Vec<_>>();
        if let Some((_, group)) = self.groups.iter().find(|(cached, _)| *cached == ordered) {
            return Ok(group.clone());
        }
        let mut table = ImportTable::new();
        for import in &ordered {
            table.insert(import.clone());
        }
        let group = resources
            .runtime()
            .prepare_external_set(&self.layout, &table)?;
        self.groups.push((effective, group.clone()));
        if self.groups.len() > RECENT_GROUPS {
            self.groups.remove(0);
        }
        Ok(group)
    }
}

/// The ordered effective imports: base entries, with current imports replacing any base entry
/// of the same semantic and appending any new semantic in order.
fn effective_imports(
    base: &[Import],
    current: &[Import],
) -> Result<Vec<Import>, ProgramError> {
    let mut effective = Vec::with_capacity(base.len() + current.len());
    for import in base {
        if effective
            .iter()
            .any(|entry: &Import| entry.semantic == import.semantic)
        {
            return Err(ProgramError::DuplicateImport {
                semantic: import.semantic.to_string(),
            });
        }
        effective.push(import.clone());
    }
    for import in current {
        if let Some(existing) = effective
            .iter_mut()
            .find(|entry| entry.semantic == import.semantic)
        {
            *existing = import.clone();
        } else {
            effective.push(import.clone());
        }
    }
    Ok(effective)
}

#[cfg(test)]
#[path = "external_tests.rs"]
mod tests;
