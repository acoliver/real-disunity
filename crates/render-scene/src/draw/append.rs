//! Appending and replacing textures, materials and meshes of a resident scene.
//!
//! The CPU half ([`PreparedAppend`] and the replacement types) needs no device. It prepares only
//! the new bytes. The GPU half uploads only those bytes, builds the imports only for the new or
//! affected materials and extends the per-resource tables, so its cost follows the size of the
//! edit. Anything that depends on state shared by the whole scene (impostor atlases, fade
//! thresholds and references, terrain contact, specular cubes, effects that hold texture or
//! mesh views) is refused with [`DrawError::NeedsRebuild`] before any upload.
use std::collections::BTreeSet;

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
use crate::renderer::ScenePipelines;
use crate::texture::{OwnedPreparedTexture, prepare_texture};
use crate::upload::upload_texture;
use worldrunner_render_gpu::resource::upload_buffer;

pub(super) fn declared_material_indices(
    programs: &crate::object::GameMaterialPrograms,
) -> std::collections::BTreeSet<usize> {
    programs
        .iter()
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

mod mesh;
pub use mesh::PreparedMeshReplacement;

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
    /// as an append counts them, and the specular cubes. The presentation budget reserves this
    /// when the scene is built and again for a full rebuild, so appended resources stay counted.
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

    /// Device bytes the scene keeps, or holds during its upload, besides its material
    /// textures: meshes, the skin palette, environment storage and its preparation, terrain
    /// layer sources, the material page pool its terrain asks for, and what the game's own
    /// render programs declare. A texture tier counts them before it chooses.
    ///
    /// # Errors
    /// Fails when an allocation exceeds the device limits.
    pub fn resident_bytes_besides_textures(
        &self,
        limits: &wgpu::Limits,
    ) -> Result<u64, &'static str> {
        let mut set = super::source_environment::transient_allocations(&self.scene)
            .map_err(|_| "environment preparation allocations")?;
        set.extend(self.scene_allocations());
        set.extend(mesh_storage(&self.meshes));
        if let Some(source) = self.terrain.as_ref().and_then(|t| t.layered.as_ref()) {
            set.extend(source.allocations());
        }
        let pages = self
            .scene
            .terrain()
            .and_then(worldrunner_render_plan::SceneTerrain::page_policy)
            .map_or(0, worldrunner_render_plan::TerrainPagePolicy::budget_bytes);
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

/// A texture swapped in place, with the materials whose bind groups must be rebuilt.
#[derive(Debug)]
pub struct PreparedTextureReplacement {
    index: usize,
    texture: OwnedPreparedTexture,
    materials: Vec<(usize, SceneMaterial)>,
}

impl PreparedTextureReplacement {
    /// Prepares `texture` as the new contents of `handle` in `scene`, which still holds the old
    /// contents.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError::NeedsRebuild`] when the old or new texture is a specular cube, or
    /// when something other than the plain maps of ordinary object materials uses the texture:
    /// terrain, decals, impostors, fade thresholds, wind fields or sky effects.
    pub fn new(
        scene: &RenderScene,
        handle: TextureHandle,
        texture: &SceneTexture,
    ) -> Result<Self, DrawError> {
        let index = table_index(handle);
        let old = scene.resources().textures().get(index);
        if matches!(
            old.map(SceneTexture::payload),
            Some(SceneTexture::SpecularCube(_))
        ) {
            return Err(needs_rebuild(
                "texture",
                index,
                "the old texture is a specular cube",
            ));
        }
        require_plain_effects(scene, "texture", index)?;
        let uses = material_uses(scene, handle)?;
        let copied = copied_materials(scene)?;
        if let Some((material, _)) = uses
            .iter()
            .find(|(material, _)| copied.contains(&u32::try_from(*material).unwrap_or(u32::MAX)))
        {
            return Err(needs_rebuild(
                "material",
                *material,
                "terrain palettes and decals hold their own copies of texture contents",
            ));
        }
        Ok(Self {
            index,
            texture: prepare_plain_texture(index, texture)?,
            materials: uses,
        })
    }

    /// The device features the new texture needs.
    #[must_use]
    pub fn required_features(&self) -> wgpu::Features {
        texture_features(std::slice::from_ref(&self.texture))
    }

    /// The device storage the replacement asks for.
    #[must_use]
    pub fn allocations(&self) -> ResourceAllocations {
        ResourceAllocations {
            textures: vec![texture_storage(&self.texture)],
            ..ResourceAllocations::default()
        }
    }
}

/// The materials that sample `handle`, each with its handle, or the first one that uses it
/// through shared state.
fn material_uses(
    scene: &RenderScene,
    handle: TextureHandle,
) -> Result<Vec<(usize, SceneMaterial)>, DrawError> {
    let mut uses = Vec::new();
    for (index, material) in scene.resources().materials().iter().enumerate() {
        let maps = [
            Some(material.albedo()),
            material.normal(),
            material.roughness_metallic(),
            material.ambient_occlusion(),
            material.self_illumination(),
        ];
        if maps.contains(&Some(handle)) || uses_texture(material, handle) {
            admit_material(index, material)?;
            uses.push((index, *material));
        }
    }
    Ok(uses)
}

/// The materials terrain palettes and decals copy texture contents for.
fn copied_materials(scene: &RenderScene) -> Result<BTreeSet<u32>, DrawError> {
    if scene
        .terrain()
        .is_some_and(|terrain| terrain.layered_source().is_some())
    {
        return Err(needs_rebuild(
            "texture",
            0,
            "layered terrain keeps its own copies of texture contents",
        ));
    }
    Ok(scene
        .terrain()
        .into_iter()
        .flat_map(|terrain| terrain.surfaces().iter().map(|s| s.material().raw()))
        .chain(scene.decals().iter().map(|decal| decal.material.raw()))
        .collect())
}

/// Whether a material refused for shared state names `handle` among its extra maps.
fn uses_texture(material: &SceneMaterial, handle: TextureHandle) -> bool {
    let atlas = material.impostor();
    let field = material
        .features()
        .and_then(|features| features.wind)
        .and_then(worldrunner_render_plan::SceneWind::field)
        .map(worldrunner_render_plan::ScenePlanarWindField::texture);
    let fade = match material.fade_coverage() {
        SceneFadeCoverage::Hashed => None,
        SceneFadeCoverage::Threshold { texture, .. } => Some(texture),
    };
    [
        atlas.and_then(|atlas| atlas.relief().map(|relief| relief.0)),
        atlas.and_then(worldrunner_render_plan::SceneImpostor::borders),
        field,
        fade,
    ]
    .contains(&Some(handle))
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
    fn admit_skins(&self, prepared: &PreparedAppend) -> Result<(), DrawError> {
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
        prepared: PreparedAppend,
        source: &SceneAppend,
    ) -> Result<(), DrawError> {
        if prepared.base != self.resource_base() {
            return Err(needs_rebuild(
                "append",
                prepared.base.textures,
                "it was prepared against other resident tables",
            ));
        }
        self.admit_skins(&prepared)?;
        let storage = prepared.allocations().merged();
        super::admission::admit(device, authority.census(), &storage)?;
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
            new_material_uploads(device, &inputs, &prepared.materials)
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
        self.mesh_selection.extend(prepared.selection);
        self.instances
            .extend_resources(&prepared.materials, self.meshes.len());
        self.instances.skin.extend_meshes(prepared.skeletons);
        Ok(())
    }

    /// Uploads the new contents of one texture and rebinds the materials that sample it.
    ///
    /// Nothing changes when this fails.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError`] for a handle outside the resident table or a failed upload.
    pub fn replace_texture_prepared(
        &mut self,
        device: &Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        pipelines: &ScenePipelines,
        replacement: &PreparedTextureReplacement,
    ) -> Result<(), DrawError> {
        let index = replacement.index;
        if index >= self.retained.textures.len() {
            return Err(needs_rebuild("texture", index, "it is not resident"));
        }
        let bytes = replacement.texture.as_prepared().payload_bytes();
        let texture = upload_texture(device, authority, &replacement.texture.as_prepared())?;
        let texture = authority.census().track_texture(
            worldrunner_render_gpu::census::ResourceClass::Texture,
            "scene texture",
            texture,
        );
        let fresh = texture.create_view(&TextureViewDescriptor::default());
        let tables = replacement_material_tables(self, device, replacement, index, &fresh);
        let prepared_imports = if self.objects.has_declared_materials() {
            let mut resident = resident_texture_resources(&self.retained.textures);
            resident[index] = texture.resource();
            Some(self.objects.prepare_declared_import_refresh(&resident)?)
        } else {
            None
        };
        self.resource_counters.replace_texture(index, bytes);
        self.retained.textures[index] = texture;
        self.retained.lent_textures.get_mut().take();
        if let Some(prepared_imports) = prepared_imports {
            self.objects
                .install_declared_import_refresh(prepared_imports);
        }
        for (at, table) in tables {
            self.objects.replace(at, table);
        }
        self.objects.warm(pipelines.object_context());
        // Alpha-tested casters cut their shadow from the replaced texels.
        self.casters.global();
        Ok(())
    }
}

fn replacement_material_tables(
    scene: &SceneGpu,
    device: &Device,
    replacement: &PreparedTextureReplacement,
    index: usize,
    fresh: &TextureView,
) -> Vec<(usize, worldrunner_render_program::runtime::ImportTable)> {
    let resident = &scene.retained.textures;
    let lookup = |handle: TextureHandle| -> TextureView {
        let at = table_index(handle);
        if at == index {
            fresh.clone()
        } else {
            resident[at].create_view(&TextureViewDescriptor::default())
        }
    };
    let placeholder = scene
        .retained
        .placeholder
        .create_view(&TextureViewDescriptor::default());
    let inputs = GroupInputs {
        placeholder: &placeholder,
        heights: &scene.retained.contact_heights,
        view: &lookup,
    };
    let mut samplers = crate::sampling::MaterialSamplers::default();
    replacement
        .materials
        .iter()
        .map(|(at, material)| {
            let sampler = samplers.get(device, material);
            let uniform = &scene.retained.material_uniforms[*at];
            (*at, material_imports(&inputs, material, uniform, sampler))
        })
        .collect()
}

/// One uniform buffer and one table of imports for each new material.
fn new_material_uploads(
    device: &Device,
    inputs: &GroupInputs<'_>,
    materials: &[worldrunner_render_plan::SceneMaterial],
) -> (Vec<wgpu::Buffer>, Vec<LentMaterial>) {
    let mut samplers = crate::sampling::MaterialSamplers::default();
    let mut uniforms = Vec::with_capacity(materials.len());
    let mut tables = Vec::with_capacity(materials.len());
    for material in materials {
        let bytes = crate::pipeline::MaterialUniform::from_material(material).to_bytes();
        let uniform = upload_buffer(device, "material", BufferUsages::UNIFORM, &bytes);
        let sampler = samplers.get(device, material);
        tables.push(LentMaterial {
            table: material_imports(inputs, material, &uniform, sampler),
            uniform: bytes,
            alpha_mode: material.alpha_mode(),
        });
        uniforms.push(uniform);
    }
    (uniforms, tables)
}
