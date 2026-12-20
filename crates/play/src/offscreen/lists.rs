//! Culling results and renderer lists.
//!
//! A culling record names a camera's layer mask and view volume; the host keeps the renderers of
//! the snapshot that it admits. A renderer list is made from one culling result under filters,
//! and the draw record that names it resolves it at its place in the frame: the host takes the
//! culled renderers the filters admit, orders them, and makes one [`DrawList`] record into the
//! targets bound at that place, with the view the script set up last.
//!
//! What the host can and cannot filter on follows what the world records. A renderer has a layer,
//! a matrix, a mesh, a material for each slot and a sorting layer and order, so a list filters on
//! the layer mask, the render queue and the passes the material's shader has, and sorts on the
//! sorting layer and order. A drawing list also tests the renderer's rendering-layer mask against
//! its own by nonzero bit intersection. The objects filter, light index and per-object data are
//! read and not applied. Planes and a split's sphere are tested against the
//! box of the renderer's mesh, moved by its matrix; a mesh with no box is tested as the point its
//! matrix places it at. A shadow list leaves out a renderer that casts no shadow, and a drawing
//! list leaves out one that only casts shadows (`ShadowsOnly`), which a shadow list keeps. A
//! shadow list tests the sphere only when the split has no planes: the planes of a directional
//! split bound the casters, which reach toward the light past the sphere that wraps the receivers.
//! A shadow list takes its casters from every renderer the culling record's layer mask keeps,
//! those outside the camera's planes included, since a caster out of the camera's view shadows
//! what the camera sees.
//!
//! A drawing list names the `LightMode` values of the passes it draws, in order of preference. A
//! pass with no `LightMode` counts as `SRPDefaultUnlit` for a list (a camera counts it as
//! `Always`), so the Old World shaders whose passes carry no tag are drawn by the lists that name
//! `SRPDefaultUnlit` and left out of the rest.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use glam::Vec3;
use worldrunner_render_program::ids::RendererId;
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::frame::Attachments;
use worldrunner_render_program::unity::offscreen::frame::DrawList;
use worldrunner_render_program::unity::offscreen::frame::DrawRaster;
use worldrunner_render_program::unity::offscreen::frame::Instances;
use worldrunner_render_program::unity::offscreen::frame::ListDraw;
use worldrunner_render_program::unity::offscreen::frame::Record;
use worldrunner_render_program::unity::shader::PassSelector;
use worldrunner_render_program::unity::shader::tag_values_match;
use worldrunner_world_simulation::graphics::RendererView;
use worldrunner_world_simulation::graphics::{RendererListDesc, RendererMesh};
use worldrunner_world_simulation::shadows::CASTS_NO_SHADOW;
use worldrunner_world_simulation::shadows::SHADOWS_ONLY;

use super::bounds::enclosing_sphere;
use super::bounds::outside_planes;
use super::bounds::touches_sphere;
use super::census_text;
use super::frame::LIST_UNTAGGED_LIGHT_MODE;
use super::frame::Mapper;
use super::frame::PASS_TAG;
use super::frame::RendererSkip;
use super::frame::ShaderInfo;
use super::frame::Skip;
use super::light_data::MainLight;
use super::light_data::has_layer;
use super::light_data::item_layer;
use super::light_data::item_lit;
use super::script::Culled;

/// The `LightMode` value of the passes that draw a shadow caster into a shadow map. The names of
/// the passes of the Old World player's shaders come from the decoded pass tags, which the report
/// lists as `shader pass tag` in its census; this is the one of them that the shadow lists name.
pub const SHADOW_CASTER: &str = "ShadowCaster";

const LAYER_MASK: &str = "layer mask";
const RENDERING_LAYER_MASK: &str = "rendering layer mask";
const QUEUE_RANGE: &str = "render queue range";
const NO_TAGGED_PASS: &str = "no pass with the list's tags";
const MATERIAL_UNAVAILABLE: &str = "material or shader unavailable";
const OVERRIDE_UNAVAILABLE: &str = "override material unavailable";
const OUTSIDE_SPHERE: &str = "outside the split's sphere";
const OUTSIDE_PLANES: &str = "outside the split's planes";
const NO_CASTER_PASS: &str = "no shadow caster pass";
const NO_SHADOW_CAST: &str = "casts no shadow";
const SHADOWS_ONLY_LEFT_OUT: &str = "casts shadows only";

/// The winding that counts as a front face for every draw the player plans: camera renders, lists,
/// mesh and procedural draws. It follows from the clip-space Y the stages write (see
/// `camera::clip_from_gl`).
pub(super) const IMAGE_FRONT_FACE: wgpu::FrontFace = wgpu::FrontFace::Ccw;

/// The lit pattern of a main light over every layer, in two halves: the
/// ordinary-layer pattern and the rendering-layer pattern. The pattern is
/// a function of the picked light's culling and rendering masks, so a
/// change to either changes the key.
fn main_key(main: &MainLight) -> (bool, u32, u32) {
    let mut ordinary = 0u32;
    let mut rendering = 0u32;
    for layer in 0..32u32 {
        if main.affects(layer).is_some_and(|lit| lit) {
            ordinary |= 1u32 << layer;
        }
        if main
            .affects_rendering_layer(layer, u32::MAX)
            .is_some_and(|lit| lit)
        {
            rendering |= 1u32 << layer;
        }
    }
    (main.affects(0).is_some(), ordinary, rendering)
}

impl ShaderInfo {
    /// Whether a pass of the shader has the `LightMode` value `mode`, by the rule that selects
    /// the pass ([`tag_values_match`]).
    pub(super) fn has_light_mode(&self, mode: &str) -> bool {
        self.light_modes
            .iter()
            .any(|held| tag_values_match(held, mode))
    }

    /// The first of a list's `tags` that a pass of the shader has, which names the pass the list
    /// draws. A pass with no `LightMode` has [`LIST_UNTAGGED_LIGHT_MODE`]; a pass tagged with
    /// another value, `Always` included, keeps it. [`list_pass_selector`] picks the pass by the
    /// same rule.
    pub(super) fn list_tag<'t>(&self, tags: &'t [String]) -> Option<&'t String> {
        tags.iter().find(|tag| {
            self.has_light_mode(tag)
                || (self.has_untagged && tag_values_match(LIST_UNTAGGED_LIGHT_MODE, tag))
        })
    }
}

/// The passes a drawing list with `tags` draws: the first pass with the first of the tags that
/// any pass has, a pass with no `LightMode` counting as [`LIST_UNTAGGED_LIGHT_MODE`].
pub(super) fn list_pass_selector(tags: &[String]) -> PassSelector {
    PassSelector::TagWithUntagged {
        key: PASS_TAG.to_owned(),
        values: tags.to_vec(),
        untagged: LIST_UNTAGGED_LIGHT_MODE.to_owned(),
    }
}

/// One draw a list is going to make, before it is ordered.
pub(in crate::offscreen) struct Candidate {
    renderer: usize,
    slot: usize,
    queue: i32,
    /// The renderer's sorting layer id and order within it.
    sorting: (i32, i32),
    distance: f32,
}

struct DrawingFilter<'a> {
    layers: u32,
    rendering_layers: u32,
    queues: std::ops::RangeInclusive<i32>,
    pass_tags: &'a [String],
    /// The tag an override material's draws are counted under, built once for the list.
    override_tag: Option<String>,
}

#[derive(Clone, Copy)]
struct RetainedInputs<'a> {
    position: usize,
    desc: &'a RendererListDesc,
    culled: &'a Arc<Culled>,
    mask: u32,
    target: &'a Attachments,
    raster: &'a DrawRaster,
    values: &'a Arc<PropertyLayer>,
    eye: Vec3,
    main: &'a MainLight,
}

#[derive(Clone, Copy)]
enum ItemLightFactor {
    OrdinaryLayer,
    RenderingLayer,
}

impl<'a> Mapper<'a> {
    /// Keeps the renderers the culling record at `record` admits: those of its set, which the world
    /// fixed when the script culled on the layers of `mask`, that are not wholly outside one of
    /// `planes`. The world makes a set for every cull; a record without one keeps nothing. The
    /// renderers of the mask that the planes drop are kept apart for the shadow lists, which cast
    /// from outside the camera's view; they come from the same set, so a caster that was not
    /// drawable when the record was made stays out.
    pub(super) fn cull(&mut self, record: usize, id: u64, mask: u32, planes: &[[f32; 4]]) {
        let snapshot = self.snapshot;
        let candidates = snapshot.record_renderers(record).unwrap_or_default();
        let candidate_inputs: Vec<(usize, Option<u64>)> = candidates
            .iter()
            .map(|&index| {
                let index = index as usize;
                (index, snapshot.renderer_revisions.get(index).copied())
            })
            .collect();
        if let Some(held) = self.storage.retained_culls.get(&id)
            && held.record == record
            && held.mask == mask
            && held.planes.len() == planes.len()
            && held.planes.iter().zip(planes).all(|(held, plane)| {
                held.iter()
                    .zip(plane)
                    .all(|(held, current)| held.to_bits() == current.to_bits())
            })
            && held.candidates == candidate_inputs
        {
            let report = &mut self.report.lists;
            report.culls += 1;
            report.kept += held.kept;
            report.out_by_planes += held.out_by_planes;
            self.script.culls.insert(id, Arc::clone(&held.culled));
            self.script.cull_masks.insert(id, mask);
            return;
        }
        let mut by_planes = 0;
        let mut culled = Culled::default();
        for &index in candidates {
            let index = index as usize;
            let view = &snapshot.renderers[index];
            if !planes.is_empty() && {
                let (corners, held) = self.corners_of(view);
                outside_planes(planes, &corners[..held])
            } {
                by_planes += 1;
                culled.outside_view.push(index);
            } else {
                culled.kept.push(index);
            }
        }
        let kept = culled.kept.len();
        let report = &mut self.report.lists;
        report.culls += 1;
        report.kept += kept;
        report.out_by_planes += by_planes;
        self.storage.retained_culls.insert(
            id,
            super::frame::storage::RetainedCull {
                record,
                mask,
                planes: planes.to_vec(),
                candidates: candidate_inputs,
                culled: Arc::new(culled),
                kept,
                out_by_planes: by_planes,
            },
        );
        let culled = Arc::clone(&self.storage.retained_culls[&id].culled);
        self.script.culls.insert(id, culled);
        self.script.cull_masks.insert(id, mask);
    }

    /// The corners of the box of the renderer's mesh in the world, or the point its matrix places
    /// it at.
    fn corners_of(&self, view: &RendererView) -> ([Vec3; 8], usize) {
        match self
            .available
            .mesh_identity(view)
            .and_then(|mesh| self.meshes.bounds(mesh))
        {
            Some(bounds) => (bounds.corners(&view.local_to_world), 8),
            None => ([origin_of(view); 8], 1),
        }
    }

    /// Makes renderer `index` of the snapshot part of the frame when no camera did.
    pub(super) fn list_renderer(&mut self, index: usize) -> Result<(), RendererSkip> {
        if let Some(known) = self.script.renderers.get(index).copied().flatten() {
            return known;
        }
        let snapshot = self.snapshot;
        if self.script.renderers.len() < snapshot.renderers.len() {
            self.script.renderers.resize(snapshot.renderers.len(), None);
        }
        let mut cache = std::mem::take(&mut self.renderer_cache);
        let mapped = self.reused_renderer(
            cache.get_mut(index),
            self.renderer_id(index),
            &snapshot.renderers[index],
        );
        self.renderer_cache = cache;
        if let Err(skip) = mapped {
            *self.report.renderers_skipped.entry(skip).or_default() += 1;
        }
        let result = mapped;
        self.script.renderers[index] = Some(result);
        result
    }

    /// Notes a list for the draw record that names it.
    pub(super) fn create_list(&mut self, id: u64, desc: &RendererListDesc) {
        self.report.lists.created += 1;
        self.script.lists.insert(id, Arc::new(desc.clone()));
    }

    /// Resolves list `id` at this place in the frame into a draw record.
    pub(super) fn draw_list(&mut self, id: u64) -> Result<Vec<Record>, Skip> {
        let started = crate::update_timing::Profile::enabled().then(Instant::now);
        let result = self.draw_list_inner(id);
        if let Some(started) = started {
            self.report.renderer_list_ns += started.elapsed().as_nanos();
            self.report.renderer_list_calls += 1;
        }
        result
    }

    fn draw_list_inner(&mut self, id: u64) -> Result<Vec<Record>, Skip> {
        let desc = self
            .script
            .lists
            .get(&id)
            .map(Arc::clone)
            .ok_or(Skip::UnknownList)?;
        let (RendererListDesc::Draw { cull, .. } | RendererListDesc::Shadow { cull, .. }) = &*desc;
        let culled = self
            .script
            .culls
            .get(cull)
            .map(Arc::clone)
            .ok_or(Skip::UnknownList)?;
        let (target, raster) = self.draw_target()?;
        let (values, eye) = self.current_view()?;
        let mask = self.script.cull_masks.get(cull).copied().unwrap_or(0);
        let main = self.light_memo.main_light(&self.snapshot.lights, mask);
        let inputs = RetainedInputs {
            position: self.storage.retained_list_position,
            desc: &desc,
            culled: &culled,
            mask,
            target: &target,
            raster: &raster,
            values: &values,
            eye,
            main: &main,
        };
        self.storage.retained_list_position += 1;
        if let Some(hit) = self.retained_hit(&inputs) {
            return Ok(hit);
        }
        let counts_before = self.list_counts_snapshot();
        let draws = match &*desc {
            RendererListDesc::Draw { .. } => self.draw_items(&culled.kept, &desc, (eye, &main)),
            RendererListDesc::Shadow { .. } => self.shadow_items(&culled, &desc, &main),
        };
        let mut counts = self.list_counts_delta(counts_before);
        if draws.is_empty() {
            self.report.lists.empty += 1;
            counts.empty = true;
        } else if matches!(*desc, RendererListDesc::Shadow { .. }) {
            self.report.lists.shadow_drawn += 1;
            counts.shadow_drawn = true;
        } else {
            self.report.lists.drawn += 1;
            counts.drawn = true;
        }
        let list = self.retain_list(&inputs, counts, draws);
        if list.draws.is_empty() {
            Ok(Vec::new())
        } else {
            Ok(vec![Record::Draws(list)])
        }
    }

    fn override_material_key(
        &self,
        desc: &RendererListDesc,
    ) -> Option<(worldrunner_world_simulation::graphics::MaterialId, u64, u64)> {
        let RendererListDesc::Draw {
            override_material: Some(id),
            ..
        } = desc
        else {
            return None;
        };
        let material = self.snapshot.materials.get(id)?;
        Some((
            *id,
            material.generation,
            self.available
                .shader_revisions
                .get(&material.shader)
                .copied()
                .unwrap_or(0),
        ))
    }

    /// A snapshot of the list-report counters, taken before a resolution.
    fn list_counts_snapshot(&self) -> (BTreeMap<String, usize>, BTreeMap<String, usize>, usize) {
        (
            self.report.lists.left_out.clone(),
            self.report.lists.draws_by_tag.clone(),
            self.report.lists.shadow_outside_view,
        )
    }

    fn list_counts_delta(
        &self,
        (left_before, tag_before, shadow_before): (
            BTreeMap<String, usize>,
            BTreeMap<String, usize>,
            usize,
        ),
    ) -> super::frame::storage::RetainedCounts {
        let delta = |before: &BTreeMap<String, usize>,
                     now: &BTreeMap<String, usize>|
         -> Vec<(String, usize)> {
            now.iter()
                .filter_map(|(key, count)| {
                    let before = before.get(key).copied().unwrap_or(0);
                    (*count > before).then(|| (key.clone(), *count - before))
                })
                .collect()
        };
        super::frame::storage::RetainedCounts {
            left_out: delta(&left_before, &self.report.lists.left_out),
            draws_by_tag: delta(&tag_before, &self.report.lists.draws_by_tag),
            drawn: false,
            shadow_drawn: false,
            empty: false,
            shadow_outside_view: self.report.lists.shadow_outside_view - shadow_before,
        }
    }

    fn retained_hit(&mut self, inputs: &RetainedInputs<'_>) -> Option<Vec<Record>> {
        let held = self
            .storage
            .retained_lists
            .get_mut(inputs.position)?
            .take()?;
        let result = self.retained_hit_held(&held, inputs);
        self.storage.retained_lists[inputs.position] = Some(held);
        result
    }

    fn retained_hit_held(
        &mut self,
        held: &super::frame::storage::RetainedList,
        inputs: &RetainedInputs<'_>,
    ) -> Option<Vec<Record>> {
        let RetainedInputs {
            desc,
            culled,
            mask,
            target,
            raster,
            values,
            eye,
            main,
            ..
        } = *inputs;
        if held.desc != *desc
            || held.target != *target
            || held.raster != *raster
            || held.cull_mask != mask
            || !Arc::ptr_eq(&held.culled, culled)
            || held.eye_bits != eye.to_array().map(f32::to_bits)
            || held.main != main_key(main)
            || held.override_material != self.override_material_key(desc)
            || !(Arc::ptr_eq(&held.values, values) || held.values.same_bits(values))
        {
            return None;
        }
        if !self.candidates_match(&held.culled, &held.candidates, desc) {
            return None;
        }
        if let RendererListDesc::Draw {
            override_material: Some(id),
            ..
        } = desc
            && self.material(*id, None).is_err()
        {
            return None;
        }
        for (key, count) in &held.counts.left_out {
            census_text::count(&mut self.report.lists.left_out, key, *count);
        }
        for (key, count) in &held.counts.draws_by_tag {
            census_text::count(&mut self.report.lists.draws_by_tag, key, *count);
        }
        if held.counts.empty {
            self.report.lists.empty += 1;
            return Some(Vec::new());
        }
        if held.counts.shadow_drawn {
            self.report.lists.shadow_drawn += 1;
        } else if held.counts.drawn {
            self.report.lists.drawn += 1;
        }
        self.report.lists.shadow_outside_view += held.counts.shadow_outside_view;
        Some(vec![Record::Draws(Arc::clone(&held.list))])
    }

    fn candidates_match(
        &mut self,
        held_culled: &Culled,
        held_candidates: &[super::frame::storage::RetainedCandidate],
        desc: &RendererListDesc,
    ) -> bool {
        let expected_len = match desc {
            RendererListDesc::Draw { .. } => held_culled.kept.len(),
            RendererListDesc::Shadow { .. } => {
                held_culled.kept.len() + held_culled.outside_view.len()
            }
        };
        if expected_len != held_candidates.len() {
            return false;
        }
        let mut expected = candidate_indices(held_culled, desc);
        for candidate in held_candidates {
            let Some(index) = expected.next() else {
                return false;
            };
            if index != candidate.index {
                return false;
            }
            if self.snapshot.renderer_revisions.get(index).copied() != candidate.revision {
                return false;
            }
            let usable = if candidate.usable {
                self.list_renderer(index).is_ok()
            } else {
                self.frame.renderers.contains_key(&RendererId(index as u64))
            };
            if usable != candidate.usable {
                return false;
            }
            if !self.materials_match(index, &candidate.materials) {
                return false;
            }
        }
        expected.next().is_none()
    }

    fn materials_match(
        &self,
        index: usize,
        held_materials: &[(worldrunner_world_simulation::graphics::MaterialId, u64, u64)],
    ) -> bool {
        let view = &self.snapshot.renderers[index];
        let mut held = held_materials.iter();
        for material in view.materials.iter().flatten() {
            let Some((id, generation, shader_revision)) = held.next() else {
                return false;
            };
            let current_generation = self
                .snapshot
                .materials
                .get(material)
                .map_or(0, |held| held.generation);
            let current_shader_revision = self
                .snapshot
                .materials
                .get(material)
                .and_then(|held| self.available.shader_revisions.get(&held.shader).copied())
                .unwrap_or(0);
            if (*id, *generation, *shader_revision)
                != (*material, current_generation, current_shader_revision)
            {
                return false;
            }
        }
        held.next().is_none()
    }

    fn retain_list(
        &mut self,
        inputs: &RetainedInputs<'_>,
        counts: super::frame::storage::RetainedCounts,
        draws: Vec<ListDraw>,
    ) -> Arc<DrawList> {
        let RetainedInputs {
            position,
            desc,
            culled,
            mask,
            target,
            raster,
            values,
            eye,
            main,
        } = *inputs;
        let candidates = self.retained_candidates(desc, culled);
        let list = Arc::new(DrawList {
            camera_ui: None,
            raster: *raster,
            target: target.clone(),
            values: Arc::clone(values),
            front_face: IMAGE_FRONT_FACE,
            draws,
        });
        if self.storage.cache_drain() {
            if self.storage.retained_lists.len() <= position {
                self.storage
                    .retained_lists
                    .resize_with(position + 1, || None);
            }
            self.storage.retained_lists[position] = Some(super::frame::storage::RetainedList {
                desc: desc.clone(),
                target: target.clone(),
                raster: *raster,
                values: Arc::clone(values),
                eye_bits: eye.to_array().map(f32::to_bits),
                main: main_key(main),
                override_material: self.override_material_key(desc),
                culled: Arc::clone(culled),
                cull_mask: mask,
                candidates,
                list: Arc::clone(&list),
                counts,
            });
        }
        list
    }

    fn retained_candidates(
        &self,
        desc: &RendererListDesc,
        culled: &Culled,
    ) -> Vec<super::frame::storage::RetainedCandidate> {
        candidate_indices(culled, desc)
            .map(|index| {
                let view = &self.snapshot.renderers[index];
                let materials = view
                    .materials
                    .iter()
                    .filter_map(|material| {
                        material.map(|id| {
                            let generation = self
                                .snapshot
                                .materials
                                .get(&id)
                                .map_or(0, |held| held.generation);
                            let shader_revision = self
                                .snapshot
                                .materials
                                .get(&id)
                                .and_then(|held| {
                                    self.available.shader_revisions.get(&held.shader).copied()
                                })
                                .unwrap_or(0);
                            (id, generation, shader_revision)
                        })
                    })
                    .collect();
                super::frame::storage::RetainedCandidate {
                    index,
                    revision: self.snapshot.renderer_revisions.get(index).copied(),
                    usable: self.frame.renderers.contains_key(&RendererId(index as u64)),
                    materials,
                }
            })
            .collect()
    }

    fn left_out(&mut self, reason: &str, count: usize) {
        if count > 0 {
            census_text::count(&mut self.report.lists.left_out, reason, count);
        }
    }

    fn drawn_with(&mut self, tag: &str) {
        census_text::count(&mut self.report.lists.draws_by_tag, tag, 1);
    }

    /// The ordinary layers the cull and list both admit. Shadow lists have no extra layer mask.
    fn list_layer_mask(&self, desc: &RendererListDesc) -> u32 {
        let (cull, layers) = match desc {
            RendererListDesc::Draw {
                cull, layer_mask, ..
            } => (cull, *layer_mask),
            RendererListDesc::Shadow { cull, .. } => (cull, u32::MAX),
        };
        self.script.cull_masks.get(cull).copied().unwrap_or(0) & layers
    }

    /// Batches use the same ordinary layer filter as the renderers in their list.
    pub(super) fn batch_layer_allowed(&mut self, list: u64, layer: u32) -> Result<bool, Skip> {
        let desc = self.script.lists.get(&list).ok_or(Skip::UnknownList)?;
        let allowed = has_layer(self.list_layer_mask(desc), layer);
        if !allowed {
            self.left_out(LAYER_MASK, 1);
        }
        Ok(allowed)
    }

    /// The draws of the culled renderers that a drawing list admits, in the order it sorts them.
    fn draw_items(
        &mut self,
        culled: &[usize],
        desc: &RendererListDesc,
        (eye, main): (Vec3, &MainLight),
    ) -> Vec<ListDraw> {
        let RendererListDesc::Draw {
            pass_tags,
            queue_min,
            queue_max,
            rendering_layer_mask,
            sorting,
            override_material,
            override_pass,
            ..
        } = desc
        else {
            return Vec::new();
        };
        let replacement = match override_material.map(|id| self.material(id, None)) {
            None => None,
            Some(Ok(named)) => Some(named),
            Some(Err(_)) => {
                self.left_out(OVERRIDE_UNAVAILABLE, culled.len());
                return Vec::new();
            }
        };
        let selector = Arc::new(if replacement.is_some() {
            PassSelector::Index(usize::try_from(*override_pass).unwrap_or(0))
        } else {
            list_pass_selector(pass_tags)
        });
        let filter = DrawingFilter {
            layers: self.list_layer_mask(desc),
            rendering_layers: *rendering_layer_mask,
            queues: *queue_min..=*queue_max,
            pass_tags,
            override_tag: replacement.map(|_| format!("override pass {override_pass}")),
        };
        let mut candidates = std::mem::take(&mut self.storage.candidates);
        for &index in culled {
            self.add_drawing_candidates(index, &filter, eye, &mut candidates);
        }
        sort(&mut candidates, *sorting);
        self.items(
            candidates,
            replacement,
            &selector,
            main,
            ItemLightFactor::RenderingLayer,
        )
    }

    fn add_drawing_candidates(
        &mut self,
        index: usize,
        filter: &DrawingFilter<'_>,
        eye: Vec3,
        candidates: &mut Vec<Candidate>,
    ) {
        let view = &self.snapshot.renderers[index];
        if !has_layer(filter.layers, view.layer) {
            self.left_out(LAYER_MASK, 1);
            return;
        }
        if view.rendering_layer_mask & filter.rendering_layers == 0 {
            self.left_out(RENDERING_LAYER_MASK, 1);
            return;
        }
        if view.shadow_casting_mode == SHADOWS_ONLY {
            self.left_out(SHADOWS_ONLY_LEFT_OUT, 1);
            return;
        }
        if !self.usable_renderer(index) {
            return;
        }
        let slots = self.frame.renderers[&self.renderer_id(index)]
            .materials
            .len();
        for (slot, material) in view.materials.iter().enumerate().take(slots) {
            let Some(material) = *material else {
                continue;
            };
            let Some((queue, info)) = self.queue_and_modes(view, material) else {
                self.left_out(MATERIAL_UNAVAILABLE, 1);
                continue;
            };
            if !filter.queues.contains(&queue) {
                self.left_out(QUEUE_RANGE, 1);
                continue;
            }
            let tag = if let Some(tag) = &filter.override_tag {
                tag.as_str()
            } else if let Some(tag) = info.list_tag(filter.pass_tags) {
                tag.as_str()
            } else {
                self.left_out(NO_TAGGED_PASS, 1);
                continue;
            };
            self.drawn_with(tag);
            candidates.push(Candidate {
                renderer: index,
                slot,
                queue,
                sorting: (view.sorting_layer, view.sorting_order),
                distance: (sort_origin(view) - eye).length_squared(),
            });
        }
    }

    /// The draws of the renderers inside a shadow split that cast a shadow and have a pass to draw
    /// a caster: the renderers the culling kept, in the order they were culled, then those of its
    /// layer mask that the camera's planes dropped. A caster outside the camera's view can shadow
    /// what the camera sees, so the camera's planes do not bound a shadow list.
    fn shadow_items(
        &mut self,
        culled: &Culled,
        desc: &RendererListDesc,
        main: &MainLight,
    ) -> Vec<ListDraw> {
        let RendererListDesc::Shadow { planes, sphere, .. } = desc else {
            return Vec::new();
        };
        let selector = shadow_selector();
        let mut candidates = std::mem::take(&mut self.storage.candidates);
        let unseen = culled.outside_view.iter().map(|&index| (index, true));
        for (index, outside_view) in culled
            .kept
            .iter()
            .map(|&index| (index, false))
            .chain(unseen)
        {
            if !self.caster_in_split(index, planes, *sphere) || !self.usable_renderer(index) {
                continue;
            }
            let before = candidates.len();
            self.caster_candidates(index, &mut candidates);
            if outside_view && candidates.len() > before {
                self.report.lists.shadow_outside_view += 1;
            }
        }
        self.items(
            candidates,
            None,
            &selector,
            main,
            ItemLightFactor::OrdinaryLayer,
        )
    }

    /// The caster items of renderer `index`: one for each material slot whose shader has a pass
    /// that draws a caster. The slots that have none are counted by the reason.
    fn caster_candidates(&mut self, index: usize, candidates: &mut Vec<Candidate>) {
        let view = &self.snapshot.renderers[index];
        let slots = self.frame.renderers[&self.renderer_id(index)]
            .materials
            .len();
        for (slot, material) in view.materials.iter().enumerate().take(slots) {
            let Some(material) = *material else {
                continue;
            };
            let Some((queue, info)) = self.queue_and_modes(view, material) else {
                self.left_out(MATERIAL_UNAVAILABLE, 1);
                continue;
            };
            if !info.has_light_mode(SHADOW_CASTER) {
                self.left_out(NO_CASTER_PASS, 1);
                continue;
            }
            self.drawn_with(SHADOW_CASTER);
            candidates.push(Candidate {
                renderer: index,
                slot,
                queue,
                sorting: (0, 0),
                distance: 0.0,
            });
        }
    }

    /// Whether renderer `index` casts a shadow into a split, counting it by the reason when it
    /// does not. The planes bound the casters, so a split with planes tests only them; the sphere
    /// wraps the receivers of a directional split and so serves only a split without planes.
    fn caster_in_split(&mut self, index: usize, planes: &[[f32; 4]], sphere: [f32; 4]) -> bool {
        let view = &self.snapshot.renderers[index];
        if view.shadow_casting_mode == CASTS_NO_SHADOW {
            self.left_out(NO_SHADOW_CAST, 1);
            return false;
        }
        let (corners, held) = self.corners_of(view);
        let corners = &corners[..held];
        let (centre, radius) = enclosing_sphere(corners);
        if planes.is_empty() && !touches_sphere(sphere, centre, radius) {
            self.left_out(OUTSIDE_SPHERE, 1);
            return false;
        }
        if outside_planes(planes, corners) {
            self.left_out(OUTSIDE_PLANES, 1);
            return false;
        }
        true
    }

    /// The list's items for the candidates, counting each by the tag of the pass it will draw.
    fn items(
        &mut self,
        mut candidates: Vec<Candidate>,
        replacement: Option<worldrunner_render_program::ids::MaterialId>,
        selector: &Arc<PassSelector>,
        main: &MainLight,
        light_factor: ItemLightFactor,
    ) -> Vec<ListDraw> {
        if candidates.is_empty() {
            self.storage.candidates = candidates;
            return Vec::new();
        }
        let mut draws = self.storage.draws.pop().unwrap_or_default();
        for candidate in candidates.drain(..) {
            let renderer = &self.snapshot.renderers[candidate.renderer];
            let rendering_mask = match light_factor {
                ItemLightFactor::OrdinaryLayer => None,
                ItemLightFactor::RenderingLayer => Some(renderer.rendering_layer_mask),
            };
            let lit = item_lit(main, renderer.layer, rendering_mask);
            draws.push(ListDraw {
                renderer: self.renderer_id(candidate.renderer),
                slot: candidate.slot,
                material: replacement,
                pass: Arc::clone(selector),
                instances: Instances::Count(1),
                per_draw: item_layer(&mut self.storage.item_layers, lit),
            });
        }
        self.storage.candidates = candidates;
        draws
    }

    /// Whether renderer `index` is in the frame, making it there when no camera did. A renderer
    /// that cannot be made is counted by the reason.
    fn usable_renderer(&mut self, index: usize) -> bool {
        match self.list_renderer(index) {
            Ok(()) => true,
            Err(skip) => {
                self.left_out(census_text::renderer_left_out(skip), 1);
                false
            }
        }
    }

    /// The render queue a slot's material draws in and what its shader offers, or `None` when the
    /// material or its shader is not available.
    fn queue_and_modes(
        &mut self,
        view: &RendererView,
        material: worldrunner_world_simulation::graphics::MaterialId,
    ) -> Option<(i32, &'a ShaderInfo)> {
        self.material_binding(material, view.render_queue)
            .ok()
            .map(|held| (held.queue, held.info))
    }
}

/// The selector every shadow list item names, made once.
fn shadow_selector() -> Arc<PassSelector> {
    static SELECTOR: OnceLock<Arc<PassSelector>> = OnceLock::new();
    Arc::clone(SELECTOR.get_or_init(|| {
        Arc::new(PassSelector::Tag {
            key: PASS_TAG.to_owned(),
            values: vec![SHADOW_CASTER.to_owned()],
        })
    }))
}

fn origin_of(view: &RendererView) -> Vec3 {
    Vec3::from_slice(&view.local_to_world[12..15])
}

fn sort_origin(view: &RendererView) -> Vec3 {
    match &view.mesh {
        RendererMesh::Generated { sort_origin, .. } => Vec3::from_array(*sort_origin),
        RendererMesh::Asset(_) => origin_of(view),
    }
}

/// Orders the candidates by the sorting bits of a list: bit 2 by render queue; within a queue,
/// bit 1 by sorting layer and then by the order within it, lower first; then bit 4 back to front
/// or else bit 8 front to back by distance from the camera. Leaves that share a sorting canvas
/// share its distance key and retain hierarchy order, including stencil producers before children. The
/// world keeps a renderer's sorting layer as its id, so layers are ordered by id. The other bits
/// (state grouping, canvas order and priority) name keys a renderer here does not have. Equal
/// keys keep the culling order.
fn sort(candidates: &mut [Candidate], sorting: u32) {
    let by_layer = sorting & 1 != 0;
    let by_queue = sorting & 2 != 0;
    let back_to_front = sorting & 4 != 0;
    let front_to_back = sorting & 8 != 0 && !back_to_front;
    candidates.sort_by(|a, b| {
        let mut order = Ordering::Equal;
        if by_queue {
            order = a.queue.cmp(&b.queue);
        }
        if order == Ordering::Equal && by_layer {
            order = a.sorting.cmp(&b.sorting);
        }
        if order == Ordering::Equal && back_to_front {
            order = b.distance.total_cmp(&a.distance);
        } else if order == Ordering::Equal && front_to_back {
            order = a.distance.total_cmp(&b.distance);
        }
        order
    });
}

/// The candidate renderer indices of a list, in the order its resolution reads them.
fn candidate_indices<'a>(
    culled: &'a Culled,
    desc: &RendererListDesc,
) -> Box<dyn Iterator<Item = usize> + 'a> {
    match desc {
        RendererListDesc::Draw { .. } => Box::new(culled.kept.iter().copied()),
        RendererListDesc::Shadow { .. } => Box::new(
            culled
                .kept
                .iter()
                .copied()
                .chain(culled.outside_view.iter().copied()),
        ),
    }
}
