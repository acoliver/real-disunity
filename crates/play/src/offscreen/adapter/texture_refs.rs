//! The texture identities that the slow-changing sections of a snapshot name.
//!
//! The materials, renderer content revisions, global state and environment of consecutive
//! snapshots are usually the same shared sections, because the world copies a section only when
//! it edits that content. Walking them names every texture of every material and of every
//! renderer's property blocks, which is the largest part of the per-frame reference scan in a
//! scene with tens of thousands of renderers, so the result is kept for as long as the sections
//! are the same ones.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use worldrunner_world_simulation::graphics::{
    Environment, GlobalShaderState, GraphicsSnapshot, MaterialId, RenderTextureId, RendererView,
    SharedSection, TextureRef, WorldMaterial,
};

/// What one walk of the sections named: stored assets and render textures, the latter not yet
/// filtered to the ones that exist. The sets are shared with the frames that reuse the walk, which
/// add their own names with [`add_name`].
#[derive(Clone)]
pub(super) struct SectionNames {
    pub(super) stored: Arc<BTreeSet<u64>>,
    pub(super) targets: Arc<BTreeSet<RenderTextureId>>,
}

/// Adds `name` to a set that may be shared, which is copied only when it lacks the name.
pub(super) fn add_name<T: Copy + Ord>(names: &mut Arc<BTreeSet<T>>, name: T) {
    if !names.contains(&name) {
        Arc::make_mut(names).insert(name);
    }
}

/// The sections a walk read. Holding a clone keeps the section alive, so a freed address reused
/// by a later section cannot pass for it in the pointer comparison.
struct Sections {
    materials: SharedSection<BTreeMap<MaterialId, Arc<WorldMaterial>>>,
    renderer_content_revisions: SharedSection<Vec<u64>>,
    global: SharedSection<Option<GlobalShaderState>>,
    environment: SharedSection<Environment>,
}

impl Sections {
    fn of(snapshot: &GraphicsSnapshot) -> Self {
        Self {
            materials: snapshot.materials.clone(),
            renderer_content_revisions: snapshot.renderer_content_revisions.clone(),
            global: snapshot.global.clone(),
            environment: snapshot.environment.clone(),
        }
    }

    fn are_those_of(&self, snapshot: &GraphicsSnapshot) -> bool {
        self.materials.ptr_eq(&snapshot.materials)
            && self
                .renderer_content_revisions
                .ptr_eq(&snapshot.renderer_content_revisions)
            && self.global.ptr_eq(&snapshot.global)
            && self.environment.ptr_eq(&snapshot.environment)
    }
}

/// The walk of the sections of the last snapshot, with the sections it was made from.
#[derive(Default)]
pub(super) struct SectionReferences {
    last: Option<(Sections, SectionNames)>,
    #[cfg(test)]
    walks: usize,
}

impl SectionReferences {
    #[cfg(test)]
    pub(super) fn walks(&self) -> usize {
        self.walks
    }

    /// What the sections of `snapshot` name, from the last walk when the sections are the same.
    pub(super) fn names(&mut self, snapshot: &GraphicsSnapshot) -> SectionNames {
        if let Some((sections, names)) = &self.last
            && sections.are_those_of(snapshot)
        {
            return names.clone();
        }
        #[cfg(test)]
        {
            self.walks += 1;
        }
        let names = walk(snapshot);
        self.last = Some((Sections::of(snapshot), names.clone()));
        names
    }
}

fn walk(snapshot: &GraphicsSnapshot) -> SectionNames {
    let mut stored = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for properties in snapshot
        .materials
        .values()
        .map(|material| &material.properties)
        .chain(snapshot.renderers.iter().flat_map(RendererView::blocks))
        .chain(snapshot.global.iter().map(|global| &global.properties))
    {
        for (_, slot) in &properties.textures {
            match &slot.texture {
                TextureRef::Asset(identity) => {
                    stored.insert(*identity);
                }
                TextureRef::Render(id) => {
                    targets.insert(*id);
                }
                _ => {}
            }
        }
    }
    if let Some(reflection) = &snapshot.environment.reflection
        && let TextureRef::Asset(identity) = reflection.source()
    {
        stored.insert(*identity);
    }
    SectionNames {
        stored: Arc::new(stored),
        targets: Arc::new(targets),
    }
}
