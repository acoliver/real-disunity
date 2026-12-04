//! Ordered global shader values and keywords in an offscreen script.

use std::collections::BTreeSet;
use std::sync::Arc;

use worldrunner_render_program::layers::{PropertyLayer, TextureInput};
use worldrunner_render_program::unity::offscreen::frame::{GlobalState, Record};
use worldrunner_world_simulation::graphics::{PropertyValue as WorldValue, TextureRef};

use super::super::assets::sampler_of_world;
use super::super::frame::{Mapper, Skip};
use super::super::properties::set_value;

/// The global values and keywords as the commands left them, and whether a record has yet to
/// carry the change.
pub(super) struct Globals {
    layer: PropertyLayer,
    keywords: BTreeSet<String>,
    dirty: bool,
}

impl Globals {
    pub(super) fn new(layer: PropertyLayer, keywords: &[String]) -> Self {
        Self {
            layer,
            keywords: keywords.iter().cloned().collect(),
            dirty: false,
        }
    }

    pub(super) fn set_keyword(&mut self, name: &str, enabled: bool) {
        let changed = if enabled {
            self.keywords.insert(name.to_owned())
        } else {
            self.keywords.remove(name)
        };
        self.dirty |= changed;
    }
}

impl Mapper<'_> {
    pub(super) fn set_global(&mut self, value: &WorldValue) -> Result<(), Skip> {
        if let WorldValue::Texture(name, _) = value {
            self.report.global_reads.set.insert(name.clone());
        }
        let temporary = self.temporary_global(value)?;
        let globals = &mut self.script.globals;
        match temporary {
            Some((name, input)) => {
                globals.layer.none_textures.remove(&name);
                globals.layer.textures.insert(name, input);
            }
            None => set_value(&mut globals.layer, value, &mut self.textures),
        }
        globals.dirty = true;
        Ok(())
    }

    /// The mapped global values, including writes that have yet to produce a record.
    pub(in crate::offscreen) fn global_values(&self) -> &PropertyLayer {
        &self.script.globals.layer
    }

    /// The globals record that carries the changes since the last one, if there are any.
    pub(in crate::offscreen) fn pending_globals(&mut self) -> Option<Record> {
        let globals = &mut self.script.globals;
        if !globals.dirty {
            return None;
        }
        globals.dirty = false;
        Some(Record::Globals(Arc::new(GlobalState {
            values: globals.layer.clone(),
            keywords: globals.keywords.iter().cloned().collect(),
        })))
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
