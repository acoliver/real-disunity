//! Replacing textures and meshes of a resident scene in place, any number of them together.
use std::collections::{BTreeMap, BTreeSet};

use wgpu::{Device, Texture, TextureView, TextureViewDescriptor};
use worldrunner_render_gpu::census::Tracked;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_plan::{
    RenderScene, SceneFadeCoverage, SceneImpostor, SceneMaterial, SceneMesh, ScenePlanarWindField,
    SceneReplacements, SceneTexture, SceneWind, SkeletonHandle, TextureHandle,
};
use worldrunner_render_program::runtime::ImportTable;

use super::{
    admit_material, mesh_payload_bytes, mesh_storage, needs_rebuild, prepare_plain_texture,
    require_plain_effects, resident_texture_resources, texture_features, texture_storage,
};
use crate::draw::mesh_arena::GpuMesh;
use crate::draw::resources::{GroupInputs, material_imports, table_index, upload_textures};
use crate::draw::visibility::MeshSelection;
use crate::draw::{DrawError, ResourceAllocations, SceneGpu, descriptors, prepared};
use crate::instances::skin::{SkinNeed, mesh_skeletons, skin_needs};
use crate::object::prepared::PreparedImportRefresh;
use crate::renderer::ScenePipelines;
use crate::texture::OwnedPreparedTexture;

/// What one replaced mesh changes besides its buffers.
#[derive(Debug)]
struct MeshEdit {
    index: usize,
    selection: MeshSelection,
    skeletons: Vec<SkeletonHandle>,
    needs: Vec<SkinNeed>,
    /// The unpack value of each declared level.
    unpacks: Vec<Option<[f32; 4]>>,
}

impl MeshEdit {
    fn new(index: usize, mesh: &SceneMesh) -> Self {
        Self {
            index,
            selection: MeshSelection::new(mesh),
            skeletons: mesh_skeletons(mesh),
            needs: skin_needs(mesh),
            unpacks: mesh
                .lods()
                .iter()
                .map(|lod| lod.declared_vertices())
                .map(|vertices| vertices.map(|vertices| vertices.unpack.unwrap_or([1.0; 4])))
                .collect(),
        }
    }
}

/// New contents for resident textures and meshes in upload form, with the materials whose
/// imports must be rebuilt. Preparing them needs no device or GPU access.
#[derive(Debug)]
pub struct PreparedReplacements {
    textures: Vec<OwnedPreparedTexture>,
    /// The table index of each entry of `textures`.
    texture_indices: Vec<usize>,
    /// The contents decals placed later are built from. Shares its bytes with the scene's copy.
    texture_sources: SceneReplacements,
    meshes: Vec<prepared::PreparedMesh>,
    /// What each entry of `meshes` changes, and its table index.
    mesh_edits: Vec<MeshEdit>,
    /// The materials that sample a replaced texture, each once.
    materials: Vec<(usize, SceneMaterial)>,
}

impl PreparedReplacements {
    /// Prepares `replacements` for `scene`, which still holds the old contents.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError::Replacement`] when a handle is outside its table or named twice.
    /// Returns [`DrawError::NeedsRebuild`] when an old or new texture is a specular cube, when
    /// something other than the plain maps of ordinary object materials uses a replaced texture
    /// (terrain, decals, impostors, fade thresholds or wind fields), or when sky, environment or
    /// water effects are present, because they keep their own views of textures and meshes.
    /// Returns the preparation errors of a full upload for any other entry.
    pub fn new(scene: &RenderScene, replacements: &SceneReplacements) -> Result<Self, DrawError> {
        replacements
            .validate_handles(scene)
            .map_err(DrawError::Replacement)?;
        let texture_indices: Vec<_> = replacements
            .textures
            .iter()
            .map(|(handle, _)| table_index(*handle))
            .collect();
        for &index in &texture_indices {
            admit_old_texture(scene, index)?;
        }
        let materials = rebound_materials(scene, replacements)?;
        let textures = replacements
            .textures
            .iter()
            .zip(&texture_indices)
            .map(|((_, texture), &index)| prepare_plain_texture(index, texture))
            .collect::<Result<_, _>>()?;
        let mut meshes = Vec::with_capacity(replacements.meshes.len());
        let mut mesh_edits = Vec::with_capacity(replacements.meshes.len());
        for (handle, mesh) in &replacements.meshes {
            let index = usize::try_from(handle.raw()).expect("u32 table index fits usize");
            require_plain_effects(scene, "mesh", index)?;
            meshes.push(prepared::prepare_mesh(
                index,
                mesh,
                scene.geometry().declared_formats(),
            )?);
            mesh_edits.push(MeshEdit::new(index, mesh));
        }
        Ok(Self {
            textures,
            texture_indices,
            texture_sources: SceneReplacements {
                textures: replacements.textures.clone(),
                meshes: Vec::new(),
            },
            meshes,
            mesh_edits,
            materials,
        })
    }

    /// Whether there is nothing to replace.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty() && self.meshes.is_empty()
    }

    /// The device storage the replacements ask for: one set for each texture in batch order, and
    /// one for all meshes.
    #[must_use]
    pub fn allocations(&self) -> ResourceAllocations {
        ResourceAllocations {
            textures: self.textures.iter().map(texture_storage).collect(),
            meshes: mesh_storage(&self.meshes),
            ..ResourceAllocations::default()
        }
    }

    /// The device features the new textures need.
    #[must_use]
    pub fn required_features(&self) -> wgpu::Features {
        texture_features(&self.textures)
    }

    /// The table index of each replaced texture, in batch order.
    pub(in crate::draw) fn texture_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.texture_indices.iter().copied()
    }

    /// The table index of each replaced mesh, in batch order.
    pub(in crate::draw) fn mesh_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.mesh_edits.iter().map(|edit| edit.index)
    }
}

/// Refuses a texture whose old contents something besides a material table holds.
fn admit_old_texture(scene: &RenderScene, index: usize) -> Result<(), DrawError> {
    let old = scene.resources().textures()[index].payload();
    if matches!(old, SceneTexture::SpecularCube(_)) {
        return Err(needs_rebuild(
            "texture",
            index,
            "the old texture is a specular cube",
        ));
    }
    require_plain_effects(scene, "texture", index)
}

/// The materials that sample a replaced texture, or the first one that uses it through state
/// shared by the whole scene.
fn rebound_materials(
    scene: &RenderScene,
    replacements: &SceneReplacements,
) -> Result<Vec<(usize, SceneMaterial)>, DrawError> {
    if replacements.textures.is_empty() {
        return Ok(Vec::new());
    }
    let replaced: BTreeSet<_> = replacements
        .textures
        .iter()
        .map(|(handle, _)| *handle)
        .collect();
    let mut rebound = Vec::new();
    for (index, material) in scene.resources().materials().iter().enumerate() {
        if material_textures(material).any(|handle| replaced.contains(&handle)) {
            admit_material(index, material)?;
            rebound.push((index, *material));
        }
    }
    let copied = copied_materials(scene)?;
    match rebound.iter().find(|(index, _)| copied.contains(index)) {
        Some(&(index, _)) => Err(needs_rebuild(
            "material",
            index,
            "terrain palettes and decals hold their own copies of texture contents",
        )),
        None => Ok(rebound),
    }
}

/// The materials terrain palettes and decals copy texture contents for.
fn copied_materials(scene: &RenderScene) -> Result<BTreeSet<usize>, DrawError> {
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
        .map(|material| usize::try_from(material).expect("u32 table index fits usize"))
        .collect())
}

/// Every texture a material names, among its plain maps or through shared state.
fn material_textures(material: &SceneMaterial) -> impl Iterator<Item = TextureHandle> {
    let atlas = material.impostor();
    let field = material
        .features()
        .and_then(|features| features.wind)
        .and_then(SceneWind::field)
        .map(ScenePlanarWindField::texture);
    let fade = match material.fade_coverage() {
        SceneFadeCoverage::Hashed => None,
        SceneFadeCoverage::Threshold { texture, .. } => Some(texture),
    };
    [
        Some(material.albedo()),
        material.normal(),
        material.roughness_metallic(),
        material.ambient_occlusion(),
        material.self_illumination(),
        atlas.and_then(|atlas| atlas.relief().map(|relief| relief.0)),
        atlas.and_then(SceneImpostor::borders),
        field,
        fade,
    ]
    .into_iter()
    .flatten()
}

impl SceneGpu {
    /// Uploads the new contents of every texture and mesh of `replacements` and rebinds the
    /// materials that sample a replaced texture. Handles and placements stay as they are.
    ///
    /// The tables that depend on the whole scene are brought up to date once, however many
    /// entries there are. Nothing changes when this fails.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError`] for a handle outside the resident tables, an unknown level material,
    /// a change to a mesh's skinning mode, an unknown skeleton or joint, a skin that a live
    /// placement cannot drive, storage that does not fit the device, or a failed upload.
    pub fn replace_resources_prepared(
        &mut self,
        device: &Device,
        authority: &SubmissionAuthority,
        pipelines: &ScenePipelines,
        replacements: &PreparedReplacements,
    ) -> Result<(), DrawError> {
        if replacements.is_empty() {
            return Ok(());
        }
        self.admit_replacements(replacements)?;
        let storage = replacements.allocations().merged();
        self.admit_resource_edit(device, &storage)?;
        let (textures, views) = upload_textures(device, authority, &replacements.textures)?;
        let tables = self.rebound_tables(device, replacements, views);
        let meshes = self.arena.upload(
            device,
            authority.census(),
            &replacements.meshes,
            |entry, level| {
                self.objects
                    .declared_unpack_slot(replacements.mesh_edits[entry].index, level)
                    .map(|(offset, _)| offset)
            },
        )?;
        let imports = self.refreshed_imports(replacements, &textures)?;
        self.decals
            .replace_textures(&replacements.texture_sources)?;
        self.install_textures(replacements, textures);
        if let Some(imports) = imports {
            self.objects.install_declared_import_refresh(imports);
        }
        if !tables.is_empty() {
            self.objects.replace(tables);
            self.objects.warm(pipelines.object_context());
        }
        self.install_meshes(replacements, meshes);
        // Alpha-tested casters cut their shadow from the replaced texels.
        self.casters.global();
        Ok(())
    }

    /// Makes every refusal that needs no device.
    fn admit_replacements(&self, replacements: &PreparedReplacements) -> Result<(), DrawError> {
        let resident = self.retained.textures.len();
        if let Some(index) = replacements
            .texture_indices()
            .find(|index| *index >= resident)
        {
            return Err(needs_rebuild("texture", index, "it is not resident"));
        }
        for (edit, mesh) in replacements.mesh_edits.iter().zip(&replacements.meshes) {
            self.admit_mesh(edit)?;
            self.validate_mesh_replacement_groups(edit.index, mesh)?;
        }
        self.admit_placements(&replacements.mesh_edits)
    }

    /// Checks one replacement mesh against the resident mesh, material and skeleton tables.
    fn admit_mesh(&self, edit: &MeshEdit) -> Result<(), DrawError> {
        let mesh = edit.index;
        if mesh >= self.meshes.len() {
            return Err(needs_rebuild("mesh", mesh, "it is not resident"));
        }
        if self.instances.skin.is_skinned(mesh) == edit.skeletons.is_empty() {
            // Placements batch by mesh, and a skinned mesh's batches carry a skin stream.
            return Err(needs_rebuild(
                "mesh",
                mesh,
                "its skinning changed, and placements keep skin streams per mesh",
            ));
        }
        let limit = self.resource_base().materials as u64;
        for slot in edit.selection.material_slots.iter().flatten().flatten() {
            slot.validate_material(limit)
                .map_err(|source| DrawError::MeshMaterialReference { mesh, source })?;
        }
        self.instances
            .skin
            .admit(&edit.needs)
            .map_err(|source| DrawError::SkinReference { mesh, source })?;
        self.admit_unpacks(edit)
    }

    /// Refuses a declared level whose unpack value is not the one resident for its slot, because
    /// a replacement writes no slot.
    fn admit_unpacks(&self, edit: &MeshEdit) -> Result<(), DrawError> {
        for (level, unpack) in edit.unpacks.iter().enumerate() {
            let Some(unpack) = unpack else { continue };
            let reason = match self.objects.declared_unpack_slot(edit.index, level) {
                None => "its declared levels need an unpack slot the upload did not make",
                Some((_, resident)) if resident.map(f32::to_bits) != unpack.map(f32::to_bits) => {
                    "its declared unpack value differs from the one written at upload"
                }
                Some(_) => continue,
            };
            return Err(needs_rebuild("mesh", edit.index, reason));
        }
        Ok(())
    }

    /// Checks that every live placement of a replaced mesh can draw the new one.
    fn admit_placements(&self, edits: &[MeshEdit]) -> Result<(), DrawError> {
        let edits: BTreeMap<_, _> = edits.iter().map(|edit| (edit.index, edit)).collect();
        for (key, batch) in &self.instances.batches {
            let Some(edit) = edits.get(&key.1) else {
                continue;
            };
            for (_, object, _) in batch.placements() {
                descriptors::validate_relief(object, || {
                    edit.selection
                        .has_relief(&self.instances.pipelines, object.material().raw() as usize)
                })?;
                if !edit.skeletons.is_empty() {
                    self.instances
                        .skin
                        .check_pose(&edit.skeletons, &object)
                        .map_err(|error| DrawError::SkinReference {
                            mesh: edit.index,
                            source: error.into(),
                        })?;
                }
            }
        }
        Ok(())
    }

    /// The imports of every material that samples a replaced texture, over all the new `views`.
    fn rebound_tables(
        &self,
        device: &Device,
        replacements: &PreparedReplacements,
        views: Vec<TextureView>,
    ) -> Vec<(usize, ImportTable)> {
        let fresh: BTreeMap<_, _> = replacements.texture_indices().zip(views).collect();
        let resident = &self.retained.textures;
        let lookup = |handle: TextureHandle| -> TextureView {
            let index = table_index(handle);
            fresh.get(&index).map_or_else(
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
        let mut samplers = crate::sampling::MaterialSamplers::default();
        replacements
            .materials
            .iter()
            .map(|(index, material)| {
                let sampler = samplers.get(device, material);
                let uniform = &self.retained.material_uniforms[*index];
                (
                    *index,
                    material_imports(&inputs, material, uniform, sampler),
                )
            })
            .collect()
    }

    /// The imports of the game material programs, resolved against the resident textures as they
    /// will be once `uploaded` is installed. `None` when no program can import a replaced texture.
    fn refreshed_imports(
        &self,
        replacements: &PreparedReplacements,
        uploaded: &[Tracked<Texture>],
    ) -> Result<Option<PreparedImportRefresh>, DrawError> {
        if uploaded.is_empty() || !self.objects.has_declared_materials() {
            return Ok(None);
        }
        let mut resident = resident_texture_resources(&self.retained.textures);
        for (index, texture) in replacements.texture_indices().zip(uploaded) {
            resident[index] = texture.resource();
        }
        Ok(Some(
            self.objects.prepare_declared_import_refresh(&resident)?,
        ))
    }

    fn install_textures(
        &mut self,
        replacements: &PreparedReplacements,
        uploaded: Vec<Tracked<Texture>>,
    ) {
        if uploaded.is_empty() {
            return;
        }
        let serial = self.retired.authority().submitted_serial();
        let sources = replacements.texture_indices().zip(&replacements.textures);
        for ((index, source), texture) in sources.zip(uploaded) {
            self.resource_counters
                .replace_texture(index, source.as_prepared().payload_bytes());
            let old = std::mem::replace(&mut self.retained.textures[index], texture);
            self.retired.retire_texture(serial, old);
        }
        self.retained.lent_textures.get_mut().take();
    }

    fn install_meshes(&mut self, replacements: &PreparedReplacements, uploaded: Vec<GpuMesh>) {
        if uploaded.is_empty() {
            return;
        }
        let serial = self.retired.authority().submitted_serial();
        let sources = replacements.mesh_edits.iter().zip(&replacements.meshes);
        for ((edit, source), mesh) in sources.zip(uploaded) {
            let index = edit.index;
            self.resource_counters
                .replace_mesh(index, mesh_payload_bytes(source));
            let old = std::mem::replace(&mut self.meshes[index], mesh);
            self.retired.retire_mesh(serial, old);
            self.mesh_selection[index] = edit.selection.clone();
            self.instances
                .skin
                .replace_mesh(index, edit.skeletons.clone());
            self.instances.forget_mesh_bounds(index);
        }
        self.retained.lent_meshes.get_mut().take();
        self.refresh_blend_summary();
    }
}
