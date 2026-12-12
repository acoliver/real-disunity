//! The inputs a draw list's built output is a function of, kept as values so a later build can
//! tell whether the list would be built the same.
//!
//! The stamp holds equal copies of the list, the globals in force, each draw's renderer and
//! material, and the revisions of the textures and meshes they name, and the program each draw
//! used. Nothing is a counter that something must remember to bump. The globals and the
//! materials are shared by many lists, so each is copied once for a build and each pair of a copy
//! and the frame's value is compared once for a build.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use crate::ids::{MaterialId, ShaderId, TextureId};
use crate::layers::PropertyLayer;

use super::frame::{GlobalState, ListDraw, Material, OffscreenFrame, Record, Renderer};
use super::meshes::MeshTable;
use super::plan::ProgramEntry;
use super::retained_recipes::{Defaults, DrawnRenderer, TextureStamp, defaults};
use super::selection::RecordKey;
use super::textures::TextureTable;

/// What a build's state offers to compare a stamp with.
pub(super) struct Env<'a> {
    pub(super) frame: &'a OffscreenFrame,
    pub(super) textures: &'a TextureTable,
    pub(super) meshes: &'a MeshTable,
    pub(super) programs: &'a HashMap<(ShaderId, usize, u32), Arc<ProgramEntry>>,
    /// How many render state names the shaders read. The names only grow.
    pub(super) state_names: usize,
}

/// The copies a build made of the frame's shared values, and what it found comparing them.
#[derive(Default)]
pub(super) struct Interned {
    globals: HashMap<usize, Arc<GlobalState>>,
    materials: HashMap<usize, Arc<Material>>,
    verdicts: HashMap<(usize, usize), bool>,
}

fn address<T>(value: &T) -> usize {
    std::ptr::from_ref(value).addr()
}

impl Interned {
    fn globals(&mut self, frame: &GlobalState) -> Arc<GlobalState> {
        let copy = self
            .globals
            .entry(address(frame))
            .or_insert_with(|| Arc::new(frame.clone()));
        Arc::clone(copy)
    }

    fn material(&mut self, frame: &Material) -> Arc<Material> {
        let copy = self
            .materials
            .entry(address(frame))
            .or_insert_with(|| Arc::new(frame.clone()));
        Arc::clone(copy)
    }

    /// Whether `held` equals `frame`, compared once for the pair in a build.
    fn agrees<T: PartialEq>(&mut self, held: &T, frame: &T) -> bool {
        *self
            .verdicts
            .entry((address(frame), address(held)))
            .or_insert_with(|| held == frame)
    }
}

/// A texture's revisions, and whether no frame has written it, which decides a stand-in.
#[derive(PartialEq)]
struct TextureLook {
    stamp: TextureStamp,
    unwritten: bool,
}

impl TextureLook {
    fn read(textures: &TextureTable, id: TextureId) -> Self {
        Self {
            stamp: TextureStamp::read(textures, id),
            unwritten: textures.never_written(id),
        }
    }
}

/// One draw's own inputs.
struct DrawStamp {
    renderer: DrawnRenderer,
    material: Option<(MaterialId, Arc<Material>)>,
    sub_mesh: Option<(u32, u32, i32)>,
}

/// The material a list item draws with, as the planner picks it.
fn material_of<'a>(
    frame: &'a OffscreenFrame,
    renderer: &Renderer,
    item: &ListDraw,
) -> Option<(MaterialId, &'a Material)> {
    let id = item
        .material
        .or_else(|| renderer.materials.get(item.slot).copied())?;
    Some((id, frame.materials.get(&id)?))
}

fn sub_mesh_of(meshes: &MeshTable, renderer: &Renderer, slot: usize) -> Option<(u32, u32, i32)> {
    let sub = meshes.get(renderer.mesh).ok()?.sub_meshes.get(slot)?;
    Some((sub.first, sub.count, sub.base_vertex))
}

pub(super) struct ListStamp {
    record: RecordKey,
    list: super::frame::DrawList,
    globals: Arc<GlobalState>,
    draws: Vec<DrawStamp>,
    textures: Vec<(TextureId, TextureLook)>,
    defaults: Defaults,
    state_names: usize,
    programs: Vec<Arc<ProgramEntry>>,
}

impl ListStamp {
    /// The stamp of the list `record` holds, planned under `globals` with `programs`, or `None`
    /// for a list that names what the frame lacks.
    pub(super) fn capture(
        env: &Env<'_>,
        memo: &mut Interned,
        (record, globals): (&Record, &GlobalState),
        programs: Vec<Arc<ProgramEntry>>,
    ) -> Option<Self> {
        let Record::Draws(list) = record else {
            return None;
        };
        let mut draws = Vec::with_capacity(list.draws.len());
        for item in &list.draws {
            let renderer = env.frame.renderers.get(&item.renderer)?;
            draws.push(DrawStamp {
                renderer: DrawnRenderer::capture(item.renderer, renderer, env.meshes),
                material: material_of(env.frame, renderer, item)
                    .map(|(id, material)| (id, memo.material(material))),
                sub_mesh: sub_mesh_of(env.meshes, renderer, item.slot),
            });
        }
        let textures = texture_ids(env.frame, list, globals)
            .into_iter()
            .map(|id| (id, TextureLook::read(env.textures, id)))
            .collect();
        Some(Self {
            record: RecordKey::read(env.textures, env.frame, record),
            list: (**list).clone(),
            globals: memo.globals(globals),
            draws,
            textures,
            defaults: defaults(env.frame, env.textures),
            state_names: env.state_names,
            programs,
        })
    }

    /// Whether the list `record` holds, planned under `globals`, is the list this stamp was made
    /// of, with everything it reads equal.
    pub(super) fn matches(
        &self,
        env: &Env<'_>,
        memo: &mut Interned,
        (record, globals): (&Record, &GlobalState),
    ) -> bool {
        let Record::Draws(list) = record else {
            return false;
        };
        self.same_list(list, memo)
            && memo.agrees(&*self.globals, globals)
            && self.state_names == env.state_names
            && self.record == RecordKey::read(env.textures, env.frame, record)
            && self.draws_match(env, memo, list)
            && self.world_matches(env)
    }

    fn same_list(&self, list: &super::frame::DrawList, memo: &mut Interned) -> bool {
        let held = &self.list;
        held.camera_ui == list.camera_ui
            && held.target == list.target
            && held.raster == list.raster
            && held.front_face == list.front_face
            && held.draws == list.draws
            && (Arc::ptr_eq(&held.values, &list.values)
                || memo.agrees(&*held.values, &*list.values))
    }

    fn draws_match(
        &self,
        env: &Env<'_>,
        memo: &mut Interned,
        list: &super::frame::DrawList,
    ) -> bool {
        self.draws.iter().zip(&list.draws).all(|(held, item)| {
            let Some(renderer) = env.frame.renderers.get(&item.renderer) else {
                return false;
            };
            let material = match (&held.material, material_of(env.frame, renderer, item)) {
                (None, None) => true,
                (Some((id, held)), Some((now, frame))) => *id == now && memo.agrees(&**held, frame),
                _ => false,
            };
            material
                && held.renderer.matches(item.renderer, renderer, env.meshes)
                && held.sub_mesh == sub_mesh_of(env.meshes, renderer, item.slot)
        })
    }

    /// Whether the textures, defaults and programs the draws used are as they were.
    fn world_matches(&self, env: &Env<'_>) -> bool {
        self.defaults == defaults(env.frame, env.textures)
            && self
                .textures
                .iter()
                .all(|(id, held)| TextureLook::read(env.textures, *id) == *held)
            && self.programs.iter().all(|entry| {
                env.programs
                    .get(&entry.key)
                    .is_some_and(|held| Arc::ptr_eq(held, entry))
            })
    }
}

/// The textures any layer a list's draws read names.
fn texture_ids(
    frame: &OffscreenFrame,
    list: &super::frame::DrawList,
    globals: &GlobalState,
) -> BTreeSet<TextureId> {
    let mut layers: Vec<&PropertyLayer> = vec![&list.values, &globals.values];
    for item in &list.draws {
        layers.push(&item.per_draw);
        let Some(renderer) = frame.renderers.get(&item.renderer) else {
            continue;
        };
        layers.extend([&renderer.per_draw, &renderer.block]);
        layers.extend(renderer.slot_blocks.values());
        if let Some((_, material)) = material_of(frame, renderer, item) {
            layers.extend([
                &material.properties,
                &material.fallback,
                &material.below_globals,
            ]);
        }
    }
    layers
        .iter()
        .flat_map(|layer| layer.textures.values().map(|input| input.texture))
        .collect()
}
