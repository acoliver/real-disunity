//! Camera-canvas shader globals, scoped to their atlas draws.
use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_program::layers::{PropertyLayer, TextureInput};
use worldrunner_render_program::properties::PropertySet;
use worldrunner_render_program::unity::offscreen::frame::{GlobalState, OffscreenFrame, Record};
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork, PropertyValue};

use super::UiFrame;

/// A snapshot with its optional joined atlas work. Only generated atlas meshes have camera keys.
#[derive(Clone, Copy)]
pub(crate) struct FrameWork<'a> {
    pub(crate) snapshot: &'a GraphicsSnapshot,
    pub(crate) ui: Option<&'a UiFrame>,
}

impl<'a> From<&'a GraphicsSnapshot> for FrameWork<'a> {
    fn from(snapshot: &'a GraphicsSnapshot) -> Self {
        Self { snapshot, ui: None }
    }
}

pub(super) struct CanvasGlobals<'a> {
    ui: &'a UiFrame,
    start: Arc<GlobalState>,
    live: Arc<GlobalState>,
    last_values: PropertySet,
    last_textures: BTreeMap<String, TextureBinding>,
    at_atlas: Option<Arc<GlobalState>>,
}

impl<'a> CanvasGlobals<'a> {
    pub(super) fn new(ui: Option<&'a UiFrame>, frame: &OffscreenFrame) -> Option<Self> {
        let ui = ui.filter(|ui| !ui.camera_draws.is_empty())?;
        let start = Arc::new(GlobalState {
            values: frame.globals.clone(),
            keywords: frame.global_keywords.clone(),
        });
        Some(Self {
            ui,
            live: Arc::clone(&start),
            start,
            last_values: PropertySet::new(),
            last_textures: BTreeMap::new(),
            at_atlas: None,
        })
    }

    /// See every ordered write, including changes that were never followed by a draw.
    pub(super) fn observe_write(&mut self, write: &PropertyValue, live: &PropertyLayer) {
        let name = write.name();
        let start = &self.start.values;
        if matches!(write, PropertyValue::Texture(..)) {
            let binding = TextureBinding::read(live, name);
            if binding != TextureBinding::read(start, name) {
                self.last_textures.insert(name.to_owned(), binding);
            }
        } else if let Some(value) = live.values.get(name)
            && Some(value) != start.values.get(name)
        {
            self.last_values.set(name, value.clone());
        }
    }

    pub(super) fn set_live(&mut self, record: &Record) {
        if let Record::Globals(state) = record {
            self.live = Arc::clone(state);
            self.at_atlas = None;
        }
    }

    pub(super) fn scope(
        &mut self,
        work: &OffscreenWork,
        records: &[Record],
    ) -> Option<[Record; 2]> {
        let OffscreenWork::DrawMesh { mesh, submesh, .. } = work else {
            return None;
        };
        if records.is_empty() || !self.ui.camera_draws.contains(&(*mesh, *submesh)) {
            return None;
        }
        // Atlas work makes no global writes, so all camera draws share the corrected state.
        let at_atlas = self.at_atlas.get_or_insert_with(|| {
            atlas_globals(
                &self.start.values,
                &self.live,
                &self.last_values,
                &self.last_textures,
            )
        });
        (!Arc::ptr_eq(at_atlas, &self.live)).then(|| {
            [
                Record::Globals(Arc::clone(at_atlas)),
                Record::Globals(Arc::clone(&self.live)),
            ]
        })
    }
}

/// Only properties back at their starting value change. Keywords ride with the live state.
fn atlas_globals(
    start: &PropertyLayer,
    live: &Arc<GlobalState>,
    last_values: &PropertySet,
    last_textures: &BTreeMap<String, TextureBinding>,
) -> Arc<GlobalState> {
    let mut corrected = Arc::clone(live);
    for (name, value) in last_values.iter() {
        if live.values.values.get(name) == start.values.get(name) {
            Arc::make_mut(&mut corrected)
                .values
                .values
                .set(name, value.clone());
        }
    }
    for (name, binding) in last_textures {
        if TextureBinding::read(&live.values, name) == TextureBinding::read(start, name) {
            binding.write(&mut Arc::make_mut(&mut corrected).values, name);
        }
    }
    corrected
}

/// Keep the resolved texture, explicit null and stand-in diagnostics together when restoring it.
#[derive(PartialEq, Eq)]
struct TextureBinding {
    input: Option<TextureInput>,
    is_none: bool,
    stand_in: Option<String>,
}

impl TextureBinding {
    fn read(layer: &PropertyLayer, name: &str) -> Self {
        Self {
            input: layer.textures.get(name).copied(),
            is_none: layer.none_textures.contains(name),
            stand_in: layer.stand_ins.get(name).cloned(),
        }
    }

    fn write(&self, layer: &mut PropertyLayer, name: &str) {
        if let Some(input) = self.input {
            layer.textures.insert(name.to_owned(), input);
        } else {
            layer.textures.remove(name);
        }
        if self.is_none {
            layer.none_textures.insert(name.to_owned());
        } else {
            layer.none_textures.remove(name);
        }
        if let Some(stand_in) = &self.stand_in {
            layer.stand_ins.insert(name.to_owned(), stand_in.clone());
        } else {
            layer.stand_ins.remove(name);
        }
    }
}
