//! A player's `Resources` as the managed engine loads them.
//!
//! [`plan_player_resources`] lists every path of the player's resource container with the
//! class of the object it names. Objects of classes the engine can build become plan
//! assets: a `TextAsset` names the byte range of its contents in the player's file, and a
//! script asset (a `ScriptableObject`) has its decoded fields written to a file beside the
//! plan, with references to other planned resources as `{"$asset": i}`, since a few hold
//! tables of many megabytes. Textures, texture arrays (see [`crate::player_texture_arrays`]), cubemaps and 3D textures (see [`crate::player_layered_textures`]), sprites and sprite atlases are planned too, along
//! with the ones such an object references even when the container does not list them (see
//! [`crate::player_sprites`]), and so are shaders (see [`crate::player_shader_refs`]) and materials
//! (see [`crate::player_materials`]); a `MeshFilter` names a built-in shape or a mesh with data
//! beside the plan (see [`crate::player_meshes`]), and an `Animator` plans its controller, an
//! animator controller or an override controller with the clips they list (see
//! [`crate::player_animators`]). A `GameObject` is a prefab: a scene plan of the object and its
//! descendants in a file beside the plan (see [`crate::player_prefabs`]); a prefab that does not
//! plan keeps its error and the rest of the plan is unaffected. Entries of other classes keep
//! only their class, so loading one names the class the engine does not build yet.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::Serialize;
pub(crate) mod pipeline;
mod sidecar;
use worldrunner_unity_serialized::{
    ClassId, graphics::Material, managers::ResourceManager, object::PPtr,
    render_texture::RenderTexture, script_data::ScriptLayouts, text_asset::TextAsset,
};

use crate::{
    PlayerError,
    input::InputAxis,
    player_animators::plan_animation_asset,
    player_compute::{
        ComputeDecl, decode_compute_shader, plan_compute_shader,
        unplanned_reference as unplanned_compute_shader,
    },
    player_files::PlayerFiles,
    player_font_files::{FontRange, font_range},
    player_input::plan_player_axes,
    player_layered_textures::{cubemap_flaw, plan_cubemap, plan_texture_3d},
    player_materials::{
        MaterialReferenceRole, decode_material, plan_material,
        unplanned_reference as unplanned_material,
    },
    player_meshes::DecodedMesh,
    player_pipeline::{GraphicsAssets, admit_graphics_assets},
    player_plan::{PlanSource, tag_manager_names},
    player_prefabs::{component_prefab_root, is_root, plan_prefab, prefab_name},
    player_primitives::primitive_mesh,
    player_render_textures::{
        decode_render_texture, plan_render_texture, unplanned_reference as unplanned_render_texture,
    },
    player_scripts::{Referenced, referenced_script},
    player_shader_refs::{ShaderDecl, decode_shader, unplanned_reference},
    player_sprites,
    player_texture_arrays::plan_texture_array,
    player_values::not_held,
};

#[derive(Debug, Serialize)]
pub struct ResourcesPlan {
    /// Container entries in container order, except those that name no object. Paths are
    /// lower case, without extensions.
    pub entries: Vec<ResourceEntry>,
    pub assets: Vec<ResourceAsset>,
    /// The render pipeline assets of the graphics and quality settings, by asset index.
    pub graphics: GraphicsAssets,
    /// The player's input axes in `InputManager` order, as a project scene plan carries them.
    pub axes: Vec<InputAxis>,
    pub differences: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ResourceEntry {
    pub path: String,
    /// The Unity class of the object, such as `TextAsset`.
    pub class: String,
    /// The planned asset, when the engine builds this class.
    pub asset: Option<usize>,
}

pub use crate::player_resource_assets::ResourceAsset;

/// An object of a player file, by file path and path ID.
pub(crate) type ObjectKey = (PathBuf, i64);

/// Plans the resources of the player in `data_dir`, writing script asset fields and inline
/// texture data under `output/resources`. Script asset fields decode with `layouts`.
///
/// # Errors
/// Fails when a file cannot be read or written, the resource manager, a text asset or a
/// sprite object does not decode, a texture's streamed data cannot be found, or a script
/// asset's fields do not decode with its layout.
pub fn plan_player_resources(
    data_dir: &Path,
    layouts: &ScriptLayouts,
    output: &Path,
) -> Result<ResourcesPlan, PlayerError> {
    plan_resources(data_dir, layouts, output, None)
}

/// Plans resources and accumulates serialized read, decode and sidecar write spans in `io`.
pub fn plan_player_resources_with_io(
    data_dir: &Path,
    layouts: &ScriptLayouts,
    output: &Path,
    io: &crate::plan_io::PlanIo,
) -> Result<ResourcesPlan, PlayerError> {
    plan_resources(data_dir, layouts, output, Some(io))
}

fn plan_resources(
    data_dir: &Path,
    layouts: &ScriptLayouts,
    output: &Path,
    io: Option<&crate::plan_io::PlanIo>,
) -> Result<ResourcesPlan, PlayerError> {
    let mut files = PlayerFiles::with_io(data_dir, io);
    let managers = data_dir.join("globalgamemanagers");
    let container = resource_container(&mut files, &managers)?;
    let mut planner = ResourcePlanner {
        registry: Registry::new(files, layouts),
        output: output.to_owned(),
        tags: tag_manager_names(data_dir, io)?.tags,
        assets: Vec::new(),
        differences: Vec::new(),
        unplanned_prefabs: 0,
    };
    let entries = planner.container_entries(&managers, container)?;
    let graphics = admit_graphics_assets(&mut planner.registry, &managers)?;
    let (axes, mut axis_notes) = plan_player_axes(&mut planner.registry.files, &managers)?;
    planner.differences.append(&mut axis_notes);
    // Objects an asset references join the queue while it is planned, so the queue grows
    // as it is walked and asset `i` is always `queue[i]`.
    // One loop for both entry points: decode-ahead decoders, the in-order
    // admitter, and encoder threads. `io` only instruments the busy span.
    let mut pipe = pipeline::Pipeline::new(data_dir, layouts, io)?;
    let mut next = 0;
    while let Some((key, class)) = planner.registry.queue.get(next).cloned() {
        // Decode ahead: submit every script asset in the window before
        // admitting this one, so the admitter never waits on work it
        // could already have had decoded.
        pipe.prefetch(&mut planner.registry, next);
        let asset = if class == ClassId::MONO_BEHAVIOUR {
            let decoded = pipe.take(next, class).ok_or_else(|| PlayerError::Io {
                path: key.0.clone(),
                source: std::io::Error::other("decoder pool ended"),
            })?;
            admit(io, class, || {
                planner.script_asset_decoded(&key, &mut pipe, decoded.result)
            })?
        } else if class == ClassId::MESH && pipe.prefetched(next) {
            let decoded = pipe.take(next, class).ok_or_else(|| PlayerError::Io {
                path: key.0.clone(),
                source: std::io::Error::other("decoder pool ended"),
            })?;
            admit(io, class, || {
                planner.mesh_decoded(&key, &mut pipe, decoded.mesh)
            })?
        } else if matches!(
            class,
            ClassId::TEXTURE_2D
                | ClassId::TEXTURE_2D_ARRAY
                | ClassId::CUBEMAP
                | ClassId::TEXTURE_3D
        ) && pipe.prefetched(next)
        {
            let decoded = pipe.take(next, class).ok_or_else(|| PlayerError::Io {
                path: key.0.clone(),
                source: std::io::Error::other("decoder pool ended"),
            })?;
            admit(io, class, || {
                planner.texture_decoded(&mut pipe, decoded.texture)
            })?
        } else if class == ClassId::SPRITE && pipe.prefetched(next) {
            let decoded = pipe.take(next, class).ok_or_else(|| PlayerError::Io {
                path: key.0.clone(),
                source: std::io::Error::other("decoder pool ended"),
            })?;
            admit(io, class, || planner.sprite_decoded(&key, decoded.sprite))?
        } else {
            admit(io, class, || planner.plan_asset(&key, class, layouts))?
        };
        planner.assets.push(asset);
        next += 1;
    }
    pipe.drain_encodes()?;
    if let Some(io) = io {
        let (peak_live, peak_by_class, peak_in_flight) = pipe.decode_stats();
        io.decode_peak(peak_live, peak_by_class, peak_in_flight);
    }
    pipe.close();
    planner.differences.append(&mut planner.registry.notes);
    if planner.unplanned_prefabs > 0 {
        planner.differences.push(format!(
            "{} prefabs did not plan",
            planner.unplanned_prefabs
        ));
    }
    Ok(ResourcesPlan {
        entries,
        assets: planner.assets,
        graphics,
        axes,
        differences: planner.differences,
    })
}

/// Runs one admitter step, recording its busy time and per-class split
/// when `io` instruments it.
fn admit<T>(
    io: Option<&crate::plan_io::PlanIo>,
    class: ClassId,
    work: impl FnOnce() -> Result<T, PlayerError>,
) -> Result<T, PlayerError> {
    match io {
        Some(io) => io.class_busy_measure(&class.to_string(), work),
        None => work(),
    }
}

/// Whether the plan holds objects of `class` as assets.
fn buildable(class: ClassId) -> bool {
    class == ClassId::TEXT_ASSET
        || class == ClassId::MONO_BEHAVIOUR
        || class == ClassId::GAME_OBJECT
        || referenced_on_demand(class)
}

/// Classes a reference plans even when the container does not list the object.
fn referenced_on_demand(class: ClassId) -> bool {
    class == ClassId::TEXTURE_2D
        || class == ClassId::TEXTURE_2D_ARRAY
        || class == ClassId::CUBEMAP
        || class == ClassId::TEXTURE_3D
        || class == ClassId::SPRITE
        || class == ClassId::SPRITE_ATLAS
        || class == ClassId::SHADER
        || class == ClassId::COMPUTE_SHADER
        || class == ClassId::MATERIAL
        || class == ClassId::MESH
        || class == ClassId::RENDER_TEXTURE
        || class == ClassId::ANIMATOR_CONTROLLER
        || class == ClassId::ANIMATOR_OVERRIDE_CONTROLLER
        || class == ClassId::ANIMATION_CLIP
        || class == ClassId::FONT
        || class == ClassId::GAME_OBJECT
}

fn resource_container(
    files: &mut PlayerFiles,
    managers: &Path,
) -> Result<Vec<(String, PPtr)>, PlayerError> {
    let open = files.open_path(managers)?;
    let Some(path_id) = open
        .file
        .objects()
        .iter()
        .find(|object| object.class_id == ClassId::RESOURCE_MANAGER)
        .map(|object| object.path_id)
    else {
        return Ok(Vec::new());
    };
    let manager: ResourceManager = open.decode(path_id)?;
    Ok(manager.container)
}

/// The decode verdict of an admitted mesh: a built-in shape, or a probe-held
/// mesh whose bytes the pool builds at the walk. The registry holds no decoded
/// mesh bytes.
#[derive(Clone, Copy)]
enum MeshHeld {
    Primitive(crate::player_primitives::PrimitiveMesh),
    Pending,
}

const PENDING_MESH: MeshHeld = MeshHeld::Pending;

/// The objects admitted to the plan, by the index of their asset.
pub(crate) struct Registry {
    pub(crate) files: PlayerFiles,
    planned: BTreeMap<ObjectKey, usize>,
    /// Admitted objects in asset order.
    pub(crate) queue: Vec<(ObjectKey, ClassId)>,
    /// Textures the engine does not build, which are noted once.
    rejected: BTreeSet<ObjectKey>,
    /// Each admitted shader as decoded, or why it did not.
    shaders: BTreeMap<ObjectKey, Result<ShaderDecl, String>>,
    /// Each admitted compute shader as decoded, or why it did not.
    compute_shaders: BTreeMap<ObjectKey, Result<ComputeDecl, String>>,
    /// Each admitted material as decoded, or why it did not.
    materials: BTreeMap<ObjectKey, Result<Material, String>>,
    /// The player's script layouts, which decide whether a referenced script asset can be planned.
    layouts: ScriptLayouts,
    /// Each admitted mesh's decode verdict, until its asset is planned:
    /// `Primitive` for a built-in primitive, `Pending` for a mesh the
    /// admission probe held and the pool decodes at the walk. Holding full
    /// decoded meshes here for every admitted mesh is what drove the cold
    /// plan to 6 GB.
    meshes: BTreeMap<ObjectKey, MeshHeld>,
    /// Each admitted render texture as decoded, or why it did not.
    render_textures: BTreeMap<ObjectKey, Result<RenderTexture, String>>,
    /// Differences found while admitting and while planning textures, sprites and atlases.
    pub(crate) notes: Vec<String>,
}

impl Registry {
    fn new(files: PlayerFiles, layouts: &ScriptLayouts) -> Self {
        Self {
            files,
            layouts: layouts.clone(),
            planned: BTreeMap::new(),
            queue: Vec::new(),
            rejected: BTreeSet::new(),
            shaders: BTreeMap::new(),
            compute_shaders: BTreeMap::new(),
            materials: BTreeMap::new(),
            meshes: BTreeMap::new(),
            render_textures: BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    pub(crate) fn class(&mut self, file: &Path, path_id: i64) -> Result<ClassId, PlayerError> {
        self.files
            .open_path(file)?
            .file
            .object(path_id)
            .map(|object| object.class_id)
            .ok_or_else(|| PlayerError::MissingObject {
                path: file.to_owned(),
                path_id,
            })
    }

    /// The asset index of the object, planning it first when it is new and the engine builds
    /// its class; `None` when it is not built.
    pub(crate) fn admit(
        &mut self,
        key: &ObjectKey,
        class: ClassId,
    ) -> Result<Option<usize>, PlayerError> {
        if let Some(&index) = self.planned.get(key) {
            return Ok(Some(index));
        }
        if !buildable(class) || self.rejected.contains(key) {
            return Ok(None);
        }
        if class == ClassId::TEXTURE_2D
            && let Some(flaw) = player_sprites::texture_flaw(&mut self.files, key)?
        {
            self.notes.push(flaw);
            self.rejected.insert(key.clone());
            return Ok(None);
        }
        if class == ClassId::CUBEMAP
            && let Some(flaw) = cubemap_flaw(&self.files.open_path(&key.0)?.decode(key.1)?)
        {
            self.notes.push(flaw);
            self.rejected.insert(key.clone());
            return Ok(None);
        }
        if class == ClassId::MESH && !self.meshes.contains_key(key) && !self.rejected.contains(key)
        {
            if !self.admit_mesh(key)? {
                return Ok(None);
            }
        } else if class == ClassId::MESH && self.rejected.contains(key) {
            return Ok(None);
        }
        if class == ClassId::SHADER {
            let decoded = decode_shader(&mut self.files, key);
            self.shaders.insert(key.clone(), decoded);
        }
        if class == ClassId::COMPUTE_SHADER {
            let decoded = decode_compute_shader(&mut self.files, key);
            self.compute_shaders.insert(key.clone(), decoded);
        }
        if class == ClassId::MATERIAL {
            let decoded = decode_material(&mut self.files, key);
            self.materials.insert(key.clone(), decoded);
        }
        if class == ClassId::RENDER_TEXTURE {
            let decoded = decode_render_texture(&mut self.files, key);
            self.render_textures.insert(key.clone(), decoded);
        }
        self.planned.insert(key.clone(), self.queue.len());
        self.queue.push((key.clone(), class));
        Ok(Some(self.queue.len() - 1))
    }

    /// Admits a built-in shape without opening its external file or generating mesh data.
    fn admit_primitive(
        &mut self,
        key: &ObjectKey,
        primitive: crate::player_primitives::PrimitiveMesh,
    ) -> usize {
        if let Some(&index) = self.planned.get(key) {
            return index;
        }
        self.meshes
            .insert(key.clone(), MeshHeld::Primitive(primitive));
        self.planned.insert(key.clone(), self.queue.len());
        self.queue.push((key.clone(), ClassId::MESH));
        self.queue.len() - 1
    }

    /// Probes whether a mesh being admitted decodes, without holding its resource bytes:
    /// the decode-ahead pool builds them at the walk, so admission keeps only the
    /// held/rejected verdict. A mesh the plan cannot hold is noted once, with whatever
    /// else it leaves out, and rejected.
    fn admit_mesh(&mut self, key: &ObjectKey) -> Result<bool, PlayerError> {
        match crate::player_meshes::mesh_decodable(&mut self.files, key)? {
            Ok(()) => {
                self.meshes.insert(key.clone(), PENDING_MESH);
                Ok(true)
            }
            Err(flaw) => {
                self.notes.push(flaw);
                self.rejected.insert(key.clone());
                Ok(false)
            }
        }
    }

    /// Applies a mesh decode the decode-ahead pool made for the walk, in
    /// queue order on the admitter: the decoded mesh is handed to the planner
    /// for this asset only, and a flaw notes and rejects the mesh exactly as
    /// `admit_mesh` does. Admission probes hold only a verdict, so a pooled
    /// decode is the mesh's only full copy.
    pub(crate) fn mesh_decoded(
        &mut self,
        key: &ObjectKey,
        decoded: Result<Result<DecodedMesh, String>, PlayerError>,
    ) -> Result<Option<DecodedMesh>, PlayerError> {
        match decoded? {
            Ok(decoded) => {
                self.meshes.insert(key.clone(), PENDING_MESH);
                Ok(Some(decoded))
            }
            Err(flaw) => {
                self.notes.push(flaw);
                self.rejected.insert(key.clone());
                Ok(None)
            }
        }
    }

    /// The shape of an admitted primitive, consumed when its queue slot is planned.
    fn take_primitive(
        &mut self,
        key: &ObjectKey,
    ) -> Option<crate::player_primitives::PrimitiveMesh> {
        match self.meshes.remove(key)? {
            MeshHeld::Primitive(primitive) => Some(primitive),
            MeshHeld::Pending => None,
        }
    }

    /// Whether `key` is a built-in primitive, so the pool preserves its queue slot without decoding it.
    pub(crate) fn is_primitive_mesh(&self, key: &ObjectKey) -> bool {
        matches!(self.meshes.get(key), Some(MeshHeld::Primitive(_)))
    }

    /// The properties the shader `pptr` declares as colors, or none for no shader or one that did not decode.
    pub(crate) fn declared_colors(&mut self, owner: &Path, pptr: PPtr) -> BTreeSet<String> {
        let Ok(file) = self.files.referenced_file(owner, pptr) else {
            return BTreeSet::new();
        };
        match self.shaders.get(&(file, pptr.path_id)) {
            Some(Ok(decl)) => decl.colors.clone(),
            _ => BTreeSet::new(),
        }
    }

    /// The asset index of the object a reference from `owner` names. A texture, sprite or
    /// atlas or prefab root is planned by being referenced, and so is a prefab named by a
    /// component of its root; objects of other classes must be planned already. A game object
    /// that is not a root has no asset.
    pub(crate) fn asset_index(&mut self, owner: &Path, pptr: PPtr) -> Result<usize, String> {
        let file = self
            .files
            .referenced_file(owner, pptr)
            .map_err(|_| not_held(pptr))?;
        let key = (file, pptr.path_id);
        if let Some(primitive) = primitive_mesh(&key) {
            return Ok(self.admit_primitive(&key, primitive));
        }
        let class = self.class(&key.0, key.1).map_err(|_| not_held(pptr))?;
        if class == ClassId::GAME_OBJECT && !is_root(&mut self.files, &key) {
            return Err(format!(
                "references object {} of file {}, which is not a prefab root",
                pptr.path_id, pptr.file_id
            ));
        }
        if let Some(&index) = self.planned.get(&key) {
            return self.usable(&key, index, pptr);
        }
        if let Some(root) = self.component_prefab_root(&key, class) {
            return self.admit_usable(&root, ClassId::GAME_OBJECT, pptr);
        }
        if class == ClassId::MONO_BEHAVIOUR {
            self.check_script_asset(&key, pptr)?;
        } else if !referenced_on_demand(class) {
            return Err(not_held(pptr));
        }
        self.admit_usable(&key, class, pptr)
    }

    /// The root game object of the prefab the object at `key` is a component of, for an object
    /// of a class a reference does not plan itself. A component-typed field that names a prefab
    /// holds a pointer to a component of the prefab's root, so the reference names that prefab.
    /// A component of a child, or an object that is no component, has none.
    fn component_prefab_root(&mut self, key: &ObjectKey, class: ClassId) -> Option<ObjectKey> {
        if referenced_on_demand(class) || self.rejected.contains(key) {
            return None;
        }
        component_prefab_root(&mut self.files, key)
    }

    /// The asset index of the object at `key` of `class`, admitting it when it is new.
    fn admit_usable(
        &mut self,
        key: &ObjectKey,
        class: ClassId,
        pptr: PPtr,
    ) -> Result<usize, String> {
        match self.admit(key, class) {
            Ok(Some(index)) => self.usable(key, index, pptr),
            Ok(None) => Err(not_held(pptr)),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Whether a reference may plan the `MonoBehaviour` at `key` as a script asset: it must be a
    /// script asset rather than a component, and its fields must decode, or the reference is left
    /// out with the reason.
    fn check_script_asset(&mut self, key: &ObjectKey, pptr: PPtr) -> Result<(), String> {
        if self.rejected.contains(key) {
            return Err(not_held(pptr));
        }
        match referenced_script(&mut self.files, &key.0, key.1, &self.layouts)
            .map_err(|error| error.to_string())?
        {
            Referenced::Asset => Ok(()),
            Referenced::Component => {
                self.rejected.insert(key.clone());
                Err(not_held(pptr))
            }
            Referenced::Unreadable(cause) => Err(format!(
                "references object {} of file {}, a script asset that does not decode: {cause}",
                pptr.path_id, pptr.file_id
            )),
        }
    }

    /// The asset index of an admitted object, unless it is a shader, material or render texture
    /// that did not decode.
    fn usable(&self, key: &ObjectKey, index: usize, pptr: PPtr) -> Result<usize, String> {
        if let Some(Err(cause)) = self.render_textures.get(key) {
            return Err(unplanned_render_texture(pptr, cause));
        }
        if let Some(Err(cause)) = self.compute_shaders.get(key) {
            return Err(unplanned_compute_shader(pptr, cause));
        }
        match (self.shaders.get(key), self.materials.get(key)) {
            (Some(Err(cause)), _) => Err(unplanned_reference(pptr, cause)),
            (_, Some(Err(cause))) => Err(unplanned_material(pptr, cause)),
            _ => Ok(index),
        }
    }
}

/// References from a prefab to anything outside it are resource assets.
impl PlanSource for Registry {
    fn files(&mut self) -> &mut PlayerFiles {
        &mut self.files
    }

    fn asset(&mut self, owner: &Path, pptr: PPtr) -> Result<usize, String> {
        self.asset_index(owner, pptr)
    }
}

struct ResourcePlanner {
    registry: Registry,
    output: PathBuf,
    /// Tag names by tag index, for the objects of prefabs.
    tags: BTreeMap<u16, String>,
    assets: Vec<ResourceAsset>,
    differences: Vec<String>,
    unplanned_prefabs: usize,
}

impl ResourcePlanner {
    /// Lists the container's paths and queues the objects they name for planning.
    fn container_entries(
        &mut self,
        managers: &Path,
        container: Vec<(String, PPtr)>,
    ) -> Result<Vec<ResourceEntry>, PlayerError> {
        let mut entries = Vec::with_capacity(container.len());
        for (path, pptr) in container {
            if pptr.is_null() {
                self.differences
                    .push(format!("resource {path} names no object"));
                continue;
            }
            let key = (
                self.registry.files.referenced_file(managers, pptr)?,
                pptr.path_id,
            );
            let (class, asset) = if let Some(primitive) = primitive_mesh(&key) {
                (
                    ClassId::MESH,
                    Some(self.registry.admit_primitive(&key, primitive)),
                )
            } else {
                let class = self.registry.class(&key.0, key.1)?;
                (class, self.registry.admit(&key, class)?)
            };
            entries.push(ResourceEntry {
                path,
                class: class.to_string(),
                asset,
            });
        }
        Ok(entries)
    }

    fn plan_asset(
        &mut self,
        key: &ObjectKey,
        class: ClassId,
        layouts: &ScriptLayouts,
    ) -> Result<ResourceAsset, PlayerError> {
        let (file, path_id) = key;
        let index = self.assets.len();
        match class {
            ClassId::TEXT_ASSET => self.text_asset(file, *path_id),
            ClassId::FONT => self.font(file, *path_id),
            ClassId::TEXTURE_2D => {
                player_sprites::plan_texture(&mut self.registry, key, &self.output, index)
            }
            ClassId::TEXTURE_2D_ARRAY => {
                plan_texture_array(&mut self.registry, key, &self.output, index)
            }
            ClassId::CUBEMAP => plan_cubemap(&mut self.registry, key, &self.output, index),
            ClassId::TEXTURE_3D => plan_texture_3d(&mut self.registry, key, &self.output, index),
            ClassId::SPRITE => player_sprites::plan_sprite(&mut self.registry, key),
            ClassId::SPRITE_ATLAS => player_sprites::plan_atlas(&mut self.registry, key),
            ClassId::GAME_OBJECT => self.prefab(key, layouts),
            ClassId::SHADER => Ok(self.shader(key)),
            ClassId::COMPUTE_SHADER => Ok(self.compute_shader(key)),
            ClassId::MATERIAL => Ok(self.material(key)),
            ClassId::MESH => match self.registry.take_primitive(key) {
                Some(primitive) => Ok(ResourceAsset::PrimitiveMesh {
                    shape: primitive.shape,
                }),
                None => Err(PlayerError::Io {
                    path: key.0.clone(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("mesh path ID {} was not decoded", key.1),
                    ),
                }),
            },
            ClassId::RENDER_TEXTURE => Ok(self.render_texture(key)),
            ClassId::ANIMATION_CLIP
            | ClassId::ANIMATOR_CONTROLLER
            | ClassId::ANIMATOR_OVERRIDE_CONTROLLER => {
                plan_animation_asset(&mut self.registry, key, class)
            }
            // Only MONO_BEHAVIOUR reaches here through the walk, and it goes
            // through `script_asset_decoded` with a prefetch; this arm covers
            // no class the queue can hold, so it cannot be reached.
            _ => unreachable!("non-script classes are planned by their own arms"),
        }
    }

    /// The shader `key` as admitted: its declarations, or an error entry that names why it did
    /// not decode.
    fn shader(&mut self, key: &ObjectKey) -> ResourceAsset {
        let decoded = (self.registry.shaders.get(key).cloned())
            .unwrap_or_else(|| Err("it was not admitted".to_owned()));
        match decoded {
            Ok(decl) => ResourceAsset::Shader {
                name: decl.name,
                render_queue: decl.render_queue,
                pass_count: decl.pass_count,
                pass_names: decl.pass_names,
                keyword_names: decl.keyword_names,
                subshader_count: decl.subshader_count,
                tags: decl.tags,
                fallback: decl.fallback,
                file: decl.file,
                path_id: decl.path_id,
                hdr_colors: decl.hdr_colors.into_iter().collect(),
            },
            Err(error) => {
                let (file, path_id) = key;
                let error = format!("shader object {path_id} of {}: {error}", file.display());
                self.differences
                    .push(format!("shader did not plan: {error}"));
                ResourceAsset::UnplannedShader { error }
            }
        }
    }

    /// The compute shader `key` as admitted: its kernels, or an error entry that names why it
    /// did not decode.
    fn compute_shader(&mut self, key: &ObjectKey) -> ResourceAsset {
        let decoded = (self.registry.compute_shaders.get(key).cloned())
            .unwrap_or_else(|| Err("it was not admitted".to_owned()));
        plan_compute_shader(key, decoded, &mut self.differences)
    }

    /// The render texture `key` as admitted: its settings, or an error entry that names why it
    /// did not decode.
    fn render_texture(&mut self, key: &ObjectKey) -> ResourceAsset {
        let decoded = (self.registry.render_textures.get(key).cloned())
            .unwrap_or_else(|| Err("it was not admitted".to_owned()));
        plan_render_texture(
            &self.registry.files.data_dir,
            key,
            decoded,
            &mut self.differences,
        )
    }

    /// The material `key` as admitted, with its shader and textures planned as assets, or an
    /// error entry that names why it did not decode.
    fn material(&mut self, key: &ObjectKey) -> ResourceAsset {
        let (file, path_id) = key;
        let decoded = (self.registry.materials.get(key).cloned())
            .unwrap_or_else(|| Err("it was not admitted".to_owned()));
        match decoded {
            Ok(material) => {
                let registry = &mut self.registry;
                let mut planned = plan_material(
                    &material,
                    |pptr, _role: MaterialReferenceRole| registry.asset_index(file, pptr),
                    &mut self.differences,
                );
                planned.separate_colors(&registry.declared_colors(file, material.shader));
                ResourceAsset::Material { material: planned }
            }
            Err(error) => {
                let error = format!("material object {path_id} of {}: {error}", file.display());
                self.differences
                    .push(format!("material did not plan: {error}"));
                ResourceAsset::UnplannedMaterial { error }
            }
        }
    }

    /// The prefab whose root is `key`, or the reason it does not plan.
    fn prefab(
        &mut self,
        key: &ObjectKey,
        layouts: &ScriptLayouts,
    ) -> Result<ResourceAsset, PlayerError> {
        let planned = plan_prefab(&mut self.registry, key, &self.tags, layouts);
        let mut scene = match planned {
            Ok(scene) => scene,
            Err(error) => {
                let name = prefab_name(&mut self.registry.files, key);
                self.unplanned_prefabs += 1;
                self.differences
                    .push(format!("prefab {name} did not plan: {error}"));
                return Ok(ResourceAsset::UnplannedPrefab {
                    name,
                    error: error.to_string(),
                });
            }
        };
        let name = scene.scene.clone();
        self.differences.extend(
            scene
                .differences
                .drain(..)
                .map(|line| format!("prefab {name}: {line}")),
        );
        let relative = format!("prefabs/{}.json", self.assets.len());
        let bytes = serde_json::to_vec(&scene).expect("plans serialize");
        self.write_resource(&relative, &bytes)?;
        Ok(ResourceAsset::Prefab {
            name,
            plan: relative,
        })
    }

    /// The script asset whose fields a decode worker already read: discovery and
    /// admission run here, on the admitter, exactly as the serial path runs them;
    /// only the encode moves to an encoder thread.
    fn script_asset_decoded(
        &mut self,
        key: &ObjectKey,
        pipe: &mut pipeline::Pipeline,
        decoded: Result<
            Result<crate::player_scripts::OwnedScriptData, crate::player_scripts::ScriptFailure>,
            PlayerError,
        >,
    ) -> Result<ResourceAsset, PlayerError> {
        let (file, path_id) = key;
        let data = decoded?.map_err(|(script, reason)| PlayerError::InvalidHierarchy {
            path: file.clone(),
            reason: format!("resource object {path_id}: script {script}: {reason}"),
        })?;
        let (class, assembly) = data.class.as_ref().map_or_else(
            || {
                (
                    "UnityEngine.ScriptableObject".to_owned(),
                    "UnityEngine.CoreModule".to_owned(),
                )
            },
            |script| (script.full_name.clone(), script.assembly.clone()),
        );
        let place = format!("resource {}", data.name);
        let relative = format!("resources/{}.json", self.assets.len());
        let registry = &mut self.registry;
        // Discovery on the admitter: admits references in field order, records
        // differences in order, and returns owned resolutions for the encoder.
        // The closure reads `file` through `registry`; `place` is a String so
        // the closure can borrow it without a lifetime fight.
        let resolutions = {
            let io = registry.files.io.clone();
            let mut discovery = crate::player_values::stream_references::OwnedDiscovery::new(
                |pptr| registry.asset_index(file, pptr),
                &mut self.differences,
            );
            match io {
                Some(io) => io.class_only_measure("MonoBehaviour:discovery/admission", || {
                    discovery.fields(&place, &data.fields)
                }),
                None => discovery.fields(&place, &data.fields),
            }
        };
        let job = pipeline::EncodeJob::Fields {
            fields: data.fields,
            resolutions,
        };
        pipe.encode(self.assets.len(), self.output.join(&relative), job);
        Ok(ResourceAsset::Script {
            class,
            assembly,
            name: data.name,
            fields: relative,
        })
    }

    /// Writes the fields of the asset being planned and returns the file's relative path.
    fn write_resource(&self, relative: &str, bytes: &[u8]) -> Result<(), PlayerError> {
        let write = || player_sprites::write_resource(&self.output, relative, bytes);
        if let Some(io) = &self.registry.files.io {
            io.write(write)
        } else {
            write()
        }
    }

    /// The mesh at queue position `seq`, decoded by the pool: admission runs
    /// here, on the admitter, in queue order. A decode that rejected the
    /// mesh leaves it out of the plan, as admission does; a decoded mesh
    /// takes its asset number now and its resource bytes go to an encoder.
    fn mesh_decoded(
        &mut self,
        key: &ObjectKey,
        pipe: &mut pipeline::Pipeline,
        decoded: Result<Result<DecodedMesh, String>, PlayerError>,
    ) -> Result<ResourceAsset, PlayerError> {
        let decoded = self.registry.mesh_decoded(key, decoded)?;
        let Some(mut decoded) = decoded else {
            // A rejected mesh is not in the queue, so this arm is never
            // reached for it; the walk only takes a mesh whose admission
            // held, recorded in `meshes` by `mesh_decoded`.
            return Err(PlayerError::Io {
                path: key.0.clone(),
                source: std::io::Error::other("mesh was rejected at admission"),
            });
        };
        let relative = format!("resources/{}.bin", self.assets.len());
        decoded.plan.resource.clone_from(&relative);
        pipe.encode_bytes(
            self.assets.len(),
            self.output.join(&relative),
            decoded.bytes,
        );
        Ok(ResourceAsset::Mesh { mesh: decoded.plan })
    }

    /// The texture at queue position `seq`, decoded by the pool. The
    /// asset number is assigned here, on the admitter; inline pixels go
    /// to an encoder thread and streamed pixels are already located.
    fn texture_decoded(
        &mut self,
        pipe: &mut pipeline::Pipeline,
        decoded: Result<pipeline::DecodedTexture, PlayerError>,
    ) -> Result<ResourceAsset, PlayerError> {
        use crate::player_resource_assets::LayeredTextureAsset;
        use crate::player_sprites::Texture2DAsset;
        enum TextureAsset {
            Flat(Texture2DAsset),
            Layered(LayeredTextureAsset),
        }
        let decoded = decoded?;
        let index = self.assets.len();
        let class = decoded.class;
        let mut texture = match decoded.asset {
            pipeline::DecodedTextureAsset::Texture2D(texture) => TextureAsset::Flat(texture),
            pipeline::DecodedTextureAsset::Layered(texture) => TextureAsset::Layered(texture),
        };
        if let Some(pixels) = decoded.pixels {
            let relative = format!("resources/{index}.bin");
            let data = crate::player_sprites::TextureData {
                file: relative.clone().into(),
                offset: 0,
                size: pixels.len() as u64,
            };
            match &mut texture {
                TextureAsset::Flat(flat) => flat.data = data,
                TextureAsset::Layered(layered) => layered.data = data,
            }
            pipe.encode_bytes(index, self.output.join(&relative), pixels);
        }
        let asset = match (class, texture) {
            (ClassId::TEXTURE_2D, TextureAsset::Flat(texture)) => {
                ResourceAsset::Texture2D { texture }
            }
            (ClassId::CUBEMAP, TextureAsset::Flat(texture)) => ResourceAsset::Cubemap { texture },
            (ClassId::TEXTURE_2D_ARRAY, TextureAsset::Layered(texture)) => {
                ResourceAsset::Texture2DArray { texture }
            }
            (ClassId::TEXTURE_3D, TextureAsset::Layered(texture)) => {
                ResourceAsset::Texture3D { texture }
            }
            _ => unreachable!("texture decode class matches its asset shape"),
        };
        Ok(asset)
    }

    /// The sprite at queue position `seq`, decoded by the pool. Only the
    /// texture reference is admitted here, on the admitter, in queue
    /// order; the decode (including the atlas placement lookup) ran in
    /// the worker.
    fn sprite_decoded(
        &mut self,
        _key: &ObjectKey,
        decoded: Result<crate::player_sprites::SpriteParts, PlayerError>,
    ) -> Result<ResourceAsset, PlayerError> {
        let parts = decoded?;
        self.registry.notes.extend(parts.notes.iter().cloned());
        let texture = player_sprites::asset_ref(
            &mut self.registry,
            &parts.placed.owner,
            parts.placed.texture,
            &format!("{}.texture", parts.place),
        );
        Ok(ResourceAsset::Sprite {
            sprite: parts.into_asset(texture),
        })
    }

    fn font(&mut self, file: &Path, path_id: i64) -> Result<ResourceAsset, PlayerError> {
        let FontRange {
            name,
            file,
            offset,
            length,
        } = font_range(&mut self.registry.files, file, path_id)?;
        Ok(ResourceAsset::Font {
            name,
            file,
            offset,
            length,
        })
    }

    fn text_asset(&mut self, file: &Path, path_id: i64) -> Result<ResourceAsset, PlayerError> {
        let open = self.registry.files.open_path(file)?;
        let asset: TextAsset = open.decode(path_id)?;
        let object = *open.file.object(path_id).expect("decoded objects exist");
        let at = |position: usize| object.offset + position as u64;
        Ok(ResourceAsset::TextAsset {
            name: asset.name,
            file: std::path::absolute(file).map_err(|error| PlayerError::Io {
                path: file.to_owned(),
                source: error,
            })?,
            offset: at(asset.contents.start),
            length: (asset.contents.end - asset.contents.start) as u64,
        })
    }
}
