//! The inputs a draw list's built output is a function of, kept as values so a later build can
//! tell whether the list would be built the same.
//!
//! The stamp holds equal copies of the list, the globals in force, each draw's renderer and
//! material, and the revisions of the textures and meshes they name, and the program each draw
//! used. The globals and materials are copied once for a build. Exact value equality is shared
//! across lists; each list checks its own global reads when exact equality fails.

use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::ids::{MaterialId, MeshId, RendererId, ShaderId, TextureId};
use crate::layers::PropertyLayer;
use crate::resources::BufferHandle;
use crate::sampler::SamplerState;

use super::frame::{GlobalState, ListDraw, Material, OffscreenFrame, Record, Renderer};
use super::global_diff::GlobalDiff;
use super::list_globals::{GlobalReads, ReadChange};
use super::list_values::Changed;
use super::meshes::MeshTable;
use super::plan::ProgramEntry;
use super::selection::{RecordKey, TextureRevision};
use super::textures::TextureTable;

/// What a build's state offers to compare a stamp with.
pub(super) struct Env<'a> {
    pub(super) frame: &'a OffscreenFrame,
    pub(super) textures: &'a TextureTable,
    pub(super) meshes: &'a MeshTable,
    pub(super) programs: &'a FxHashMap<(ShaderId, usize, u32), Arc<ProgramEntry>>,
    /// How many render state names the shaders read. The names only grow.
    pub(super) state_names: usize,
}

/// The copies a build made of the frame's shared values, and what it found comparing them.
#[derive(Default)]
pub(super) struct Interned {
    globals: FxHashMap<usize, Arc<GlobalState>>,
    materials: FxHashMap<usize, Arc<Material>>,
    verdicts: FxHashMap<(usize, usize), bool>,
    diffs: FxHashMap<(usize, usize), Arc<GlobalDiff>>,
    /// How many global diffs this build computed.
    #[cfg(test)]
    pub(super) diff_computes: usize,
}

fn address<T>(value: &T) -> usize {
    std::ptr::from_ref(value).addr()
}

impl Interned {
    pub(super) fn globals(&mut self, frame: &GlobalState) -> Arc<GlobalState> {
        let copy = self
            .globals
            .entry(address(frame))
            .or_insert_with(|| Arc::new(frame.clone()));
        Arc::clone(copy)
    }

    /// The build's copy of the frame's material, which is `held` when that has the same values.
    fn material_like(&mut self, frame: &Material, held: Option<&Arc<Material>>) -> Arc<Material> {
        if let Some(copy) = self.materials.get(&address(frame)) {
            return Arc::clone(copy);
        }
        let copy = match held {
            Some(held) if self.agrees(&**held, frame, same_material) => Arc::clone(held),
            _ => Arc::new(frame.clone()),
        };
        self.materials.insert(address(frame), Arc::clone(&copy));
        copy
    }

    /// Whether `held` and `frame` agree by `same`, compared once for the pair in a build.
    fn agrees<T>(&mut self, held: &T, frame: &T, same: impl FnOnce(&T, &T) -> bool) -> bool {
        *self
            .verdicts
            .entry((address(frame), address(held)))
            .or_insert_with(|| same(held, frame))
    }

    /// The global diff of the `held` and `current` pair, computed once for the pair in a build.
    pub(super) fn diff(&mut self, held: &GlobalState, current: &GlobalState) -> Arc<GlobalDiff> {
        let key = (address(current), address(held));
        if let Some(diff) = self.diffs.get(&key) {
            return Arc::clone(diff);
        }
        #[cfg(test)]
        {
            self.diff_computes += 1;
        }
        let diff = Arc::new(super::global_diff::of(held, current));
        self.diffs.insert(key, Arc::clone(&diff));
        diff
    }
}

/// Whether two global states are equal, comparing every property value by its bits.
fn same_globals(a: &GlobalState, b: &GlobalState) -> bool {
    a.keywords == b.keywords && a.values.same_bits(&b.values)
}

/// Whether two materials are equal, comparing every property value by its bits.
fn same_material(a: &Material, b: &Material) -> bool {
    (a.revision != 0 && a.revision == b.revision)
        || (a.shader == b.shader
            && a.keywords == b.keywords
            && a.render_queue == b.render_queue
            && a.properties.same_bits(&b.properties)
            && a.fallback.same_bits(&b.fallback)
            && a.below_globals.same_bits(&b.below_globals))
}

fn same_slot_blocks(
    a: &BTreeMap<usize, PropertyLayer>,
    b: &BTreeMap<usize, PropertyLayer>,
    changed: &mut Changed,
) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((a_slot, a), (b_slot, b))| a_slot == b_slot && changed.layer(a, b))
}

/// The material overrides of a list's draws that name a new material since the stamp was taken.
/// A game that makes a material again each update, with the same content, gives its draws a new
/// id each time; the held draw's material is then compared with the new one by content.
#[derive(Default)]
struct MaterialMoves(Vec<(MaterialId, MaterialId)>);

impl MaterialMoves {
    /// Whether a draw's held and current material overrides correspond, noting a move to a new id.
    /// One held material moves to one current material.
    fn follow(&mut self, held: Option<MaterialId>, now: Option<MaterialId>) -> bool {
        match (held, now) {
            _ if held == now => true,
            (Some(held), Some(now)) => {
                if let Some(to) = self.to(held) {
                    return to == now;
                }
                self.0.push((held, now));
                true
            }
            _ => false,
        }
    }

    /// The material `held` moved to, if it moved.
    fn to(&self, held: MaterialId) -> Option<MaterialId> {
        self.0
            .iter()
            .find(|(from, _)| *from == held)
            .map(|(_, to)| *to)
    }

    /// Whether every draw that kept a material that moved moved with it, so draws that shared a
    /// material still share one.
    fn consistent(&self, held: &[ListDraw], now: &[ListDraw]) -> bool {
        self.0.is_empty()
            || held
                .iter()
                .zip(now)
                .all(|(a, b)| a.material.map(|id| self.to(id).unwrap_or(id)) == b.material)
    }
}

/// Whether two list draws draw the same renderer slot with the same material override, or one
/// that `moves` lets move to a new id, pass and instances. The values of their layers are compared
/// by [`Changed::layer`].
fn same_draw(a: &ListDraw, b: &ListDraw, moves: &mut MaterialMoves) -> bool {
    a.renderer == b.renderer
        && a.slot == b.slot
        && moves.follow(a.material, b.material)
        && a.pass == b.pass
        && a.instances == b.instances
}

/// A drawn renderer's fields.
struct DrawnRenderer {
    id: RendererId,
    revision: u64,
    mesh: MeshId,
    buffer: Option<BufferHandle>,
    layer: u32,
    materials: Vec<MaterialId>,
    block: Option<PropertyLayer>,
    slot_blocks: Option<BTreeMap<usize, PropertyLayer>>,
    per_draw: Option<PropertyLayer>,
}

impl DrawnRenderer {
    fn capture(id: RendererId, renderer: &Renderer, meshes: &MeshTable) -> Self {
        Self {
            id,
            revision: renderer.revision,
            mesh: renderer.mesh,
            buffer: mesh_buffer(meshes, renderer.mesh),
            layer: renderer.layer,
            materials: renderer.materials.to_vec(),
            block: Some(renderer.block.clone()),
            slot_blocks: Some(renderer.slot_blocks.clone()),
            per_draw: Some(renderer.per_draw.clone()),
        }
    }

    /// Whether the renderer is the one captured but for the values of its layers, which
    /// `changed` notes.
    fn matches(
        &self,
        (id, renderer): (RendererId, &Renderer),
        meshes: &MeshTable,
        changed: &mut Changed,
    ) -> bool {
        self.id == id
            && self.mesh == renderer.mesh
            && self.layer == renderer.layer
            && self.materials == renderer.materials.as_slice()
            && self.buffer == mesh_buffer(meshes, renderer.mesh)
            && (self.revision != 0 && self.revision == renderer.revision
                || self
                    .per_draw
                    .as_ref()
                    .is_some_and(|held| changed.layer(held, &renderer.per_draw))
                    && self
                        .block
                        .as_ref()
                        .is_some_and(|held| changed.layer(held, &renderer.block))
                    && self
                        .slot_blocks
                        .as_ref()
                        .is_some_and(|held| same_slot_blocks(held, &renderer.slot_blocks, changed)))
    }
}

fn mesh_buffer(meshes: &MeshTable, mesh: MeshId) -> Option<BufferHandle> {
    meshes.get(mesh).ok().map(|info| info.buffer)
}

/// A texture's storage, generation and sampler, which decide what a draw that reads it binds.
#[derive(PartialEq)]
struct TextureStamp {
    revision: Option<TextureRevision>,
    sampler: Option<SamplerState>,
}

impl TextureStamp {
    fn read(textures: &TextureTable, id: TextureId) -> Self {
        Self {
            revision: TextureRevision::read(textures, id),
            sampler: textures.get(id).ok().and_then(|info| info.sampler),
        }
    }
}

/// The frame's undeclared texture defaults with their revisions.
#[derive(PartialEq)]
struct Defaults([Option<(TextureId, Option<TextureRevision>)>; 3]);

fn defaults(frame: &OffscreenFrame, textures: &TextureTable) -> Defaults {
    let undeclared = frame.undeclared_textures;
    Defaults(
        [undeclared.d2, undeclared.cube, undeclared.d3]
            .map(|id| id.map(|id| (id, TextureRevision::read(textures, id)))),
    )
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
    first_draw: usize,
    renderer: DrawnRenderer,
    material: Option<(MaterialId, Arc<Material>)>,
    sub_mesh: Option<(u32, u32, i32)>,
}

/// The material a list item draws with, as the planner picks it.
pub(super) fn material_of<'a>(
    frame: &'a OffscreenFrame,
    renderer: &Renderer,
    item: &ListDraw,
) -> Option<(MaterialId, &'a Material)> {
    let id = item
        .material
        .or_else(|| renderer.materials.get(item.slot).copied())?;
    Some((id, frame.materials.get(&id)?))
}

/// The copy `held` keeps of material `id`, if a held draw used it.
fn held_material(held: &[DrawStamp], id: MaterialId) -> Option<&Arc<Material>> {
    held.iter()
        .filter_map(|draw| draw.material.as_ref())
        .find(|(held_id, _)| *held_id == id)
        .map(|(_, material)| material)
}

fn sub_mesh_of(meshes: &MeshTable, renderer: &Renderer, slot: usize) -> Option<(u32, u32, i32)> {
    let sub = meshes.get(renderer.mesh).ok()?.sub_meshes.get(slot)?;
    Some((sub.first, sub.count, sub.base_vertex))
}

/// Why a retained list no longer is the list in the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListMismatch {
    /// The record is not a draw list, or its camera UI, target, raster, front face or number of
    /// draws differ.
    Shape,
    /// The draws are as many but one differs in renderer, slot, material override, pass or
    /// instances, which includes a reordering.
    Draws,
    /// Shape and draws agree and values differ that more than constants read.
    Values,
}

/// The first dependency of a retained list that no longer matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StampMismatch {
    List(ListMismatch),
    Globals,
    StateNames,
    Record,
    Draws,
    World,
}

/// What a list that passed validation needs of the build before it is replayed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Everything the list reads is as it was.
    Exact,
    /// Only the values of globals its constants read differ: those constants must be packed
    /// again.
    Repack,
    /// Values of the layers of its draws differ, and of globals perhaps, and only constants read
    /// them: every constant block must be packed again, and the stamp takes the new values.
    RepackValues,
}

/// What a stamp holds of a list and its draws, copied again when the list is packed again under
/// other values.
pub(super) struct Refreshed {
    list: super::frame::DrawList,
    source: std::sync::Weak<super::frame::DrawList>,
    draws: Vec<DrawStamp>,
}

/// The inputs of the draws of `list`, one for each renderer, slot and override it uses.
fn capture_draws(
    env: &Env<'_>,
    memo: &mut Interned,
    list: &super::frame::DrawList,
    held: &[DrawStamp],
) -> Option<Vec<DrawStamp>> {
    // Pass, instance and per-draw values are compared in list_mismatch. The external
    // dependencies below are identical for each use of this renderer, slot and override.
    let mut draws = Vec::new();
    let mut seen = FxHashSet::default();
    for (first_draw, item) in list.draws.iter().enumerate() {
        if list.draws.len() > 1 && !seen.insert((item.renderer, item.slot, item.material)) {
            continue;
        }
        let renderer = env.frame.renderers.get(&item.renderer)?;
        draws.push(DrawStamp {
            first_draw,
            renderer: DrawnRenderer::capture(item.renderer, renderer, env.meshes),
            material: material_of(env.frame, renderer, item)
                .map(|(id, material)| (id, memo.material_like(material, held_material(held, id)))),
            sub_mesh: sub_mesh_of(env.meshes, renderer, item.slot),
        });
    }
    Some(draws)
}

pub(super) struct ListStamp {
    record: RecordKey,
    list: super::frame::DrawList,
    source: std::sync::Weak<super::frame::DrawList>,
    globals: Arc<GlobalState>,
    global_reads: GlobalReads,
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
        global_reads: GlobalReads,
    ) -> Option<Self> {
        let Record::Draws(list) = record else {
            return None;
        };
        let draws = capture_draws(env, memo, list, &[])?;
        let textures = texture_ids(env.frame, list, globals)
            .into_iter()
            .map(|id| (id, TextureLook::read(env.textures, id)))
            .collect();
        Some(Self {
            record: RecordKey::read(env.textures, env.frame, record),
            list: (**list).clone(),
            // Do not keep the adapter's recyclable draw vector alive.
            source: Arc::downgrade(list),
            globals: memo.globals(globals),
            global_reads,
            draws,
            textures,
            defaults: defaults(env.frame, env.textures),
            state_names: env.state_names,
            programs,
        })
    }

    /// Whether any authored draw names this shader, including draws that emitted no packet.
    pub(super) fn names_shader(&self, shader: ShaderId) -> bool {
        self.draws.iter().any(|draw| {
            draw.material
                .as_ref()
                .is_some_and(|(_, material)| material.shader == Some(shader))
        })
    }

    /// Takes the globals the list was repacked under as those it was built with.
    pub(super) fn adopt_globals(&mut self, globals: Arc<GlobalState>) {
        self.globals = globals;
    }

    /// Takes the list and draw inputs the list was repacked under as those it was built with.
    /// What the stamp takes when `list` is packed again under other values. A material whose
    /// values are bit for bit the ones the stamp holds keeps the stamp's copy, so an unchanged
    /// material is compared, not copied, in each build.
    pub(super) fn refresh(
        &self,
        env: &Env<'_>,
        memo: &mut Interned,
        list: &Arc<super::frame::DrawList>,
    ) -> Option<Refreshed> {
        Some(Refreshed {
            list: (**list).clone(),
            source: Arc::downgrade(list),
            draws: capture_draws(env, memo, list, &self.draws)?,
        })
    }

    pub(super) fn adopt_values(&mut self, refreshed: Refreshed) {
        self.list = refreshed.list;
        self.source = refreshed.source;
        self.draws = refreshed.draws;
    }

    /// Checks the list under `globals`, stopping at its first differing dependency. A list whose
    /// only difference is in the values its constants read is checked against every other
    /// dependency too, and a failure of any is reported as the globals' change.
    pub(super) fn validate(
        &self,
        env: &Env<'_>,
        memo: &mut Interned,
        (record, globals): (&Record, &GlobalState),
    ) -> Result<Verdict, StampMismatch> {
        let Record::Draws(list) = record else {
            return Err(StampMismatch::List(ListMismatch::Shape));
        };
        let mut changed = Changed::default();
        let mut moves = MaterialMoves::default();
        // A Weak keeps the allocation identity unique. A copy-on-write edit detaches
        // it. Even on an identity hit, resources outside the list can have changed.
        if !std::ptr::eq(self.source.as_ptr(), Arc::as_ptr(list)) {
            if let Some(why) = self.list_mismatch(list, memo, &mut changed, &mut moves) {
                return Err(StampMismatch::List(why));
            }
            if !self.reads_changes(&changed) {
                return Err(StampMismatch::List(ListMismatch::Values));
            }
        }
        let change = if memo.agrees(&*self.globals, globals, same_globals) {
            ReadChange::Same
        } else {
            self.global_reads.compare(memo, &self.globals, globals)
        };
        if change == ReadChange::Differs {
            return Err(StampMismatch::Globals);
        }
        self.validate_rest(env, memo, (record, list), &mut changed, &moves)
            .map_err(|why| {
                if change == ReadChange::Constants {
                    StampMismatch::Globals
                } else {
                    why
                }
            })?;
        Ok(match (change, changed.is_empty()) {
            (_, false) => Verdict::RepackValues,
            (ReadChange::Same, true) => Verdict::Exact,
            (_, true) => Verdict::Repack,
        })
    }

    /// Whether the values that differ in the layers of the draws are read only by constants.
    fn reads_changes(&self, changed: &Changed) -> bool {
        changed.is_empty() || self.global_reads.reads_only_as_constants(changed)
    }

    fn validate_rest(
        &self,
        env: &Env<'_>,
        memo: &mut Interned,
        (record, list): (&Record, &super::frame::DrawList),
        changed: &mut Changed,
        moves: &MaterialMoves,
    ) -> Result<(), StampMismatch> {
        if self.state_names != env.state_names {
            return Err(StampMismatch::StateNames);
        }
        if self.record != RecordKey::read(env.textures, env.frame, record) {
            return Err(StampMismatch::Record);
        }
        if !(self.draws_match(env, memo, list, changed, moves) && self.reads_changes(changed)) {
            return Err(StampMismatch::Draws);
        }
        if !self.world_matches(env) {
            return Err(StampMismatch::World);
        }
        Ok(())
    }

    /// Why `list` is not the list held, or `None` when it is but for values that `changed` notes.
    fn list_mismatch(
        &self,
        list: &super::frame::DrawList,
        memo: &mut Interned,
        changed: &mut Changed,
        moves: &mut MaterialMoves,
    ) -> Option<ListMismatch> {
        let held = &self.list;
        let same_shape = held.camera_ui == list.camera_ui
            && held.target == list.target
            && held.raster == list.raster
            && held.front_face == list.front_face
            && held.draws.len() == list.draws.len();
        if !same_shape {
            return Some(ListMismatch::Shape);
        }
        if !(held
            .draws
            .iter()
            .zip(&list.draws)
            .all(|(a, b)| same_draw(a, b, moves))
            && moves.consistent(&held.draws, &list.draws))
        {
            return Some(ListMismatch::Draws);
        }
        let same_values = held
            .draws
            .iter()
            .zip(&list.draws)
            .all(|(a, b)| changed.layer(&a.per_draw, &b.per_draw))
            && (Arc::ptr_eq(&held.values, &list.values)
                || memo.agrees(&*held.values, &*list.values, PropertyLayer::same_bits)
                || changed.layer(&held.values, &list.values));
        (!same_values).then_some(ListMismatch::Values)
    }

    fn draws_match(
        &self,
        env: &Env<'_>,
        memo: &mut Interned,
        list: &super::frame::DrawList,
        changed: &mut Changed,
        moves: &MaterialMoves,
    ) -> bool {
        self.draws.iter().all(|held| {
            let item = &list.draws[held.first_draw];
            let Some(renderer) = env.frame.renderers.get(&item.renderer) else {
                return false;
            };
            let material = match (&held.material, material_of(env.frame, renderer, item)) {
                (None, None) => true,
                (Some((id, held)), Some((now, frame))) => {
                    (*id == now || moves.to(*id) == Some(now))
                        && (memo.agrees(&**held, frame, same_material)
                            || changed.material(held, frame))
                }
                _ => false,
            };
            material
                && held
                    .renderer
                    .matches((item.renderer, renderer), env.meshes, changed)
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

#[cfg(test)]
#[path = "list_stamp_test.rs"]
mod tests;
