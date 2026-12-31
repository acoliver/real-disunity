//! Appending and replacing textures, materials and meshes of a resident scene.
//!
//! The CPU half ([`PreparedAppend`] and [`PreparedReplacements`]) needs no device. It prepares only
//! the new bytes. The GPU half uploads only those bytes, builds the imports only for the new or
//! affected materials and extends the per-resource tables, so its cost follows the size of the
//! edit. Anything that depends on state shared by the whole scene (impostor atlases, fade
//! thresholds and references, terrain contact, specular cubes, effects that hold texture or
//! mesh views) is refused with [`DrawError::NeedsRebuild`] before any upload.

use wgpu::{BufferUsages, Device, TextureView, TextureViewDescriptor};
use worldrunner_render_gpu::configuration::AllocationSet;
use worldrunner_render_plan::{
    RenderScene, SceneAppend, SceneFadeCoverage, SceneMaterial, SceneTexture, SkeletonHandle,
    TextureHandle,
};

use super::resources::{GroupInputs, material_imports, table_index, upload_textures};
use super::visibility::MeshSelection;
use super::{DrawError, PreparedScene, ResourceAllocations, SceneGpu, descriptors, prepared};
use crate::instances::skin::{SkinNeed, skin_needs};
use crate::object::prepared::LentMaterial;
use crate::pipeline::MATERIAL_UNIFORM_BYTES;
use crate::renderer::ScenePipelines;
use crate::texture::{OwnedPreparedTexture, prepare_texture};
use worldrunner_render_gpu::resource::upload_buffer;

mod replace;
pub use replace::PreparedReplacements;

/// The materials whose placements need object ids: those bound by a program that reads the engine
/// instance stream. An id replaces a placement's foliage wind there; group-only programs read none.
pub(super) fn placement_material_indices(
    programs: &crate::object::GameMaterialPrograms,
) -> std::collections::BTreeSet<usize> {
    programs
        .iter()
        .filter(|(_, program)| !program.streams.groups_only())
        .flat_map(|(_, program)| program.bound_material_indices())
        .collect()
}

pub(super) fn resident_texture_resources(
    textures: &[worldrunner_render_gpu::census::Tracked<wgpu::Texture>],
) -> Vec<wgpu::Texture> {
    textures
        .iter()
        .map(worldrunner_render_gpu::census::Tracked::resource)
        .collect()
}

/// The table sizes of the resident scene an append was prepared against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceBase {
    pub textures: usize,
    pub materials: usize,
    pub meshes: usize,
}

fn needs_rebuild(item: &'static str, index: usize, reason: &'static str) -> DrawError {
    DrawError::NeedsRebuild {
        item,
        index,
        reason,
    }
}

/// Appended items in upload form. Preparing one needs no device or GPU access.
#[derive(Debug)]
pub struct PreparedAppend {
    base: ResourceBase,
    textures: Vec<OwnedPreparedTexture>,
    meshes: Vec<prepared::PreparedMesh>,
    selection: Vec<MeshSelection>,
    /// The skeleton of each skinned level of each appended mesh.
    skeletons: Vec<Vec<SkeletonHandle>>,
    /// What each appended mesh asks of the resident skeleton table.
    needs: Vec<Vec<SkinNeed>>,
    materials: Vec<SceneMaterial>,
}

impl PreparedAppend {
    /// Prepares the textures and meshes of `append` and checks its materials, whose handles
    /// follow the `base` tables.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError::NeedsRebuild`] naming the first item whose features need the whole
    /// resident scene rebuilt, and the preparation errors of a full upload for any other item.
    pub fn new(base: ResourceBase, append: &SceneAppend) -> Result<Self, DrawError> {
        descriptors::validate_materials(&append.materials)?;
        for (offset, material) in append.materials.iter().enumerate() {
            admit_material(base.materials + offset, material)?;
        }
        let mut textures = Vec::with_capacity(append.textures.len());
        for (offset, texture) in append.textures.iter().enumerate() {
            textures.push(prepare_plain_texture(base.textures + offset, texture)?);
        }
        let mut meshes = Vec::with_capacity(append.meshes.len());
        let mut selection = Vec::with_capacity(append.meshes.len());
        for (offset, mesh) in append.meshes.iter().enumerate() {
            meshes.push(prepared::prepare_mesh(base.meshes + offset, mesh, &[])?);
            selection.push(MeshSelection::new(mesh));
        }
        Ok(Self {
            base,
            textures,
            meshes,
            selection,
            skeletons: append
                .meshes
                .iter()
                .map(crate::instances::skin::mesh_skeletons)
                .collect(),
            needs: append.meshes.iter().map(skin_needs).collect(),
            materials: append.materials.clone(),
        })
    }

    /// The device storage this append asks for, for admission against a byte budget before
    /// anything is uploaded.
    #[must_use]
    pub fn allocations(&self) -> ResourceAllocations {
        ResourceAllocations {
            textures: self.textures.iter().map(texture_storage).collect(),
            meshes: mesh_storage(&self.meshes),
            scene: AllocationSet::default(),
        }
    }

    /// The complete device census request for this append, including each material uniform.
    #[must_use]
    pub fn upload_allocations(&self) -> AllocationSet {
        let mut allocations = self.allocations().merged();
        allocations.extend(uniform_storage(&self.materials));
        allocations
    }

    /// The device features the prepared textures need.
    #[must_use]
    pub fn required_features(&self) -> wgpu::Features {
        texture_features(&self.textures)
    }

    /// Whether the append has anything to upload or bind.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty() && self.meshes.is_empty() && self.materials.is_empty()
    }

    fn texture_bytes(&self) -> Vec<u64> {
        self.textures
            .iter()
            .map(|texture| texture.as_prepared().payload_bytes())
            .collect()
    }

    fn mesh_bytes(&self) -> Vec<u64> {
        self.meshes.iter().map(mesh_payload_bytes).collect()
    }
}

impl PreparedScene {
    /// The device storage the whole scene keeps resident: every plain texture and mesh, counted
    /// as an append counts them, and the specular cubes. The census
    /// checks this set on scene build and full rebuild; an append is admitted as its own upload.
    #[must_use]
    pub fn resident_allocations(&self) -> ResourceAllocations {
        let sources = self.scene.resources().textures();
        let textures = sources.iter().zip(&self.textures);
        ResourceAllocations {
            textures: textures
                .map(|(source, texture)| {
                    if matches!(source.payload(), SceneTexture::SpecularCube(_)) {
                        // The scene set counts cubes with the environment.
                        AllocationSet::default()
                    } else {
                        texture_storage(texture)
                    }
                })
                .collect(),
            meshes: mesh_storage(&self.meshes),
            scene: self.scene_allocations(),
        }
    }

    /// The device request a full upload checks before it creates anything: the resident storage
    /// and each material uniform.
    #[must_use]
    pub fn upload_allocations(&self) -> AllocationSet {
        let mut allocations = self.resident_allocations().merged();
        allocations.extend(self.material_uniforms());
        allocations
    }

    /// The uniform buffer of each material, which the scheduler's descriptors leave out.
    pub(crate) fn material_uniforms(&self) -> AllocationSet {
        uniform_storage(self.scene.resources().materials())
    }

    /// Device bytes the scene keeps, or holds during its upload, besides its material
    /// textures: meshes, material uniforms, skin palette, environment storage and preparation, terrain
    /// layer sources, the material page pool its terrain asks for, and what the game's own
    /// render programs declare. Environment cube output is included here; callers must omit
    /// that same output from their separate fixed-texture total. Full inventory validation
    /// still includes host staging, while the returned device total excludes it.
    ///
    /// # Errors
    /// Fails when an allocation exceeds the device limits.
    pub fn resident_bytes_besides_textures(
        &self,
        limits: &wgpu::Limits,
    ) -> Result<u64, &'static str> {
        let preparation = super::source_environment::transient_allocations(&self.scene)
            .map_err(|_| "environment preparation allocations")?;
        preparation.validate(limits)?;
        let mut set = self.scene_allocations();
        let device_bytes = preparation.gpu_bytes(limits)?;
        if device_bytes != 0 {
            set.external("environment preparation", device_bytes);
        }
        set.extend(mesh_storage(&self.meshes));
        set.extend(self.material_uniforms());
        let mut pages = self
            .scene
            .terrain()
            .and_then(worldrunner_render_plan::SceneTerrain::page_policy)
            .map_or(0, worldrunner_render_plan::TerrainPagePolicy::budget_bytes);
        if let Some(source) = self.terrain.as_ref().and_then(|t| t.layered.as_ref()) {
            let allocations = source.allocations();
            // The pool shares the draw source. Only its remaining budget adds to the upload.
            if pages != 0 {
                pages = pages.saturating_sub(allocations.validate(limits)?);
            }
            set.extend(allocations);
        }
        Ok(set.validate(limits)?.saturating_add(pages))
    }

    /// Storage no resource edit replaces: the environment and the skin palette.
    fn scene_allocations(&self) -> AllocationSet {
        let mut set = super::source_environment::resident_allocations(&self.scene);
        if !self.palette.is_empty() {
            set.buffer("scene skin palette", self.palette.bytes().len() as u64, 1);
        }
        set
    }
}

fn texture_features(textures: &[OwnedPreparedTexture]) -> wgpu::Features {
    textures
        .iter()
        .fold(wgpu::Features::empty(), |features, texture| {
            features | texture.as_prepared().format().required_features()
        })
}

fn texture_storage(texture: &OwnedPreparedTexture) -> AllocationSet {
    let texture = texture.as_prepared();
    let mips = u32::try_from(texture.mips().len()).unwrap_or(u32::MAX);
    let mut set = AllocationSet::default();
    set.texture(
        "scene material texture",
        [texture.width(), texture.height(), 1],
        texture.format(),
        [mips, 1],
        1,
    );
    set
}

fn uniform_storage(materials: &[SceneMaterial]) -> AllocationSet {
    let mut set = AllocationSet::default();
    for _ in materials {
        set.buffer("material", MATERIAL_UNIFORM_BYTES as u64, 1);
    }
    set
}

fn mesh_storage(meshes: &[prepared::PreparedMesh]) -> AllocationSet {
    let mut set = AllocationSet::default();
    for lod in meshes.iter().flat_map(|mesh| &mesh.lods) {
        let buffers = [
            ("scene mesh vertices", Some(&lod.vertices)),
            ("scene mesh indices", Some(&lod.indices)),
            ("scene mesh card complement", lod.transition.as_ref()),
        ];
        for (name, bytes) in buffers {
            if let Some(bytes) = bytes.filter(|bytes| !bytes.is_empty()) {
                set.buffer(name, (bytes.len() as u64).next_multiple_of(4), 1);
            }
        }
    }
    set
}

fn mesh_payload_bytes(mesh: &prepared::PreparedMesh) -> u64 {
    mesh.lods
        .iter()
        .map(|lod| {
            (lod.vertices.len() + lod.indices.len() + lod.transition.as_ref().map_or(0, Vec::len))
                as u64
        })
        .sum()
}

fn prepare_plain_texture(
    index: usize,
    texture: &SceneTexture,
) -> Result<OwnedPreparedTexture, DrawError> {
    if matches!(texture.payload(), SceneTexture::SpecularCube(_)) {
        return Err(needs_rebuild(
            "texture",
            index,
            "specular cubes are filtered and reserved with the whole scene",
        ));
    }
    prepare_texture(texture)
        .map(crate::texture::PreparedTexture::into_owned)
        .map_err(|source| DrawError::Texture { index, source })
}

/// Refuses materials whose bind groups or uniforms depend on state shared by all materials.
fn admit_material(index: usize, material: &SceneMaterial) -> Result<(), DrawError> {
    let reason = if material.impostor().is_some() {
        Some("impostor atlases are validated and bound with the whole scene")
    } else if !matches!(material.fade_coverage(), SceneFadeCoverage::Hashed)
        || material.fade_reference().is_some()
    {
        Some("fade thresholds and references share one storage buffer")
    } else if material.terrain_contact().is_some() {
        Some("terrain contact reads the scene's height buffer")
    } else if material
        .features()
        .and_then(|features| features.wind)
        .and_then(worldrunner_render_plan::SceneWind::field)
        .is_some()
    {
        Some("wind fields are validated and bound with the whole scene")
    } else {
        None
    };
    reason.map_or(Ok(()), |reason| {
        Err(needs_rebuild("material", index, reason))
    })
}

/// Refuses effects that keep views of textures or meshes the replacement would leave stale.
fn require_plain_effects(
    scene: &RenderScene,
    item: &'static str,
    index: usize,
) -> Result<(), DrawError> {
    let Some(effects) = scene.effects() else {
        return Ok(());
    };
    if effects.atmosphere().is_some()
        || effects.environment().is_some()
        || effects.water_settings().is_some()
        || !effects.water_bodies().is_empty()
    {
        return Err(needs_rebuild(
            item,
            index,
            "sky, environment and water effects keep their own views of resources",
        ));
    }
    Ok(())
}

impl SceneGpu {
    /// The table sizes an append to this scene must have been prepared against.
    #[must_use]
    pub fn resource_base(&self) -> ResourceBase {
        ResourceBase {
            textures: self.retained.textures.len(),
            materials: self.retained.material_uniforms.len(),
            meshes: self.meshes.len(),
        }
    }

    /// Refuses an append whose meshes name a skeleton or joint the resident tables lack, which
    /// would leave placements of the mesh that cannot be admitted.
    fn validate_append(&self, prepared: &PreparedAppend) -> Result<(), DrawError> {
        if prepared.base != self.resource_base() {
            return Err(needs_rebuild(
                "append",
                prepared.base.textures,
                "it was prepared against other resident tables",
            ));
        }
        for (offset, needs) in prepared.needs.iter().enumerate() {
            self.instances
                .skin
                .admit(needs)
                .map_err(|source| DrawError::SkinReference {
                    mesh: prepared.base.meshes + offset,
                    source,
                })?;
        }
        Ok(())
    }

    /// Uploads the textures and meshes of `prepared`, binds its materials and makes them
    /// addressable after the resident ones. `source` is the append `prepared` was made from.
    ///
    /// Nothing changes when this fails.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError`] for an append prepared against other table sizes, one whose meshes
    /// name skeletons or joints the resident tables lack, or a failed upload.
    pub fn append_prepared(
        &mut self,
        device: &Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        pipelines: &ScenePipelines,
        prepared: impl std::borrow::Borrow<PreparedAppend>,
        source: &SceneAppend,
    ) -> Result<(), DrawError> {
        let prepared = prepared.borrow();
        self.validate_append(prepared)?;
        self.admit_resource_edit(device, &prepared.upload_allocations())?;
        let (textures, new_views) = upload_textures(device, authority, &prepared.textures)?;
        let old_count = self.retained.textures.len();
        let (uniforms, tables) = {
            let resident = &self.retained.textures;
            let lookup = |handle: TextureHandle| -> TextureView {
                let index = table_index(handle);
                new_views.get(index.wrapping_sub(old_count)).map_or_else(
                    || resident[index].create_view(&TextureViewDescriptor::default()),
                    Clone::clone,
                )
            };
            let placeholder = self
                .retained
                .placeholder
                .create_view(&TextureViewDescriptor::default());
            let inputs = GroupInputs {
                placeholder: &placeholder,
                heights: &self.retained.contact_heights,
                view: &lookup,
            };
            new_material_uploads(device, authority.census(), &inputs, &prepared.materials)?
        };
        let meshes = self
            .arena
            .upload(device, authority.census(), &prepared.meshes, |_, _| None)?;
        self.decals.append(source)?;
        self.resource_counters
            .append(&prepared.texture_bytes(), &prepared.mesh_bytes());
        self.resource_counters
            .impostors
            .extend(prepared.materials.iter().map(|m| m.impostor().is_some()));
        self.retained.textures.extend(textures);
        self.retained.lent_textures.get_mut().take();
        self.retained.material_uniforms.extend(uniforms);
        self.objects.extend(tables);
        self.blend_summary.extend(&prepared.materials);
        self.objects.warm(pipelines.object_context());
        self.meshes.extend(meshes);
        self.retained.lent_meshes.get_mut().take();
        self.mesh_selection.extend_from_slice(&prepared.selection);
        self.instances
            .extend_resources(&prepared.materials, self.meshes.len());
        self.instances
            .skin
            .extend_meshes(prepared.skeletons.clone());
        Ok(())
    }
}

/// One uniform buffer and one table of imports for each new material.
fn new_material_uploads(
    device: &Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    inputs: &GroupInputs<'_>,
    materials: &[worldrunner_render_plan::SceneMaterial],
) -> Result<
    (
        Vec<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
        Vec<LentMaterial>,
    ),
    DrawError,
> {
    let mut samplers = crate::sampling::MaterialSamplers::default();
    let mut uniforms = Vec::with_capacity(materials.len());
    let mut tables = Vec::with_capacity(materials.len());
    for material in materials {
        let bytes = crate::pipeline::MaterialUniform::from_material(material).to_bytes();
        let uniform = upload_buffer(device, census, "material", BufferUsages::UNIFORM, &bytes)?;
        let sampler = samplers.get(device, material);
        tables.push(LentMaterial {
            table: material_imports(inputs, material, &uniform, sampler),
            uniform: bytes,
            alpha_mode: material.alpha_mode(),
        });
        uniforms.push(uniform);
    }
    Ok((uniforms, tables))
}

impl SceneGpu {
    pub(super) fn admit_resource_edit(
        &mut self,
        device: &Device,
        allocations: &AllocationSet,
    ) -> Result<(), DrawError> {
        let authority = self.retired.authority().clone();
        self.retired.collect(authority.completed_serial());
        let refused = match super::admission::admit(device, authority.census(), allocations) {
            Err(error) if matches!(&error, DrawError::Memory(refusal) if refusal.cause.is_none()) => {
                error
            }
            admitted => return admitted,
        };
        let Some(serial) = self.retired.newest_serial() else {
            return Err(refused);
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        if authority
            .await_completion_record(device, serial, deadline)
            .is_err()
        {
            return Err(refused);
        }
        self.retired.collect(authority.completed_serial());
        super::admission::admit(device, authority.census(), allocations)
    }
}
