//! Ordered global shader values and keywords in an offscreen script.

use std::sync::Arc;

use worldrunner_render_program::layers::TextureInput;
use worldrunner_render_program::unity::offscreen::frame::{GlobalState, Record};
use worldrunner_world_simulation::graphics::{PropertyValue as WorldValue, TextureRef};

use super::super::assets::sampler_of_world;
use super::super::frame::{Mapper, Skip};
use super::super::properties::set_value;

/// The global values and keywords as the commands left them, and whether a record has yet to
/// carry the change.
pub(super) struct Globals {
    state: Arc<GlobalState>,
    dirty: bool,
}

impl Globals {
    pub(super) fn new(state: Arc<GlobalState>) -> Self {
        Self {
            state,
            dirty: false,
        }
    }
}

impl Globals {
    fn edit(&mut self, report: &mut crate::offscreen::Report) -> &mut GlobalState {
        let globals = self;
        globals.dirty = true;
        if Arc::strong_count(&globals.state) > 1 {
            report.globals_clones += 1;
            #[cfg(test)]
            {
                report.global_work[1] += 1;
            }
        }
        Arc::make_mut(&mut globals.state)
    }
}

impl Mapper<'_> {
    pub(super) fn set_global_keyword(&mut self, name: &str, enabled: bool) {
        let keywords = &self.script.globals.state.keywords;
        match keywords.binary_search_by(|held| held.as_str().cmp(name)) {
            Ok(index) if !enabled => {
                self.script
                    .globals
                    .edit(&mut self.report)
                    .keywords
                    .remove(index);
            }
            Err(index) if enabled => self
                .script
                .globals
                .edit(&mut self.report)
                .keywords
                .insert(index, name.to_owned()),
            _ => (),
        }
    }

    pub(super) fn set_global(&mut self, value: &WorldValue) -> Result<(), Skip> {
        if let WorldValue::Texture(name, _) = value {
            self.report.global_reads.set.insert(name.clone());
        }
        let temporary = self.temporary_global(value)?;
        let globals = self.script.globals.edit(&mut self.report);
        if let Some((name, input)) = temporary {
            globals.values.none_textures.remove(&name);
            globals.values.textures.insert(name, input);
        } else {
            set_value(&mut globals.values, value, &mut self.textures);
        }
        Ok(())
    }

    /// The globals record that carries the changes since the last one, if there are any.
    pub(in crate::offscreen) fn pending_globals(&mut self) -> Option<Record> {
        let globals = &mut self.script.globals;
        if !globals.dirty {
            return None;
        }
        globals.dirty = false;
        self.report.globals_records += 1;
        Some(Record::Globals(Arc::clone(&globals.state)))
    }

    pub(in crate::offscreen) fn global_state(&self) -> Arc<GlobalState> {
        Arc::clone(&self.script.globals.state)
    }

    /// The name and input of a global texture that names a temporary render texture, read with the
    /// sampler it was allocated with; `None` for any other value.
    fn temporary_global(&self, value: &WorldValue) -> Result<Option<(String, TextureInput)>, Skip> {
        let WorldValue::Texture(name, slot) = value else {
            return Ok(None);
        };
        let TextureRef::Temporary(name_id) = slot.texture else {
            return Ok(None);
        };
        let texture = self
            .script
            .temporaries
            .resolve(name_id)
            .ok_or(Skip::UnknownTemporary)?;
        let sampler = self
            .script
            .temporaries
            .described
            .get(&texture)
            .map(|desc| sampler_of_world(&desc.sampler));
        Ok(Some((name.clone(), TextureInput { texture, sampler })))
    }
}
