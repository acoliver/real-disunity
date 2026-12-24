//! Ordered global shader values and keywords in an offscreen script.

use std::sync::Arc;

use worldrunner_render_program::layers::{PropertyLayer, TextureInput};
use worldrunner_render_program::unity::offscreen::frame::{GlobalState, Record};
use worldrunner_world_simulation::graphics::{PropertyValue as WorldValue, TextureRef};

use super::super::assets::sampler_of_world;
use super::super::frame::{Mapper, Skip};
use super::super::properties::set_value;

/// The commands' current globals and the state already visible to frame records.
pub(super) struct Globals {
    state: Arc<GlobalState>,
    emitted: Arc<GlobalState>,
    edits: Edits,
}

enum Edits {
    None,
    One,
    Multiple,
}

impl Globals {
    pub(super) fn new(state: Arc<GlobalState>) -> Self {
        Self {
            emitted: Arc::clone(&state),
            state,
            edits: Edits::None,
        }
    }

    fn edit(
        &mut self,
        report: &mut crate::offscreen::Report,
        revision: u64,
    ) -> &mut GlobalState {
        self.edits = match self.edits {
            Edits::None => Edits::One,
            Edits::One | Edits::Multiple => Edits::Multiple,
        };
        if Arc::strong_count(&self.state) > 1 {
            report.globals_clones += 1;
            #[cfg(test)]
            {
                report.global_work[1] += 1;
            }
        }
        let state = Arc::make_mut(&mut self.state);
        state.revision = revision;
        state
    }
}

/// The values, textures and notes that `layer` holds under `name`.
fn entry_of(layer: &PropertyLayer, name: &str) -> PropertyLayer {
    let mut entry = PropertyLayer::default();
    if let Some(value) = layer.values.get(name) {
        entry.values.set(name, value.clone());
    }
    if let Some(input) = layer.textures.get(name) {
        entry.textures.insert(name.to_owned(), *input);
    }
    if layer.none_textures.contains(name) {
        entry.none_textures.insert(name.to_owned());
    }
    if let Some(reason) = layer.stand_ins.get(name) {
        entry.stand_ins.insert(name.to_owned(), reason.clone());
    }
    if let Some(buffer) = layer.buffers.get(name) {
        entry.buffers.insert(name.to_owned(), *buffer);
    }
    entry
}

impl Mapper<'_> {
    pub(super) fn set_global_keyword(&mut self, name: &str, enabled: bool) {
        let keywords = &self.script.globals.state.keywords;
        match keywords.binary_search_by(|held| held.as_str().cmp(name)) {
            Ok(index) if !enabled => {
                self.script
                    .globals
                    .edit(&mut self.report, self.storage.next_revision())
                    .keywords
                    .remove(index);
            }
            Err(index) if enabled => self
                .script
                .globals
                .edit(&mut self.report, self.storage.next_revision())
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
        if self.global_holds(value, temporary.as_ref()) {
            return Ok(());
        }
        let revision = self.storage.next_revision();
        let globals = self.script.globals.edit(&mut self.report, revision);
        if let Some((name, input)) = temporary {
            globals.values.none_textures.remove(&name);
            globals.values.textures.insert(name, input);
        } else {
            set_value(&mut globals.values, value, &mut self.textures);
        }
        Ok(())
    }

    /// Whether writing `value` would leave the global state as it is. A write that does is left
    /// out, so it dirties nothing and copies nothing. The write is tried on a copy of what the
    /// state holds under the value's name, which is all it can change, so the answer follows
    /// `set_value` exactly, texture resolution and stand-ins included.
    fn global_holds(
        &mut self,
        value: &WorldValue,
        temporary: Option<&(String, TextureInput)>,
    ) -> bool {
        let held = &self.script.globals.state.values;
        if let Some((name, input)) = temporary {
            return held.textures.get(name) == Some(input) && !held.none_textures.contains(name);
        }
        let before = entry_of(held, value.name());
        let mut after = before.clone();
        set_value(&mut after, value, &mut self.textures);
        after.same_bits(&before)
    }

    /// The globals record that carries the changes since the last one, if there are any.
    pub(in crate::offscreen) fn pending_globals(&mut self) -> Option<Record> {
        let globals = &mut self.script.globals;
        // A single effective edit cannot cancel out. Only compare layers after multiple edits.
        match std::mem::replace(&mut globals.edits, Edits::None) {
            Edits::None => return None,
            Edits::Multiple
                if globals.state.keywords == globals.emitted.keywords
                    && globals.state.values.same_bits(&globals.emitted.values) =>
            {
                return None;
            }
            _ => {}
        }
        globals.emitted = Arc::clone(&globals.state);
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
