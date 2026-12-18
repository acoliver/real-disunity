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
    a.shader == b.shader
        && a.keywords == b.keywords
        && a.render_queue == b.render_queue
        && a.properties.same_bits(&b.properties)
        && a.fallback.same_bits(&b.fallback)
        && a.below_globals.same_bits(&b.below_globals)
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

/// Whether two list draws are equal but for the values of their layers, which `changed` notes.
fn same_draw(a: &ListDraw, b: &ListDraw, changed: &mut Changed) -> bool {
    a.renderer == b.renderer
        && a.slot == b.slot
        && a.material == b.material
        && a.pass == b.pass
        && a.instances == b.instances
        && changed.layer(&a.per_draw, &b.per_draw)
}

/// A drawn renderer's fields.
struct DrawnRenderer {
    id: RendererId,
    mesh: MeshId,
    buffer: Option<BufferHandle>,
    layer: u32,
    materials: Vec<MaterialId>,
    block: PropertyLayer,
    slot_blocks: BTreeMap<usize, PropertyLayer>,
    per_draw: PropertyLayer,
}

impl DrawnRenderer {
    fn capture(id: RendererId, renderer: &Renderer, meshes: &MeshTable) -> Self {
        Self {
            id,
            mesh: renderer.mesh,
            buffer: mesh_buffer(meshes, renderer.mesh),
            layer: renderer.layer,
            materials: renderer.materials.to_vec(),
            block: renderer.block.clone(),
            slot_blocks: renderer.slot_blocks.clone(),
            per_draw: renderer.per_draw.clone(),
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
            && changed.layer(&self.per_draw, &renderer.per_draw)
            && changed.layer(&self.block, &renderer.block)
            && same_slot_blocks(&self.slot_blocks, &renderer.slot_blocks, changed)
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

/// The first dependency of a retained list that no longer matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StampMismatch {
    List,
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
    // Pass, instance and per-draw values are compared in same_list. The external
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
            return Err(StampMismatch::List);
        };
        let mut changed = Changed::default();
        // A Weak keeps the allocation identity unique. A copy-on-write edit detaches
        // it. Even on an identity hit, resources outside the list can have changed.
        let unchanged = std::ptr::eq(self.source.as_ptr(), Arc::as_ptr(list))
            || (self.same_list(list, memo, &mut changed) && self.reads_changes(&changed));
        if !unchanged {
            return Err(StampMismatch::List);
        }
        let change = if memo.agrees(&*self.globals, globals, same_globals) {
            ReadChange::Same
        } else {
            self.global_reads.compare(memo, &self.globals, globals)
        };
        if change == ReadChange::Differs {
            return Err(StampMismatch::Globals);
        }
        self.validate_rest(env, memo, (record, list), &mut changed)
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
    ) -> Result<(), StampMismatch> {
        if self.state_names != env.state_names {
            return Err(StampMismatch::StateNames);
        }
        if self.record != RecordKey::read(env.textures, env.frame, record) {
            return Err(StampMismatch::Record);
        }
        if !(self.draws_match(env, memo, list, changed) && self.reads_changes(changed)) {
            return Err(StampMismatch::Draws);
        }
        if !self.world_matches(env) {
            return Err(StampMismatch::World);
        }
        Ok(())
    }

    fn same_list(
        &self,
        list: &super::frame::DrawList,
        memo: &mut Interned,
        changed: &mut Changed,
    ) -> bool {
        let held = &self.list;
        held.camera_ui == list.camera_ui
            && held.target == list.target
            && held.raster == list.raster
            && held.front_face == list.front_face
            && held.draws.len() == list.draws.len()
            && held
                .draws
                .iter()
                .zip(&list.draws)
                .all(|(a, b)| same_draw(a, b, changed))
            && (Arc::ptr_eq(&held.values, &list.values)
                || memo.agrees(&*held.values, &*list.values, PropertyLayer::same_bits)
                || changed.layer(&held.values, &list.values))
    }

    fn draws_match(
        &self,
        env: &Env<'_>,
        memo: &mut Interned,
        list: &super::frame::DrawList,
        changed: &mut Changed,
    ) -> bool {
        self.draws.iter().all(|held| {
            let item = &list.draws[held.first_draw];
            let Some(renderer) = env.frame.renderers.get(&item.renderer) else {
                return false;
            };
            let material = match (&held.material, material_of(env.frame, renderer, item)) {
                (None, None) => true,
                (Some((id, held)), Some((now, frame))) => {
                    *id == now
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
mod tests {
    use super::*;
    use crate::unity::offscreen::frame::{Attachments, DrawList, DrawRaster, Instances};
    use crate::unity::shader::PassSelector;

    #[test]
    fn repeated_passes_share_dependencies_but_keep_individual_draw_inputs() {
        let mut frame = OffscreenFrame::default();
        let id = RendererId(7);
        frame.renderers.insert(
            id,
            Renderer {
                mesh: MeshId(3),
                materials: Arc::default(),
                layer: 1,
                block: PropertyLayer::default(),
                slot_blocks: BTreeMap::new(),
                per_draw: PropertyLayer::default(),
            },
        );
        let mut record = Record::Draws(Arc::new(DrawList {
            camera_ui: None,
            target: Attachments::default(),
            raster: DrawRaster::default(),
            values: Arc::default(),
            front_face: wgpu::FrontFace::Ccw,
            draws: (0..4)
                .map(|pass| ListDraw {
                    renderer: id,
                    slot: usize::from(pass == 2),
                    material: (pass == 3).then_some(MaterialId(9)),
                    pass: PassSelector::Index(pass),
                    instances: Instances::Count(1),
                    per_draw: PropertyLayer::default(),
                })
                .collect(),
        }));
        let textures = TextureTable::default();
        let meshes = MeshTable::default();
        let programs = FxHashMap::default();
        let env = Env {
            frame: &frame,
            textures: &textures,
            meshes: &meshes,
            programs: &programs,
            state_names: 0,
        };
        let stamp = ListStamp::capture(
            &env,
            &mut Interned::default(),
            (&record, &frame.globals),
            vec![],
            GlobalReads::All,
        )
        .unwrap();
        assert_eq!(stamp.draws.len(), 3);
        assert_eq!(
            stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
            Ok(Verdict::Exact)
        );
        let independent = match &record {
            Record::Draws(list) => Record::Draws(Arc::new((**list).clone())),
            _ => unreachable!(),
        };
        assert_eq!(
            stamp.validate(
                &env,
                &mut Interned::default(),
                (&independent, &frame.globals)
            ),
            Ok(Verdict::Exact)
        );
        let mut changed = frame.clone();
        changed.renderers.get_mut(&id).unwrap().layer = 2;
        let edited = Env {
            frame: &changed,
            ..env
        };
        assert_eq!(
            stamp.validate(&edited, &mut Interned::default(), (&record, &frame.globals)),
            Err(StampMismatch::Draws)
        );
        let Record::Draws(list) = &mut record else {
            unreachable!()
        };
        Arc::make_mut(list).draws[1].instances = Instances::Count(2);
        assert_eq!(
            stamp.validate(&env, &mut Interned::default(), (&record, &frame.globals)),
            Err(StampMismatch::List)
        );
    }

    #[test]
    fn a_refreshed_stamp_keeps_the_copy_of_a_material_whose_values_did_not_change() {
        let mut frame = OffscreenFrame::default();
        let id = RendererId(7);
        frame.renderers.insert(
            id,
            Renderer {
                mesh: MeshId(3),
                materials: Arc::new(vec![MaterialId(9)]),
                layer: 1,
                block: PropertyLayer::default(),
                slot_blocks: BTreeMap::new(),
                per_draw: PropertyLayer::default(),
            },
        );
        frame.materials.insert(MaterialId(9), Material::default());
        let list = Arc::new(DrawList {
            camera_ui: None,
            target: Attachments::default(),
            raster: DrawRaster::default(),
            values: Arc::default(),
            front_face: wgpu::FrontFace::Ccw,
            draws: vec![ListDraw {
                renderer: id,
                slot: 0,
                material: None,
                pass: PassSelector::Index(0),
                instances: Instances::Count(1),
                per_draw: PropertyLayer::default(),
            }],
        });
        let record = Record::Draws(list.clone());
        let textures = TextureTable::default();
        let meshes = MeshTable::default();
        let programs = FxHashMap::default();
        let env = Env {
            frame: &frame,
            textures: &textures,
            meshes: &meshes,
            programs: &programs,
            state_names: 0,
        };
        let mut stamp = ListStamp::capture(
            &env,
            &mut Interned::default(),
            (&record, &frame.globals),
            vec![],
            GlobalReads::All,
        )
        .unwrap();
        let held = stamp.draws[0].material.clone().unwrap().1;

        // A later build's frame holds its own equal copy of the material.
        let next = frame.clone();
        let env = Env {
            frame: &next,
            ..env
        };
        let refreshed = stamp
            .refresh(&env, &mut Interned::default(), &list)
            .unwrap();
        stamp.adopt_values(refreshed);
        assert!(Arc::ptr_eq(
            &held,
            &stamp.draws[0].material.clone().unwrap().1
        ));

        let mut changed = next.clone();
        changed
            .materials
            .get_mut(&MaterialId(9))
            .unwrap()
            .render_queue = 2;
        let env = Env {
            frame: &changed,
            ..env
        };
        let refreshed = stamp
            .refresh(&env, &mut Interned::default(), &list)
            .unwrap();
        stamp.adopt_values(refreshed);
        let now = stamp.draws[0].material.clone().unwrap().1;
        assert!(!Arc::ptr_eq(&held, &now));
        assert_eq!(now.render_queue, 2);
    }
}
