//! Generation-local external bind groups: one immutable base overlaid with the frame's
//! effective imports, cached per layout and evicted by store, generation and input change.

use super::resources::GameResources;
use worldrunner_render_program::binding::EngineSemantic;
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
pub(crate) struct GameExternalSet {
    layout: ExternalSet,
    base: Vec<Import>,
    base_error: Option<ProgramError>,
    groups: Vec<(Vec<Import>, ExternalGroup)>,
    store: u64,
    generation: Option<u64>,
    #[cfg(test)]
    cache_key_allocations: u64,
}

impl GameExternalSet {
    pub fn new(layout: ExternalSet, base: Vec<Import>) -> Self {
        let base_error = check_base_duplicates(&base).err();
        Self {
            layout,
            base,
            base_error,
            groups: Vec::new(),
            store: u64::MAX,
            generation: None,
            #[cfg(test)]
            cache_key_allocations: 0,
        }
    }

    pub fn layout(&self) -> &ExternalSet {
        &self.layout
    }

    pub(super) fn effective_import<'a>(
        &'a self,
        current: &'a [Import],
        semantic: &EngineSemantic,
    ) -> Option<&'a Import> {
        effective(&self.base, current, semantic)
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
        if let Some(error) = &self.base_error {
            return Err(error.clone());
        }
        if let Some((_, group)) = self
            .groups
            .iter()
            .find(|(cached, _)| cached_matches(cached, &self.layout, &self.base, current))
        {
            return Ok(group.clone());
        }
        let ordered = ordered_imports(&self.layout, &self.base, current);
        #[cfg(test)]
        {
            self.cache_key_allocations += 1;
        }
        let mut table = ImportTable::new();
        for import in &ordered {
            table.insert(import.clone());
        }
        let group = resources
            .runtime()
            .prepare_external_set(&self.layout, &table)?;
        self.groups.push((ordered, group.clone()));
        if self.groups.len() > RECENT_GROUPS {
            self.groups.remove(0);
        }
        Ok(group)
    }
}

fn check_base_duplicates(base: &[Import]) -> Result<(), ProgramError> {
    for (index, import) in base.iter().enumerate() {
        if base[..index]
            .iter()
            .any(|previous| previous.semantic == import.semantic)
        {
            return Err(ProgramError::DuplicateImport {
                semantic: import.semantic.to_string(),
            });
        }
    }
    Ok(())
}

pub(super) fn effective<'a>(
    base: &'a [Import],
    current: &'a [Import],
    semantic: &EngineSemantic,
) -> Option<&'a Import> {
    current
        .iter()
        .rev()
        .find(|import| import.semantic == *semantic)
        .or_else(|| base.iter().find(|import| import.semantic == *semantic))
}

fn cached_matches(
    cached: &[Import],
    layout: &ExternalSet,
    base: &[Import],
    current: &[Import],
) -> bool {
    let mut imports = cached.iter();
    for binding in &layout.bindings.bindings {
        let worldrunner_render_program::binding::BindingSource::Engine(semantic) = &binding.source
        else {
            continue;
        };
        if imports.next() != effective(base, current, semantic) {
            return false;
        }
    }
    imports.next().is_none()
}

/// The ordered effective imports: base entries, with current imports replacing any base entry
/// of the same semantic and appending any new semantic in order.
fn ordered_imports(layout: &ExternalSet, base: &[Import], current: &[Import]) -> Vec<Import> {
    layout
        .bindings
        .bindings
        .iter()
        .filter_map(|binding| match &binding.source {
            worldrunner_render_program::binding::BindingSource::Engine(semantic) => {
                effective(base, current, semantic).cloned()
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
#[path = "external_tests.rs"]
mod tests;
