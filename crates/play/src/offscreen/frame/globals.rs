//! Reuses the starting shader state while its inputs and texture dependencies are unchanged.

use std::sync::Arc;

use worldrunner_render_program::unity::offscreen::frame::GlobalState;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, TextureRef, WorldLight,
    environment::{Environment, Reflection},
};

use super::Settings;
use super::materials::TextureRevision;
use crate::offscreen::builtins::{add_ambient, add_main_light};
use crate::offscreen::environment::{ReflectionCube, add_environment};
use crate::offscreen::properties::{TextureNotes, Textures, layer};
use crate::offscreen::residency::TextureLookup;
use crate::offscreen::supplied::{SuppliedGlobal, add_supplied};

#[derive(Default)]
pub(super) struct GlobalCache {
    entry: Option<Initial>,
}

struct Initial {
    global_revision: Option<u64>,
    environment: Environment,
    lights: Vec<WorldLight>,
    supplied: Vec<SuppliedGlobal>,
    textures: Vec<TextureRevision>,
    state: Arc<GlobalState>,
    reflection: ReflectionCube,
    notes: TextureNotes,
}

impl GlobalCache {
    pub(super) fn resolve(
        &mut self,
        snapshot: &GraphicsSnapshot,
        settings: &Settings,
        textures: &mut Textures<'_>,
        revision: u64,
    ) -> (ReflectionCube, bool) {
        let rebuild = self.entry.as_ref().is_none_or(|held| {
            held.global_revision != snapshot.global.as_ref().map(|global| global.generation)
                || held.environment != *snapshot.environment
                || held.lights != *snapshot.lights
                || held.supplied != settings.supplied
                || !revisions(snapshot, textures.stored).eq(held.textures.iter().copied())
        });
        if rebuild {
            self.entry = Some(Initial::map(snapshot, settings, textures, revision));
        }
        let held = self.entry.as_ref().expect("initial globals were resolved");
        textures.apply_notes(&held.notes);
        (held.reflection, rebuild)
    }

    pub(super) fn state(&self) -> &Arc<GlobalState> {
        &self
            .entry
            .as_ref()
            .expect("initial globals were resolved")
            .state
    }
}

impl Initial {
    fn map(
        snapshot: &GraphicsSnapshot,
        settings: &Settings,
        textures: &Textures<'_>,
        revision: u64,
    ) -> Self {
        let mut local = textures.without_notes();
        let mut values = snapshot
            .global
            .as_ref()
            .map_or_else(Default::default, |global| {
                layer(&global.properties, &mut local)
            });
        add_supplied(&mut values, &settings.supplied);
        add_main_light(&mut values, &snapshot.lights);
        let reflection = add_environment(&mut values, &snapshot.environment, &mut local);
        add_ambient(&mut values);
        let keywords = snapshot
            .global
            .as_ref()
            .map_or_else(Vec::new, |global| global.keywords.clone());
        Self {
            global_revision: snapshot.global.as_ref().map(|global| global.generation),
            environment: (*snapshot.environment).clone(),
            lights: (*snapshot.lights).clone(),
            supplied: settings.supplied.clone(),
            textures: revisions(snapshot, textures.stored).collect(),
            state: Arc::new(GlobalState {
                revision,
                values,
                keywords,
            }),
            reflection,
            notes: local.into_notes(),
        }
    }
}

fn revisions<'a>(
    snapshot: &'a GraphicsSnapshot,
    stored: TextureLookup<'a>,
) -> impl Iterator<Item = TextureRevision> + 'a {
    snapshot
        .global
        .iter()
        .flat_map(|global| {
            global
                .properties
                .textures
                .iter()
                .map(|(_, slot)| &slot.texture)
        })
        .chain(
            snapshot
                .environment
                .reflection
                .iter()
                .map(Reflection::source),
        )
        .map(move |texture: &TextureRef| TextureRevision::of(texture, snapshot, stored))
}
