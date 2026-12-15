//! Reuses the starting shader state while its inputs and texture dependencies are unchanged.

use std::sync::Arc;

use worldrunner_render_program::unity::offscreen::frame::GlobalState;
use worldrunner_world_simulation::graphics::{
    GlobalShaderState, GraphicsSnapshot, SharedSection, TextureRef, WorldLight,
    environment::{Environment, Reflection},
};

use super::materials::TextureRevision;
use super::{Available, Settings};
use crate::offscreen::builtins::{add_ambient, add_main_light};
use crate::offscreen::environment::{ReflectionCube, add_environment};
use crate::offscreen::properties::{TextureNotes, Textures, layer};
use crate::offscreen::supplied::{SuppliedGlobal, add_supplied};

#[derive(Default)]
pub(super) struct GlobalCache {
    entry: Option<Initial>,
}

struct Initial {
    global: SharedSection<Option<GlobalShaderState>>,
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
        available: &Available,
        settings: &Settings,
        textures: &mut Textures<'_>,
    ) -> (ReflectionCube, bool) {
        let rebuild = self.entry.as_ref().is_none_or(|held| {
            !held.same_globals(snapshot)
                || held.environment != *snapshot.environment
                || held.lights != *snapshot.lights
                || held.supplied != settings.supplied
                || !revisions(snapshot, available).eq(held.textures.iter().copied())
        });
        if rebuild {
            self.entry = Some(Initial::map(snapshot, available, settings, textures));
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
    // Direct writes advance the generation even for identical values. A clear can also
    // change the starting properties without changing the starting generation.
    fn same_globals(&self, snapshot: &GraphicsSnapshot) -> bool {
        self.global.ptr_eq(&snapshot.global)
            || match (self.global.as_ref(), snapshot.global.as_ref()) {
                (Some(a), Some(b)) => {
                    a.keywords == b.keywords && a.properties.same_bits(&b.properties)
                }
                (None, None) => true,
                _ => false,
            }
    }

    fn map(
        snapshot: &GraphicsSnapshot,
        available: &Available,
        settings: &Settings,
        textures: &Textures<'_>,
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
            global: snapshot.global.clone(),
            environment: (*snapshot.environment).clone(),
            lights: (*snapshot.lights).clone(),
            supplied: settings.supplied.clone(),
            textures: revisions(snapshot, available).collect(),
            state: Arc::new(GlobalState { values, keywords }),
            reflection,
            notes: local.into_notes(),
        }
    }
}

fn revisions<'a>(
    snapshot: &'a GraphicsSnapshot,
    available: &'a Available,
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
        .map(|texture: &TextureRef| TextureRevision::of(texture, snapshot, available))
}
