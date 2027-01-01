//! Maps a snapshot of the world's graphics state onto render-program's [`OffscreenFrame`].
//!
//! The records keep the world's call order. A record that names something that no longer exists,
//! or that the host cannot supply, is left out and counted by the reason. A blit with every pass
//! becomes one record for each pass of its material's shader, in pass order.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use worldrunner_render_program::ids::{CameraId, MeshId, RendererId};
use worldrunner_render_program::runtime::BufferHandle;
use worldrunner_render_program::unity::offscreen::CameraProbe;
use worldrunner_render_program::unity::offscreen::frame::{
    Camera, OffscreenFrame, Record, RenderDimension, UndeclaredTextures,
};
use worldrunner_render_program::unity::offscreen::producer::AuthoredProducer;
use worldrunner_render_program::unity::shader::PassSelector;
use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{
    ComputeBufferId, MaterialId as WorldMaterialId, OffscreenWork, RenderTextureId, RendererView,
    ShaderId as WorldShaderId, TargetRef, TextureRef, WorldRenderTexture, dimension,
};
use worldrunner_world_simulation::presentation::CameraClear;

use super::bounds::Bounds;
use super::builtins::{OBJECT_TO_WORLD, VIEW_PROJECTION, blit_layer, camera_layer};
use super::defaults::{DefaultTexture, ShaderFill, StandInLook};
use super::ids;
use super::mips::AutoMips;
use super::properties::Textures;
use super::record_set::RecordSet;
use super::record_sets::RendererSet;
use super::residency::{FrameAssets, MeshLookup};
use super::script::Script;
use super::stand_ins::StandInReason;
use super::supplied::SuppliedGlobal;

mod adaptation;
mod counts;
mod drain;
#[cfg(test)]
mod drain_tests;
mod finish;
mod globals;
mod kept;
#[cfg(test)]
mod light_tests;
#[cfg(test)]
mod list_bounds_tests;
#[cfg(test)]
mod list_retention_tests;
#[cfg(test)]
mod material_tests;
mod materials;
#[cfg(test)]
mod mesh_draw_retention_tests;
mod reuse;
#[cfg(test)]
mod reuse_tests;
#[cfg(test)]
mod revision_tests;
#[cfg(test)]
mod slot_reuse_tests;
pub(super) use finish::texture_spec;
mod renderer_ids;
mod skip;
pub(super) mod storage;
pub(super) use storage::FrameStorage;

pub(crate) use adaptation::FrameWork;
#[cfg(test)]
pub(super) use adaptation::adapt_snapshot;
pub use adaptation::{
    AdaptProducerError, AuthoredProducerRequest, RequestedOutput, adapt, adapt_probing,
};
pub(super) use adaptation::{ProducerSelection, adapt_retained};
pub(super) use materials::MaterialCache;

pub use super::probe::{TEST_CLEAR, TEST_VARIANTS};
pub use super::report::{Reclaimed, Report};
pub use skip::{RendererSkip, Skip};

use worldrunner_world_simulation::graphics::{CameraView, GraphicsSnapshot};

/// The tag key whose value names a pass's purpose.
pub(super) const PASS_TAG: &str = "LightMode";

/// The `LightMode` values a camera draws, in the order of preference.
const CAMERA_LIGHT_MODES: [&str; 5] = [
    "UniversalForward",
    "UniversalForwardOnly",
    "SRPDefaultUnlit",
    "ForwardBase",
    "Always",
];

/// The mode a pass with no `LightMode` counts as, the last of [`CAMERA_LIGHT_MODES`].
const UNTAGGED_LIGHT_MODE: &str = "Always";

/// The mode a pass with no `LightMode` has for a renderer list. A scriptable render pipeline
/// draws such a pass as its `SRPDefaultUnlit` pass, so a list that names `SRPDefaultUnlit`
/// admits it and one that does not never does. A camera counts the same pass as
/// [`UNTAGGED_LIGHT_MODE`], which its own list of modes ends with.
pub(super) const LIST_UNTAGGED_LIGHT_MODE: &str = "SRPDefaultUnlit";

/// The mesh a blit draws.
pub const BLIT_MESH: MeshId = MeshId(u64::MAX);

/// What the caller chooses.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// The passes a camera draws: the first of these `LightMode` values that any pass of a
    /// shader has selects the pass.
    pub light_modes: Vec<String>,
    /// The `LightMode` a pass with no such tag counts as having, if it counts as one.
    pub untagged_light_mode: Option<String>,
    /// The size of the screen a command buffer's `CameraTarget` draws into when no camera texture
    /// names it, or `None` for a host with no screen, where such a record is left out.
    pub screen: Option<[u32; 2]>,
    /// Globals the run supplies by name, as fallbacks under the world's own (see `supplied`).
    pub supplied: Vec<SuppliedGlobal>,
    /// How the stand-in textures the host supplies look: their declared colours, or magenta.
    pub stand_in_look: StandInLook,
    /// Whether the project's colour space is Linear. A colour property a material leaves unset
    /// then takes its declared default as the linear form of that colour, as a colour the game
    /// sets does (the managed property store), and a Gamma project uses the default as authored.
    pub linear_colour_space: bool,
    /// An optional exact authored work item whose mapped color output is observed.
    pub authored_producer: Option<AuthoredProducerRequest>,
}

impl Settings {
    /// What the player's cameras draw. A pass with no `LightMode` counts as `Always`, the last of
    /// the modes, so a pass tagged with any other selected mode wins over it and a pass tagged
    /// with a mode that is not selected is never drawn.
    #[must_use]
    pub fn cameras() -> Self {
        Self {
            light_modes: CAMERA_LIGHT_MODES.map(str::to_owned).to_vec(),
            untagged_light_mode: Some(UNTAGGED_LIGHT_MODE.to_owned()),
            ..Self::default()
        }
    }

    /// These settings with the stand-in textures looking as `look` says.
    #[must_use]
    pub fn with_stand_in_look(mut self, look: StandInLook) -> Self {
        self.stand_in_look = look;
        self
    }

    /// The passes a camera draws.
    #[must_use]
    pub fn pass_selector(&self) -> PassSelector {
        let (key, values) = (PASS_TAG.to_owned(), self.light_modes.clone());
        match &self.untagged_light_mode {
            Some(untagged) => PassSelector::TagWithUntagged {
                key,
                values,
                untagged: untagged.clone(),
            },
            None => PassSelector::Tag { key, values },
        }
    }
}

/// What the shader of a material offers.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderInfo {
    /// The passes of its first sub-shader.
    pub passes: usize,
    /// The queue a material that names none takes.
    pub queue: i32,
    /// The `LightMode` values of the passes of its first sub-shader, in pass order. A pass with
    /// no such tag adds none.
    pub light_modes: Vec<String>,
    /// Whether a pass of its first sub-shader has no `LightMode` tag.
    pub has_untagged: bool,
    /// The texture properties whose declared default the host supplies. A material that sets no
    /// texture for one reads that default.
    pub texture_defaults: Vec<(String, DefaultTexture)>,
    /// The properties it declares and their defaults, which a material that sets none reads.
    pub fill: ShaderFill,
}

/// What the host can supply for the snapshot: the shaders it loaded, and the identities of the
/// meshes and stored textures it uploaded.
#[derive(Clone, Debug, Default)]
pub struct Available {
    pub shaders: BTreeMap<WorldShaderId, Arc<ShaderInfo>>,
    pub(super) shader_revisions: BTreeMap<WorldShaderId, u64>,
    pub meshes: BTreeSet<u64>,
    pub(super) generated_meshes: BTreeMap<ComponentHandle, u64>,
    pub textures: BTreeSet<u64>,
    pub(super) texture_revisions: BTreeMap<u64, (u64, u64)>,
    /// The stored textures the host holds no usable texture of because it could not upload them,
    /// by why. A texture the engine stored nothing of is in neither set.
    pub refused_textures: BTreeMap<u64, StandInReason>,
    /// The default textures that are registered and can be named.
    pub default_textures: BTreeSet<DefaultTexture>,
    /// The box of each uploaded mesh's vertices, which a culling plane and a shadow split's sphere
    /// are tested against.
    pub bounds: BTreeMap<u64, Bounds>,
    /// The index count of each uploaded mesh's sub-meshes, by range number, which a mesh draw
    /// checks its sub-mesh against.
    pub sub_meshes: BTreeMap<u64, Vec<u32>>,
    /// The meshes the host read and found to have nothing to draw. They are not in `meshes`.
    pub empty_meshes: BTreeSet<u64>,
    /// The compute buffers the host uploaded for the materials that bind them, by the id a
    /// material names. A buffer that is not here is left unbound.
    pub buffers: BTreeMap<ComputeBufferId, BufferHandle>,
    /// Whether a probed camera render also gets the changed test renders of [`TEST_VARIANTS`],
    /// each into a scratch copy of its own.
    pub test_variants: bool,
    /// Whether the device filters 32-bit float textures, which decides whether the mips of one
    /// can be generated.
    pub float32_filterable: bool,
    /// Whether the device draws with an instance count a buffer holds.
    pub indirect_draws: bool,
}

impl Available {
    /// A grey default for each supported dimension of an unset, undeclared texture.
    pub(super) fn undeclared_textures(&self) -> UndeclaredTextures {
        let registered = |default: DefaultTexture| {
            self.default_textures
                .contains(&default)
                .then(|| default.id())
        };
        UndeclaredTextures {
            d2: registered(DefaultTexture::Grey),
            cube: registered(DefaultTexture::GreyCube),
            d3: registered(DefaultTexture::Grey3d),
        }
    }

    pub(super) fn mesh_identity(&self, view: &RendererView) -> Option<u64> {
        drain::MeshSource::of(view).identity(self)
    }
}

/// Where a dispatch or a pixel read sits among the frame's records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    /// How many of the frame's records come before it.
    pub after: usize,
    /// Its index among the snapshot's work.
    pub work: usize,
}

#[derive(Debug)]
pub struct Adapted {
    pub frame: OffscreenFrame,
    pub report: Report,
    /// The dispatches and pixel reads of the snapshot, in call order. The frame holds none: a
    /// host that runs them splits `frame.records` at these places, as the synchronous flush does.
    /// The frame path runs none, so a window flushes a pending dispatch before its snapshot.
    pub placements: Vec<Placed>,
    /// The selected authored output, or its exact refusal.
    pub authored_producer: Option<Result<AuthoredProducer, AdaptProducerError>>,
    /// Original adapted-record indices aligned with `frame.records`, allocated for selected reads.
    pub record_ordinals: Option<Vec<usize>>,
    pub(super) ui_error: Option<String>,
}

/// The shape the world's description of a render texture states. A code the world does not
/// define is carried as unknown, for the state to refuse by name.
pub(super) fn render_dimension(texture: &WorldRenderTexture) -> RenderDimension {
    let depth = texture.volume_depth;
    match texture.dimension {
        dimension::TEX_2D => RenderDimension::D2,
        dimension::TEX_2D_ARRAY => RenderDimension::D2Array(depth),
        dimension::TEX_3D => RenderDimension::D3(depth),
        dimension::CUBE => RenderDimension::Cube,
        dimension::CUBE_ARRAY => RenderDimension::CubeArray(depth / 6),
        other => RenderDimension::Unknown(other),
    }
}

/// Whether a camera's normalized rectangle is the whole target.
pub(super) fn fills_target(viewport: [f32; 4]) -> bool {
    viewport
        .iter()
        .zip([0.0, 0.0, 1.0, 1.0])
        .all(|(found, whole)| (found - whole).abs() <= f32::EPSILON)
}

/// Whether `record` is a test render, which draws into one of the frame's test targets and is not
/// among the records the world listed.
pub(super) fn is_test_render(
    record: &Record,
    test_targets: &BTreeSet<worldrunner_render_program::ids::TextureId>,
) -> bool {
    matches!(record, Record::CameraRender { target, .. } if test_targets.contains(target))
}

/// Whether `record` draws into a scratch copy, as every test render does.
pub(super) fn is_scratch_render(record: &Record) -> bool {
    matches!(record, Record::CameraRender { target, .. } if ids::is_probe_scratch(*target))
}

/// Visits the textures a record reads or writes, in the order named.
pub(super) fn each_texture(
    record: &Record,
    mut visit: impl FnMut(worldrunner_render_program::ids::TextureId),
) {
    match record {
        Record::CameraRender { target, .. } => visit(*target),
        Record::Blit { source, target, .. }
        | Record::CopyTexture { source, target, .. }
        | Record::CopyTextureRegion { source, target, .. } => {
            visit(*source);
            visit(*target);
        }
        Record::Clear { target, .. } => {
            for texture in target.textures() {
                visit(texture);
            }
        }
        Record::Draws(list) => {
            for texture in list.target.textures() {
                visit(texture);
            }
        }
        Record::Procedural(draw) => {
            for texture in draw.target.textures() {
                visit(texture);
            }
        }
        Record::GenerateMips { texture } => visit(*texture),
        Record::Globals(_) => {}
    }
}

pub(super) struct Mapper<'a> {
    pub(super) snapshot: &'a GraphicsSnapshot,
    pub(super) available: &'a Available,
    pub(super) meshes: MeshLookup<'a>,
    pub(super) settings: &'a Settings,
    pub(super) textures: Textures<'a>,
    materials: Option<&'a mut MaterialCache>,
    pub(super) frame: OffscreenFrame,
    pub(super) report: Report,
    /// What the frame's commands have set so far.
    pub(super) script: Script,
    pub(super) placements: Vec<Placed>,
    pub(super) storage: &'a mut FrameStorage,
    pub(super) authored_producer: Option<Result<AuthoredProducer, AdaptProducerError>>,
    cameras: BTreeMap<(ComponentHandle, [u32; 2], u32), CameraId>,
    /// The renderer sets of the snapshot's camera renders, by their index in the snapshot.
    pub(super) sets: BTreeMap<u32, Arc<BTreeSet<RendererId>>>,
    drain: drain::Drain<'a>,
    pub(super) mesh_plans: super::mesh_draw::MeshPlans,
    /// The render textures whose camera renders are examined, and those with a scratch copy.
    probed: BTreeSet<RenderTextureId>,
    scratch: BTreeSet<RenderTextureId>,
    /// How many changed test renders each scratch copy has.
    variants: usize,
    /// The flagged render textures written and waiting for their mips.
    pub(super) auto_mips: AutoMips,
    /// The main-light work shared by the draws of this pass.
    pub(super) light_memo: super::light_data::LightMemo,
    /// The previous update's mapping of each renderer, by snapshot index, for the renderers the
    /// lists and the cameras map. `renderers` puts it back in the storage.
    pub(super) renderer_cache: Vec<Option<reuse::Cached>>,
    /// Renderer mapping results requested by the list currently being resolved.
    pub(super) list_resolution: Vec<Option<bool>>,
    pub(super) list_resolution_touched: Vec<usize>,
}

impl<'a> Mapper<'a> {
    fn new(
        snapshot: &'a GraphicsSnapshot,
        render_textures: super::render_textures::RenderTextures<'a>,
        assets: FrameAssets<'a>,
        settings: &'a Settings,
        storage: &'a mut FrameStorage,
        materials: Option<&'a mut MaterialCache>,
    ) -> Self {
        let FrameAssets {
            available,
            meshes,
            textures,
        } = assets;
        let mut textures = Textures::with_render(render_textures, textures);
        let (mut frame, placements) = storage.begin(snapshot, available);
        storage.renderer_ids.begin(&snapshot.renderers);
        let global_revision = storage.next_revision();
        let (reflection, rebuilt) =
            storage
                .globals
                .resolve(snapshot, settings, &mut textures, global_revision);
        #[cfg(not(test))]
        let _ = rebuilt;
        frame.globals = Arc::clone(storage.globals.state());
        let script = Script::new(Arc::clone(&frame.globals), settings.screen);
        let (renderer_cache, cache_take) = storage.take_renderer_cache(snapshot.renderers.len());
        #[cfg(test)]
        let light_memo = if storage.unmemoized_lights {
            super::light_data::LightMemo::bypassed()
        } else {
            super::light_data::LightMemo::default()
        };
        #[cfg(not(test))]
        let light_memo = super::light_data::LightMemo::default();
        Self {
            snapshot,
            available,
            meshes,
            settings,
            materials,
            textures,
            frame,
            report: Report {
                records: snapshot.work.len(),
                #[cfg(test)]
                global_work: [usize::from(rebuilt), 0],
                census: BTreeMap::from([(reflection.census().to_owned(), 1)]),
                renderer_cache_dropped: usize::from(cache_take.dropped),
                renderer_cache_prev: cache_take.held,
                renderer_cache_now: cache_take.asked,
                ..Report::default()
            },
            script,
            placements,
            storage,
            authored_producer: None,
            cameras: BTreeMap::new(),
            sets: BTreeMap::new(),
            drain: drain::Drain::default(),
            mesh_plans: super::mesh_draw::MeshPlans::default(),
            probed: BTreeSet::new(),
            scratch: BTreeSet::new(),
            variants: 0,
            auto_mips: AutoMips::default(),
            light_memo,
            renderer_cache,
            list_resolution: vec![None; snapshot.renderers.len()],
            list_resolution_touched: Vec::new(),
        }
    }

    /// Asks for a look at every camera render into a render texture some dispatch binds.
    fn probe_dispatch_targets(&mut self) {
        for work in &self.snapshot.work {
            let OffscreenWork::Dispatch { bindings, .. } = work else {
                continue;
            };
            for (_, slot) in &bindings.properties.textures {
                if let TextureRef::Render(id) = slot.texture {
                    self.probed.insert(id);
                }
            }
        }
        self.frame.probe = CameraProbe {
            targets: self
                .probed
                .iter()
                .map(|id| ids::render_texture(*id))
                .collect(),
            test_targets: BTreeSet::new(),
            object_to_world: OBJECT_TO_WORLD.to_owned(),
            view_projection: VIEW_PROJECTION.to_owned(),
            variants: BTreeMap::new(),
        };
    }

    pub(super) fn record(&mut self, index: usize, work: &OffscreenWork) -> Result<RecordSet, Skip> {
        match work {
            OffscreenWork::Dispatch { .. } => unreachable!("dispatches are placed, not mapped"),
            OffscreenWork::CameraRender { camera, target } => {
                // The world fixes a set for every camera render whose camera it can read.
                let set = self.record_set(index).ok_or(Skip::StaleCamera)?;
                let mut records = Vec::new();
                records.push(self.camera_render(*camera, *target, set.clone())?);
                if self.probed.contains(target) {
                    records.extend(self.test_renders(*camera, *target, set)?);
                }
                Ok(RecordSet::Many(records))
            }
            OffscreenWork::Blit {
                source,
                target,
                material,
                pass,
            } => self.blit(source, target, *material, *pass),
            OffscreenWork::CopyTextureRegion {
                source,
                source_element,
                source_mip,
                source_origin,
                target,
                target_element,
                target_mip,
                target_origin,
                extent,
            } => {
                let (source, target) = (self.source(source)?, self.work_target(target)?);
                Ok(RecordSet::One(Record::CopyTextureRegion {
                    source,
                    source_element: *source_element,
                    source_mip: *source_mip,
                    source_origin: *source_origin,
                    target,
                    target_element: *target_element,
                    target_mip: *target_mip,
                    target_origin: *target_origin,
                    extent: *extent,
                }))
            }
            OffscreenWork::CopyTexture {
                source,
                source_element,
                source_mip,
                target,
                target_element,
                target_mip,
            } => {
                let (source, target) = (self.source(source)?, self.work_target(target)?);
                Ok(RecordSet::One(Record::CopyTexture {
                    source,
                    source_element: *source_element,
                    source_mip: *source_mip,
                    target,
                    target_element: *target_element,
                    target_mip: *target_mip,
                }))
            }
            OffscreenWork::ReadPixels { .. } => unreachable!("pixel reads are placed, not mapped"),
            OffscreenWork::Cull {
                id,
                culling_mask,
                planes,
                ..
            } => {
                self.cull(index, *id, *culling_mask, planes);
                Ok(RecordSet::None)
            }
            _ => self.command(work),
        }
    }

    /// The name of a render texture a record writes.
    fn target(
        &mut self,
        target: RenderTextureId,
    ) -> Result<worldrunner_render_program::ids::TextureId, Skip> {
        if self.textures.render.get(target).is_none() {
            return Err(Skip::StaleTarget);
        }
        Ok(ids::render_texture(target))
    }

    /// The name of the texture a blit or a copy writes: a live render texture, or the temporary
    /// render texture the frame's commands allocated under the name id and have not released.
    fn work_target(
        &self,
        target: &TargetRef,
    ) -> Result<worldrunner_render_program::ids::TextureId, Skip> {
        self.resolve_target(target)?.ok_or(Skip::UnboundTarget)
    }

    /// The name of a texture a record reads.
    fn source(
        &mut self,
        source: &TextureRef,
    ) -> Result<worldrunner_render_program::ids::TextureId, Skip> {
        match *source {
            TextureRef::None | TextureRef::Unsent => Err(Skip::NoBlitSource),
            TextureRef::Global(_) => Err(Skip::GlobalSource),
            TextureRef::Temporary(name_id) => self
                .script
                .temporaries
                .resolve(name_id)
                .ok_or(Skip::UnknownTemporary),
            TextureRef::Render(id) => {
                if self.textures.render.get(id).is_none() {
                    return Err(Skip::StaleSource);
                }
                Ok(ids::render_texture(id))
            }
            TextureRef::Asset(identity) => {
                if !self.textures.stored.is_usable(identity) {
                    return Err(Skip::SourceUnavailable);
                }
                ids::stored_texture(identity).ok_or(Skip::SourceUnavailable)
            }
        }
    }

    fn camera_render(
        &mut self,
        handle: ComponentHandle,
        target: RenderTextureId,
        set: RendererSet,
    ) -> Result<Record, Skip> {
        let view = self
            .snapshot
            .cameras
            .get(&handle)
            .ok_or(Skip::StaleCamera)?;
        let size = self
            .textures
            .render
            .get(target)
            .map(|texture| [texture.width, texture.height])
            .ok_or(Skip::StaleTarget)?;
        if !fills_target(view.settings.viewport) {
            return Err(Skip::PartialViewport);
        }
        let target = self.target(target)?;
        let key = (handle, size, set.id);
        let id = if let Some(id) = self.cameras.get(&key) {
            *id
        } else {
            let id = CameraId(self.frame.cameras.len() as u64);
            let camera = self.camera(view, size, set.renderers);
            self.frame.cameras.insert(id, camera);
            self.light_memo.cameras_changed();
            self.cameras.insert(key, id);
            id
        };
        Ok(Record::CameraRender { camera: id, target })
    }

    /// The camera's render again into a scratch copy of `target`, cleared to [`TEST_CLEAR`], whose
    /// texels differ from the clear only where a fragment was written; and, when the caller asks
    /// for them, the same render made as each of [`TEST_VARIANTS`] says into a scratch copy of its
    /// own.
    fn test_renders(
        &mut self,
        handle: ComponentHandle,
        target: RenderTextureId,
        set: RendererSet,
    ) -> Result<Vec<Record>, Skip> {
        let view = self
            .snapshot
            .cameras
            .get(&handle)
            .ok_or(Skip::StaleCamera)?;
        let texture = self.textures.render.get(target).ok_or(Skip::StaleTarget)?;
        let mut camera = self.camera(view, [texture.width, texture.height], set.renderers);
        camera.clear_color = Some(TEST_CLEAR.map(f64::from));
        self.scratch.insert(target);
        let variants = if self.available.test_variants {
            TEST_VARIANTS.len()
        } else {
            0
        };
        self.variants = self.variants.max(variants);
        let base = ids::render_texture(target);
        let mut targets = vec![ids::probe_scratch(base)];
        for (number, (_, variant)) in (0..).zip(TEST_VARIANTS.iter().take(variants)) {
            let scratch = ids::probe_variant(base, number);
            self.frame.probe.variants.insert(scratch, *variant);
            targets.push(scratch);
        }
        Ok(targets
            .into_iter()
            .map(|scratch| {
                let id = CameraId(self.frame.cameras.len() as u64);
                self.frame.cameras.insert(id, camera.clone());
                self.light_memo.cameras_changed();
                Record::CameraRender {
                    camera: id,
                    target: scratch,
                }
            })
            .collect())
    }

    /// What the camera clears, from its clear flags, and what it draws.
    fn camera(
        &self,
        view: &CameraView,
        size: [u32; 2],
        renderers: Arc<BTreeSet<RendererId>>,
    ) -> Camera {
        let (clear_color, clear_depth) = match view.settings.clear {
            CameraClear::Skybox | CameraClear::SolidColor => (Some(view.settings.background), true),
            CameraClear::DepthOnly => (None, true),
            CameraClear::Nothing => (None, false),
        };
        let values = camera_layer(view, size);
        Camera {
            culling_mask: view.settings.culling_mask,
            clear_color,
            clear_depth,
            pass: self.settings.pass_selector(),
            values,
            front_face: super::lists::IMAGE_FRONT_FACE,
            renderers,
        }
    }

    fn blit(
        &mut self,
        source: &TextureRef,
        target: &TargetRef,
        material: Option<WorldMaterialId>,
        pass: i32,
    ) -> Result<RecordSet, Skip> {
        let target = self.work_target(target)?;
        let source = self.source(source)?;
        let Some(material) = material else {
            self.frame.blit_mesh.get_or_insert(BLIT_MESH);
            return Ok(RecordSet::One(Record::Blit {
                source,
                target,
                material: None,
                pass: 0,
            }));
        };
        let (id, passes) = self.material_and_passes(material)?;
        self.frame.blit_mesh = Some(BLIT_MESH);
        self.frame.blit_values = blit_layer();
        let passes = match usize::try_from(pass) {
            Ok(pass) => pass..pass + 1,
            Err(_) => 0..passes,
        };
        Ok(RecordSet::Many(
            passes
                .map(|pass| Record::Blit {
                    source,
                    target,
                    material: Some(id),
                    pass,
                })
                .collect(),
        ))
    }

    pub(super) fn material_queue(&self, id: WorldMaterialId) -> Option<i32> {
        let material = self.snapshot.materials.get(&id)?;
        if material.render_queue >= 0 {
            Some(material.render_queue)
        } else {
            Some(self.available.shaders.get(&material.shader)?.queue)
        }
    }
}

/// The frame's Debug text with each renderer id renamed to its rank by the renderer's own content.
/// A retained adapter keeps a renderer's id while the table around it changes, so the same
/// renderers carry other numbers, and sort in another order, than a cold adapter gives them. The
/// renderers are listed by content, and every reference to an id in the rest of the frame is
/// renamed the same way, so what each record draws is still compared.
#[cfg(test)]
pub(in crate::offscreen) fn canonical(frame: &OffscreenFrame) -> String {
    let mut rest = frame.clone();
    let renderers = std::mem::take(&mut rest.renderers);
    let mut listed: Vec<(String, RendererId)> = renderers
        .iter()
        .map(|(id, renderer)| (format!("{renderer:?}"), *id))
        .collect();
    listed.sort();
    let mut text = format!("{rest:?}");
    for (rank, (_, id)) in listed.iter().enumerate() {
        text = text.replace(&format!("{id:?}"), &format!("RendererId(#{rank})"));
    }
    let contents: Vec<&str> = listed.iter().map(|(content, _)| content.as_str()).collect();
    format!("{}\nrenderers: {contents:?}", sorted_id_sets(&text))
}

/// `text` with every set of renamed renderer ids, which Debug prints in id order, listed by rank.
#[cfg(test)]
fn sorted_id_sets(text: &str) -> String {
    const OPEN: &str = "{RendererId(#";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(OPEN) {
        let Some(len) = rest[at..].find('}') else {
            break;
        };
        out.push_str(&rest[..at]);
        let inner = &rest[at + 1..at + len];
        let mut ids: Vec<&str> = inner.split(", ").collect();
        ids.sort_by_key(|id| {
            id.trim_start_matches("RendererId(#")
                .trim_end_matches(')')
                .parse::<usize>()
                .unwrap_or(usize::MAX)
        });
        out.push('{');
        out.push_str(&ids.join(", "));
        out.push('}');
        rest = &rest[at + len + 1..];
    }
    out.push_str(rest);
    out
}
