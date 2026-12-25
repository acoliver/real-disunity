//! What the world holds for one frame of offscreen work, copied out of it.
//!
//! [`GraphicsSnapshot::take`] drains the frame's records and freezes the sections they name.
//! The adapter can read the resulting value after the host releases the world lock.
//!
//! The renderers are the ones the frame's camera renders and culls drew when the script called
//! them (see `render_sets`), listed without the presented camera's culling: the presentation's own
//! list of mesh objects leaves out the layers the screen camera does not draw, and an offscreen
//! camera draws layers of its own.
//!
//! A frame with a camera also copies every enabled light on an active object, in component order,
//! so the host can give the camera's shaders the light it draws with.

use std::collections::BTreeMap;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use glam::Mat4;

use super::draw_placement::DrawPlacement;
use super::render_sets::{CapturedSets, index_of};

use super::{
    CameraBuffers, ComputeBufferId, ComputeShaderId, Environment, GlobalShaderState, MaterialId,
    OffscreenWork, RenderTextureId, ShaderId, ShaderProperties, TakePhase, WorldComputeBuffer,
    WorldComputeShader, WorldMaterial, WorldRenderTexture, WorldShader,
};
use crate::presentation::{Camera, LightSettings};
use crate::{ComponentDesc, ComponentHandle, MeshRenderer, ObjectHandle, World, WorldError};

mod renderers;
mod resources;
mod shared;
pub use shared::SharedSection;
#[cfg(test)]
mod phase_tests;
mod retained;
#[cfg(test)]
mod tests;

#[cfg(any(test, all(debug_assertions, feature = "verify-graphics-snapshot")))]
use resources::{ComputeNames, material_names, read_materials, renderer_materials};
pub(super) use retained::RetainedSnapshot;

fn rebuilt(world: &mut World, section: &'static str) {
    #[cfg(test)]
    world.graphics.snapshot_rebuilds.push(section);
    if let Some(metrics) = &mut world.graphics.graphics_measurements {
        metrics.section_rebuilds.push(section);
    }
}

/// A camera a record names: its settings and its object's pose in the world, column-major.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraView {
    pub settings: Camera,
    pub world_matrix: [f32; 16],
    /// The buffers the camera draws into when its script set them, which replace a target texture.
    pub target_buffers: Option<CameraBuffers>,
}

/// A light that may light what a camera of the frame draws: its settings and its object's pose in
/// the world, column-major. The third column is the light's forward axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldLight {
    pub settings: LightSettings,
    pub world_matrix: [f32; 16],
}

/// The colour space of generated vertex RGB and its tint. Alpha is always linear.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GeneratedColour {
    CanvasGamma,
    Linear,
}

/// The source of indexed geometry for an authored camera renderer.
#[derive(Clone, Debug, PartialEq)]
pub enum RendererMesh {
    Asset(u64),
    Generated {
        component: ComponentHandle,
        geometry: Arc<super::UiGeometry>,
        tint: [f32; 4],
        colour: GeneratedColour,
        /// World origin used to sort the draw: the sprite pivot or the sorting canvas.
        sort_origin: [f32; 3],
    },
}

/// A renderer that a camera of the frame may draw.
#[derive(Clone, Debug, PartialEq)]
pub struct RendererView {
    /// The renderer component this view reads. It names the renderer across takes, whatever place
    /// the view has in the table.
    pub component: ComponentHandle,
    /// Column-major, from the mesh's own coordinates to the world.
    pub local_to_world: [f32; 16],
    pub mesh: RendererMesh,
    pub layer: u32,
    /// The renderer's rendering-layer mask, independent of its ordinary object layer.
    pub rendering_layer_mask: u32,
    /// The renderer's shadow casting mode: 0 casts no shadow, 1 casts, 2 casts from both sides and 3
    /// casts and is not otherwise drawn.
    pub shadow_casting_mode: u32,
    /// The world material of each slot; a slot has none when it never had one or its material
    /// was destroyed.
    pub materials: Vec<Option<MaterialId>>,
    pub render_queue: Option<i32>,
    /// The renderer's sorting layer id and its order within that layer, which order the
    /// renderers of one queue for a list that sorts by sorting layer.
    pub sorting_layer: i32,
    pub sorting_order: i32,
    /// Group path plus this renderer's own order, independent of its lighting layer.
    pub sort_key: crate::DrawSortKey,
    /// The world position of the object holding the outermost sorting group, which a list that
    /// sorts by layer measures instead of the renderer. `None` outside any group.
    pub group_origin: Option<[f32; 3]>,
    /// The values that override every slot's material.
    pub property_block: Option<ShaderProperties>,
    /// The values that override one slot's material, by slot index. A slot's draws read its own
    /// block first, then `property_block`, then the material.
    pub slot_blocks: BTreeMap<u32, ShaderProperties>,
}

impl RendererView {
    /// Every property block the renderer holds: the all-slot block, then each slot's.
    pub fn blocks(&self) -> impl Iterator<Item = &ShaderProperties> {
        self.property_block.iter().chain(self.slot_blocks.values())
    }
}

#[derive(Clone, Debug, Default)]
pub struct GraphicsSnapshot {
    pub shaders: SharedSection<BTreeMap<ShaderId, WorldShader>>,
    /// Each material the frame draws with. A material is shared with earlier takes until it
    /// changes, so adding a frame's material versions copies no unchanged material.
    pub materials: SharedSection<BTreeMap<MaterialId, Arc<WorldMaterial>>>,
    /// Every live render texture, and each one destroyed after a record of the frame named it,
    /// in every snapshot, including one with no work.
    pub render_textures: SharedSection<BTreeMap<RenderTextureId, WorldRenderTexture>>,
    /// The global state the frame's records replay from: the state as it was before the frame's
    /// first change to it, which the records after that carry on in order. `None` for a frame with
    /// no work.
    pub global: SharedSection<Option<GlobalShaderState>>,
    /// The scene's ambient light and default reflection, copied with the global state.
    pub environment: SharedSection<Environment>,
    /// The frame's records, in call order.
    pub work: SharedSection<Vec<OffscreenWork>>,
    /// The live cameras that camera renders, camera setups and culls name.
    pub cameras: SharedSection<BTreeMap<ComponentHandle, CameraView>>,
    /// The enabled lights on active objects, in component order, when the frame has a camera;
    /// none otherwise.
    pub lights: SharedSection<Vec<WorldLight>>,
    /// The renderers the frame's camera renders and culls drew, each once, in the order the
    /// frame's sets first name them. A renderer is read as it is when the snapshot is taken.
    pub renderers: SharedSection<Vec<RendererView>>,
    /// One revision per entry of `renderers`, in the same order. A revision is identity, not
    /// content: it stays equal across takes while the view's content is equal and changes
    /// whenever any field of the view changes. It is excluded from content equality by
    /// construction, since it is a separate section, not a field of [`RendererView`].
    pub renderer_revisions: SharedSection<Vec<u64>>,
    /// The sets of renderers that camera renders and culls drew when the script called them, each
    /// as indices into `renderers`. A set is listed once however many records share it.
    pub renderer_sets: SharedSection<Vec<Vec<u32>>>,
    /// For the index of a camera render or a cull in `work`, the index in `renderer_sets` of the
    /// renderers that were drawable when the record was made. The world makes one for every cull
    /// and for every camera render whose camera it can read; a record with no entry draws nothing.
    pub record_sets: SharedSection<BTreeMap<u32, u32>>,
    /// How many skinned renderers the frame's sets name that no view lists, each counted once
    /// however many sets name it: the renderer's skin names no root bone that is in the world, so
    /// nothing says where its mesh goes.
    pub skinned_not_drawn: u32,
    /// Captured canvas leaves skipped because their clip cannot be represented in local XY.
    pub canvas_unsupported_clips: u32,
    /// The live compute shaders that the frame's dispatches name.
    pub compute_shaders: SharedSection<BTreeMap<ComputeShaderId, WorldComputeShader>>,
    /// The live compute buffers that the frame's dispatches and the materials it draws with bind,
    /// each once, with the contents they hold when the snapshot is taken.
    pub compute_buffers: SharedSection<BTreeMap<ComputeBufferId, WorldComputeBuffer>>,
}

/// Content equality deliberately excludes renderer revisions, which identify cached views.
impl PartialEq for GraphicsSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.shaders == other.shaders
            && self.materials == other.materials
            && self.render_textures == other.render_textures
            && self.global == other.global
            && self.environment == other.environment
            && self.work == other.work
            && self.cameras == other.cameras
            && self.lights == other.lights
            && self.renderers == other.renderers
            && self.renderer_sets == other.renderer_sets
            && self.record_sets == other.record_sets
            && self.skinned_not_drawn == other.skinned_not_drawn
            && self.canvas_unsupported_clips == other.canvas_unsupported_clips
            && self.compute_shaders == other.compute_shaders
            && self.compute_buffers == other.compute_buffers
    }
}

/// An invalid renderer-set reference in a graphics snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RendererSetError {
    #[error("work record {work} cannot refer to renderer set {set}")]
    InvalidRecordSet { work: u32, set: u32 },
    #[error("a renderer set names the renderer {0}, which the snapshot does not list")]
    RendererOutOfRange(u32),
}

/// Checks renderer indices and record-set mappings in a graphics snapshot.
///
/// # Errors
/// [`RendererSetError::RendererOutOfRange`] or [`RendererSetError::InvalidRecordSet`].
pub fn check_renderer_sets(snapshot: &GraphicsSnapshot) -> Result<(), RendererSetError> {
    let listed = snapshot.renderers.len();
    let outside = snapshot
        .renderer_sets
        .iter()
        .flatten()
        .find(|&&index| !usize::try_from(index).is_ok_and(|at| at < listed));
    if let Some(&index) = outside {
        return Err(RendererSetError::RendererOutOfRange(index));
    }
    for (&work, &set) in &snapshot.record_sets {
        let record = usize::try_from(work)
            .ok()
            .and_then(|at| snapshot.work.get(at));
        if !matches!(
            record,
            Some(OffscreenWork::CameraRender { .. } | OffscreenWork::Cull { .. })
        ) || !usize::try_from(set).is_ok_and(|at| at < snapshot.renderer_sets.len())
        {
            return Err(RendererSetError::InvalidRecordSet { work, set });
        }
    }
    Ok(())
}

impl GraphicsSnapshot {
    /// The indices into `renderers` of the renderers the camera render or cull at `record` in
    /// `work` draws, or `None` when the world made no set for the record.
    pub fn record_renderers(&self, record: usize) -> Option<&[u32]> {
        let set = self.record_sets.get(&u32::try_from(record).ok()?)?;
        self.renderer_sets
            .get(usize::try_from(*set).ok()?)
            .map(Vec::as_slice)
    }

    /// Drains the world's offscreen work and copies what that work can reach: the cameras it
    /// names, the renderers they may draw, the materials and shaders of those renderers and of
    /// the blits, the buffers those materials bind, and the compute shaders and buffers of the
    /// dispatches. Every snapshot lists the live render textures; a frame with no work copies
    /// nothing else.
    ///
    /// # Errors
    /// Fails when the world refuses to describe an object it listed.
    pub fn take(world: &mut World) -> Result<Self, WorldError> {
        let total = world.graphics.phase_start();
        let drain = world.graphics.phase_start();
        let frame = Frame::drain(world);
        world.graphics.phase_end(TakePhase::Drain, drain);
        #[cfg(test)]
        world.graphics.snapshot_rebuilds.clear();
        let mut cache = if world.staging.is_none() {
            std::mem::take(&mut world.graphics.retained_snapshot)
        } else {
            RetainedSnapshot::default()
        };
        let mut snapshot = cache.read(world, &frame)?;
        if world.staging.is_none() {
            world.graphics.retained_snapshot = cache;
        }
        #[cfg(any(test, all(debug_assertions, feature = "verify-graphics-snapshot")))]
        let fresh = {
            // The comparison read is not part of the take; tests count only the take's reads.
            #[cfg(test)]
            let reads = renderers::renderer_view_reads();
            let mut fresh = Self::fresh(world, &frame)?;
            frame.copy_into(&mut fresh);
            #[cfg(test)]
            renderers::VIEW_READS.with(|count| count.set(reads));
            fresh
        };
        let attach = world.graphics.phase_start();
        frame.attach_to(&mut snapshot);
        world.graphics.phase_end(TakePhase::Attach, attach);
        #[cfg(any(test, all(debug_assertions, feature = "verify-graphics-snapshot")))]
        {
            assert_eq!(
                snapshot, fresh,
                "retained graphics snapshot differs from fresh"
            );
            check_renderer_sets(&snapshot)
                .expect("graphics snapshot names a renderer or record set it does not list");
        }
        world.graphics.phase_end(TakePhase::Total, total);
        Ok(snapshot)
    }

    #[cfg(any(test, all(debug_assertions, feature = "verify-graphics-snapshot")))]
    fn fresh(world: &mut World, frame: &Frame) -> Result<Self, WorldError> {
        let mut snapshot = Self {
            render_textures: world
                .render_textures()
                .map(|(id, texture)| (id, *texture))
                .collect(),
            ..Self::default()
        };
        if frame.work.is_empty() {
            return Ok(snapshot);
        }
        snapshot.global = Some(
            frame
                .start
                .as_ref()
                .unwrap_or_else(|| world.global_shader_state())
                .clone(),
        )
        .into();
        snapshot.environment = world.live_environment().into();
        snapshot.cameras = camera_views(world, camera_names(&frame.work), |_, _| {}).into();
        if !snapshot.cameras.is_empty() {
            snapshot.lights = light_views(world, |_, _| {})?.into();
        }
        renderer_views(world, &frame.captured.sets)?.copy_into(&mut snapshot);
        let named = material_names(&frame.work)
            .chain(renderer_materials(&snapshot.renderers))
            .collect();
        let materials = read_materials(world, &frame.copies, &named);
        snapshot.shaders = materials.shaders;
        snapshot.materials = materials.materials;
        snapshot.copy_material_buffers(world);
        let compute = ComputeNames::from_work(&frame.work).read(world);
        snapshot.compute_buffers.make_mut().extend(compute.buffers);
        snapshot.compute_shaders = compute.shaders;
        Ok(snapshot)
    }

    /// Takes the frame as [`Self::take`] does and adds the materials `ids` name, for a host that
    /// draws with them in a frame whose records do not name them, such as the UI's own draws. The
    /// time of adding them is measured as [`TakePhase::UiMaterials`], outside the take's total.
    ///
    /// # Errors
    /// As [`Self::take`].
    pub fn take_with_materials(
        world: &mut World,
        ids: impl IntoIterator<Item = MaterialId>,
    ) -> Result<Self, WorldError> {
        let mut snapshot = Self::take(world)?;
        let started = world.graphics.phase_start();
        if snapshot.add_materials(world, ids) && snapshot.global.is_none() {
            snapshot.global = if world.staging.is_some() {
                Some(world.global_shader_state().clone()).into()
            } else {
                let graphics = &mut world.graphics;
                let (section, refreshed) = graphics
                    .retained_snapshot
                    .resources
                    .live_globals(&graphics.global);
                if refreshed {
                    rebuilt(world, "globals");
                }
                section
            };
            snapshot.environment = world.live_environment().into();
        }
        world.graphics.phase_end(TakePhase::UiMaterials, started);
        Ok(snapshot)
    }

    /// Adds the materials `ids` name, their shaders and the buffers they bind to a snapshot, for a
    /// host that draws with them in a frame whose records do not name them, such as the UI's own
    /// draws. A material a record of the snapshot already copied keeps that copy. A destroyed
    /// material or shader is left out. When something is added to a snapshot of a frame with no
    /// work, the global state and the environment are the world's now.
    pub fn include_materials(&mut self, world: &World, ids: impl IntoIterator<Item = MaterialId>) {
        if self.add_materials(world, ids) && self.global.is_none() {
            self.global = Some(world.global_shader_state().clone()).into();
            self.environment = world.live_environment().into();
        }
    }

    fn add_materials(&mut self, world: &World, ids: impl IntoIterator<Item = MaterialId>) -> bool {
        let mut added = false;
        for id in ids {
            if self.materials.contains_key(&id) {
                continue;
            }
            let Ok(material) = world.material(id) else {
                continue;
            };
            if !self.shaders.contains_key(&material.shader)
                && let Ok(shader) = world.shader(material.shader)
            {
                self.shaders
                    .make_mut()
                    .insert(material.shader, shader.clone());
            }
            self.materials
                .make_mut()
                .insert(id, Arc::new(material.clone()));
            added = true;
        }
        if added {
            self.copy_material_buffers(world);
        }
        added
    }

    /// The buffers the copied materials bind. A destroyed buffer is left out; the material keeps
    /// its binding for the host to skip.
    fn copy_material_buffers(&mut self, world: &World) {
        let bound: Vec<ComputeBufferId> = self
            .materials
            .values()
            .flat_map(|material| material.buffers.iter().map(|(_, buffer)| *buffer))
            .collect();
        for buffer in bound {
            copy_buffer(&mut self.compute_buffers, world, buffer);
        }
    }
}

/// Adds a buffer to `copied` once, whichever kind of record names it, sharing the world's bytes. A
/// destroyed buffer is left out. A buffer the table already holds does not touch the table, so a
/// snapshot that shares it keeps sharing it.
fn copy_buffer(
    copied: &mut SharedSection<BTreeMap<ComputeBufferId, WorldComputeBuffer>>,
    world: &World,
    id: ComputeBufferId,
) {
    if copied.contains_key(&id) {
        return;
    }
    if let Ok(held) = world.compute_buffer(id) {
        copied.make_mut().insert(id, held.clone());
    }
}

fn camera_names(work: &[OffscreenWork]) -> impl Iterator<Item = ComponentHandle> + '_ {
    work.iter().filter_map(|record| match record {
        OffscreenWork::CameraRender { camera, .. }
        | OffscreenWork::SetupCamera { camera, .. }
        | OffscreenWork::Cull { camera, .. } => Some(*camera),
        _ => None,
    })
}

fn camera_component(world: &World, camera: ComponentHandle) -> Option<(ObjectHandle, &Camera)> {
    let component = world.component(camera).ok()?;
    let ComponentDesc::Camera(settings) = &component.desc else {
        return None;
    };
    Some((component.object, settings))
}

/// The live cameras that camera renders, camera setups and culls name.
fn camera_views(
    world: &World,
    cameras: impl IntoIterator<Item = ComponentHandle>,
    mut depends_on: impl FnMut(&World, ObjectHandle),
) -> BTreeMap<ComponentHandle, CameraView> {
    let mut views = BTreeMap::new();
    for camera in cameras {
        let Some((object, settings)) = camera_component(world, camera) else {
            continue;
        };
        depends_on(world, object);
        if let Ok(pose) = world.world_matrix(object) {
            views.insert(
                camera,
                CameraView {
                    settings: *settings,
                    world_matrix: pose.to_cols_array(),
                    target_buffers: world.camera_buffers(camera),
                },
            );
        }
    }
    views
}

/// The enabled lights on active objects, in component order, with their poses in the world. The
/// store's light index lists the few lights, so the snapshot does not walk every component.
fn light_views(
    world: &World,
    mut depends_on: impl FnMut(&World, ObjectHandle),
) -> Result<Vec<WorldLight>, WorldError> {
    let mut lights = Vec::new();
    let store = world.component_store();
    for component in store.light_ids().filter_map(|id| store.get(id)) {
        if world.is_unpublished(component.object) {
            continue;
        }
        let ComponentDesc::Light(light) = &component.desc else {
            continue;
        };
        if !light.enabled || !world.active_in_hierarchy(component.object)? {
            continue;
        }
        depends_on(world, component.object);
        lights.push(WorldLight {
            settings: light.settings,
            world_matrix: world.world_matrix(component.object)?.to_cols_array(),
        });
    }
    Ok(lights)
}

/// The renderers a snapshot lists, and the sets of its records as indices into them.
#[derive(Clone, Default)]
struct RendererViews {
    views: SharedSection<Vec<RendererView>>,
    sets: SharedSection<Vec<Vec<u32>>>,
    /// One revision per view in `views`, in the same order. Revisions are identity, not
    /// content, so content equality of snapshots ignores them.
    revisions: SharedSection<Vec<u64>>,
    skinned_not_drawn: u32,
    unsupported_clips: u32,
}

impl RendererViews {
    fn copy_into(&self, snapshot: &mut GraphicsSnapshot) {
        snapshot.renderers.clone_from(&self.views);
        snapshot.renderer_revisions.clone_from(&self.revisions);
        snapshot.renderer_sets.clone_from(&self.sets);
        snapshot.skinned_not_drawn = self.skinned_not_drawn;
        snapshot.canvas_unsupported_clips = self.unsupported_clips;
    }
}

impl super::GraphicsState {
    /// The revision a new or changed renderer view takes, unique within this world.
    fn next_renderer_revision(&mut self) -> u64 {
        self.renderer_revision = self.renderer_revision.saturating_add(1);
        self.renderer_revision
    }
}

/// The views of a held renderer table: an entry is reused once, for its handle, unless the handle
/// is stale. A reused view carries its held revision, and so does a view read again that is equal
/// to the held one.
struct HeldViews<'a> {
    indices: &'a FxHashMap<ComponentHandle, Option<u32>>,
    views: Vec<Option<RendererView>>,
    revisions: Vec<Option<u64>>,
    /// The handles to read again, or `None` to read every one again.
    stale: Option<&'a FxHashSet<ComponentHandle>>,
}

impl HeldViews<'_> {
    fn reuse(&mut self, handle: ComponentHandle) -> Option<(RendererView, u64)> {
        if self.stale.is_none_or(|stale| stale.contains(&handle)) {
            return None;
        }
        let index = (*self.indices.get(&handle)?)?;
        let view = self.views.get_mut(index as usize)?.take()?;
        let revision = self.revisions.get_mut(index as usize)?.take()?;
        Some((view, revision))
    }

    /// The held revision of `handle` when its held view equals `view`.
    fn unchanged(&self, handle: ComponentHandle, view: &RendererView) -> Option<u64> {
        let index = (*self.indices.get(&handle)?)? as usize;
        let held = self.views.get(index)?.as_ref()?;
        (held == view).then(|| self.revisions[index]).flatten()
    }
}

struct RendererBuilder {
    listing: RendererViews,
    placement: DrawPlacement,
    indices: FxHashMap<ComponentHandle, Option<u32>>,
}

/// The renderers of the `captured` sets, each listed once, and the sets as indices into them. A
/// renderer the world no longer holds, or that no longer has a mesh, is left out of its set, and
/// so is a skinned renderer with no placement, which is noted in `unplaced`. The renderer is read
/// as it is now: the set fixes which renderers draw, and the view says what they draw.
#[cfg(any(test, all(debug_assertions, feature = "verify-graphics-snapshot")))]
fn renderer_views(
    world: &mut World,
    captured: &[Vec<ComponentHandle>],
) -> Result<RendererViews, WorldError> {
    Ok(RendererBuilder::read(world, captured)?.listing)
}

impl RendererBuilder {
    fn new(set_count: usize) -> Self {
        Self {
            listing: RendererViews {
                sets: Vec::with_capacity(set_count).into(),
                ..Default::default()
            },
            placement: DrawPlacement::new(),
            indices: FxHashMap::default(),
        }
    }

    fn read(world: &mut World, captured: &[Vec<ComponentHandle>]) -> Result<Self, WorldError> {
        Self::merge(world, captured, None)
    }

    /// Lists the captured sets like [`Self::read`], reusing `held` views where it can.
    fn merge(
        world: &mut World,
        captured: &[Vec<ComponentHandle>],
        mut held: Option<HeldViews<'_>>,
    ) -> Result<Self, WorldError> {
        let mut builder = Self::new(captured.len());
        for set in captured {
            let indices = builder.set_indices(world, set, held.as_mut())?;
            builder.listing.sets.make_mut().push(indices);
        }
        Ok(builder)
    }

    /// Each handle is read at most once, including ones that produced no view.
    fn set_indices(
        &mut self,
        world: &mut World,
        set: &[ComponentHandle],
        mut held: Option<&mut HeldViews<'_>>,
    ) -> Result<Vec<u32>, WorldError> {
        let mut indices = Vec::with_capacity(set.len());
        for &handle in set {
            if let Some(known) = self.indices.get(&handle) {
                indices.extend(known);
                continue;
            }
            let reused = held.as_deref_mut().and_then(|held| held.reuse(handle));
            let (view, reused_revision) = if let Some((view, revision)) = reused {
                (Some(view), Some(revision))
            } else {
                let view = self.read_view(world, handle)?;
                let revision = held
                    .as_deref()
                    .zip(view.as_ref())
                    .and_then(|(held, view)| held.unchanged(handle, view));
                (view, revision)
            };
            let at = if let Some(view) = view {
                let at = index_of(self.listing.views.len())?;
                let revision =
                    reused_revision.unwrap_or_else(|| world.graphics.next_renderer_revision());
                self.listing.views.make_mut().push(view);
                self.listing.revisions.make_mut().push(revision);
                Some(at)
            } else {
                None
            };
            self.indices.insert(handle, at);
            indices.extend(at);
        }
        Ok(indices)
    }

    fn read_view(
        &mut self,
        world: &mut World,
        handle: ComponentHandle,
    ) -> Result<Option<RendererView>, WorldError> {
        #[cfg(test)]
        renderers::VIEW_READS.with(|reads| reads.set(reads.get() + 1));
        let Ok(component) = world.component(handle) else {
            return Ok(None);
        };
        match &component.desc {
            ComponentDesc::MeshRenderer(renderer) => {
                let Some(mesh) = world.renderer_mesh(component.object, renderer) else {
                    return Ok(None);
                };
                let Some(placement) = self.placement.mesh(world, component.object, renderer)?
                else {
                    self.listing.skinned_not_drawn += 1;
                    return Ok(None);
                };
                let layer = u32::from(world.object_layer(component.object)?);
                renderer_view(
                    (handle, renderer),
                    (&mut self.placement, placement),
                    (mesh, layer),
                    component.object,
                    world,
                )
                .map(Some)
            }
            ComponentDesc::Sprite(renderer) => {
                if world.lifetime.components.contains(&handle)
                    || renderer.authored_sprite().is_none()
                {
                    return Ok(None);
                }
                let placement = self.placement.object(world, component.object)?;
                let layer = world.object_layer(component.object)?;
                let renderer = renderer.clone();
                let Some(sprite) = renderer.authored_sprite() else {
                    return Ok(None);
                };
                let at = (&mut self.placement, placement);
                super::sprite_view::view(world, handle, layer, &renderer, sprite, at).map(Some)
            }
            #[cfg(feature = "ui")]
            ComponentDesc::CanvasRenderer(renderer) => {
                match self.placement.canvas_view(world, component, renderer) {
                    Err(WorldError::Ui(crate::UiError::UnsupportedWorldClip)) => {
                        self.listing.unsupported_clips += 1;
                        Ok(None)
                    }
                    other => other,
                }
            }
            _ => Ok(None),
        }
    }
}

/// What a camera needs of `renderer`, which draws `mesh` on `layer` at `placement`.
fn renderer_view(
    (component, renderer): (ComponentHandle, &MeshRenderer),
    (placements, placement): (&mut DrawPlacement, Mat4),
    (mesh, layer): (u64, u32),
    object: crate::ObjectHandle,
    world: &World,
) -> Result<RendererView, WorldError> {
    let slots = renderer.material_count as usize;
    let own = (renderer.sorting_layer, renderer.sorting_order);
    let (sort_key, group_origin) = placements.sorting(world, object, own)?;
    Ok(RendererView {
        component,
        local_to_world: placement.to_cols_array(),
        mesh: RendererMesh::Asset(mesh),
        layer,
        rendering_layer_mask: renderer.rendering_layer_mask,
        shadow_casting_mode: renderer.shadow_casting_mode,
        materials: (0..slots)
            .map(|slot| {
                let held = renderer.slot_materials.get(slot).copied().flatten();
                held.filter(|id| world.material(*id).is_ok())
            })
            .collect(),
        render_queue: renderer.render_queue,
        sorting_layer: renderer.sorting_layer,
        sorting_order: renderer.sorting_order,
        sort_key,
        group_origin,
        property_block: renderer.property_block.clone(),
        slot_blocks: renderer.slot_blocks.clone(),
    })
}

struct Frame {
    retired: BTreeMap<RenderTextureId, WorldRenderTexture>,
    captured: CapturedSets,
    work: Vec<OffscreenWork>,
    copies: BTreeMap<MaterialId, WorldMaterial>,
    start: Option<GlobalShaderState>,
}

impl Frame {
    #[cfg(any(test, all(debug_assertions, feature = "verify-graphics-snapshot")))]
    fn copy_into(&self, snapshot: &mut GraphicsSnapshot) {
        snapshot
            .render_textures
            .make_mut()
            .extend(self.retired.iter().map(|(&id, &texture)| (id, texture)));
        if !self.work.is_empty() {
            snapshot
                .record_sets
                .make_mut()
                .clone_from(&self.captured.records);
        }
        snapshot.work.make_mut().clone_from(&self.work);
    }

    fn attach_to(self, snapshot: &mut GraphicsSnapshot) {
        if !self.retired.is_empty() {
            snapshot.render_textures.make_mut().extend(self.retired);
        }
        if !self.work.is_empty() {
            snapshot.record_sets = self.captured.records.into();
            if self.start.is_some() {
                snapshot.global = self.start.into();
            }
        }
        snapshot.work = self.work.into();
    }

    fn drain(world: &mut World) -> Self {
        let retired = world.take_retired_render_textures();
        let captured = world.take_render_sets();
        let (work, copies, start) = world.take_offscreen();
        Self {
            retired,
            captured,
            work,
            copies,
            start,
        }
    }
}
