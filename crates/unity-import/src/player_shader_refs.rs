//! Shaders that script fields and the resource container reference, as plan assets, and the
//! shaders and materials a scene references (see [`crate::player_materials`]).
//!
//! A shader plans as its declared name, render queue, the count of sub-shaders, the names of
//! the passes and the tags of the first sub-shader, the name of its fallback shader, and the
//! serialized file and path id of the shader object. Its
//! programs are not planned: a host that draws with them reads them from that object. A shader
//! that does not decode, or
//! declares a queue the engine cannot read, plans as an error entry and a reference to it
//! binds `null`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use worldrunner_unity_serialized::{
    ClassId,
    object::PPtr,
    script_data::ScriptLayouts,
    shader::{Pass, Shader},
};

use crate::{
    plan::PlanAsset,
    player_animators::{check_class, decode_animation, plan_decoded},
    player_compute::{decode_compute_shader, unplanned_reference as unplanned_compute_reference},
    player_files::PlayerFiles,
    player_materials::{
        MaterialReferenceRole, declared_colors, declared_hdr_colors, decode_material,
        plan_material, unplanned_reference as unplanned_material_reference,
    },
    player_plan::PlanSource,
    player_render_textures::{
        decode_render_texture, render_texture_asset,
        unplanned_reference as unplanned_render_texture_reference,
    },
    player_resources::ObjectKey,
    player_values::not_held,
};

/// What the plan holds of a shader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShaderDecl {
    pub(crate) name: String,
    pub(crate) render_queue: i32,
    pub(crate) pass_count: usize,
    /// The names of the first sub-shader's passes in order, the empty string for a pass with
    /// none; as many as `pass_count`.
    pub(crate) pass_names: Vec<String>,
    pub(crate) keyword_names: Vec<String>,
    pub(crate) subshader_count: usize,
    /// The first sub-shader's tags in declared order, empty for a shader with no sub-shader.
    pub(crate) tags: Vec<(String, String)>,
    /// The name of the shader a platform without a usable sub-shader falls back to, empty for
    /// none.
    pub(crate) fallback: String,
    /// The serialized file the shader object lives in, relative to the player's data directory
    /// with `/` separators, and the object's path id there.
    pub(crate) file: String,
    pub(crate) path_id: i64,
    /// The properties the shader declares as colors, which a material saves with its vectors.
    pub(crate) colors: BTreeSet<String>,
    /// The color properties declared with HDR, which bypass linear conversion.
    pub(crate) hdr_colors: BTreeSet<String>,
}

impl ShaderDecl {
    pub(crate) fn into_asset(self) -> PlanAsset {
        PlanAsset::Shader {
            name: self.name,
            render_queue: self.render_queue,
            pass_count: self.pass_count,
            pass_names: self.pass_names,
            keyword_names: self.keyword_names,
            subshader_count: self.subshader_count,
            tags: self.tags,
            fallback: self.fallback,
            file: self.file,
            path_id: self.path_id,
            hdr_colors: self.hdr_colors.into_iter().collect(),
        }
    }
}

/// The queue of a shader that names none.
const GEOMETRY_QUEUE: i32 = 2000;

/// The queue a name stands for: one of the named queues with an optional offset, such as
/// `Transparent-50`, or a plain number.
fn queue_value(text: &str) -> Result<i32, String> {
    const NAMED: [(&str, i32); 5] = [
        ("background", 1000),
        ("geometry", GEOMETRY_QUEUE),
        ("alphatest", 2450),
        ("transparent", 3000),
        ("overlay", 4000),
    ];
    let text = text.trim();
    if let Ok(number) = text.parse::<i32>() {
        return Ok(number);
    }
    let split = text.find(['+', '-']).unwrap_or(text.len());
    let (name, offset) = text.split_at(split);
    let unknown =
        || format!("the shader declares the queue '{text}', which the engine cannot read");
    let &(_, base) = NAMED
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(unknown)?;
    let offset = if offset.is_empty() {
        0
    } else {
        offset
            .trim_start_matches('+')
            .parse::<i32>()
            .map_err(|_| unknown())?
    };
    base.checked_add(offset).ok_or_else(unknown)
}

/// The queue the first sub-shader's `Queue` tag names, `Geometry` without one.
fn render_queue(tags: &[(String, String)]) -> Result<i32, String> {
    tags.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("queue"))
        .map_or(Ok(GEOMETRY_QUEUE), |(_, value)| queue_value(value))
}

/// The render queue of a decoded shader: its first sub-shader's `Queue` tag, `Geometry` when it
/// has none or the shader has no sub-shader.
///
/// # Errors
/// Fails with the cause when the tag names a queue the engine cannot read.
pub fn shader_render_queue(shader: &Shader) -> Result<i32, String> {
    shader
        .parsed
        .sub_shaders
        .first()
        .map_or(Ok(GEOMETRY_QUEUE), |sub| render_queue(&sub.tags))
}

/// Decodes the shader object `key` into what the plan holds, or says why it does not.
pub(crate) fn decode_shader(
    files: &mut PlayerFiles,
    key: &ObjectKey,
) -> Result<ShaderDecl, String> {
    let (file, path_id) = key;
    let shader: Shader = files
        .open_path(file)
        .and_then(|open| open.decode(*path_id))
        .map_err(|error| error.to_string())?;
    let queue = shader_render_queue(&shader)?;
    let colors = declared_colors(&shader);
    let hdr_colors = declared_hdr_colors(&shader);
    let name = if shader.parsed.name.is_empty() {
        shader.name
    } else {
        shader.parsed.name
    };
    if name.is_empty() {
        return Err(format!(
            "shader object {path_id} of {} declares no name",
            file.display()
        ));
    }
    let first = shader.parsed.sub_shaders.first();
    let pass_names: Vec<String> =
        first.map_or_else(Vec::new, |sub| sub.passes.iter().map(pass_name).collect());
    let tags = first.map_or_else(Vec::new, |sub| sub.tags.clone());
    Ok(ShaderDecl {
        name,
        render_queue: queue,
        pass_count: pass_names.len(),
        pass_names,
        keyword_names: shader.parsed.keyword_names,
        subshader_count: shader.parsed.sub_shaders.len(),
        tags,
        fallback: shader.parsed.fallback,
        file: file_name(&files.data_dir, file),
        path_id: *path_id,
        colors,
        hdr_colors,
    })
}

/// The name a pass declares. A built player keeps it in the pass's render state and leaves the
/// pass's own name field empty; the own field is read only when the state names nothing.
fn pass_name(pass: &Pass) -> String {
    if pass.state.name.is_empty() {
        pass.name.clone()
    } else {
        pass.state.name.clone()
    }
}

/// A serialized file's name as the plan states it: relative to the data directory when it is
/// inside it, with `/` separators.
pub(crate) fn file_name(data_dir: &Path, file: &Path) -> String {
    let relative = file.strip_prefix(data_dir).unwrap_or(file);
    relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Why a reference to a shader that did not plan is left out.
pub(crate) fn unplanned_reference(pptr: PPtr, cause: &str) -> String {
    format!(
        "references shader object {} of file {}, which did not plan: {cause}",
        pptr.path_id, pptr.file_id
    )
}

/// The class of the object a reference names, when the file holds it.
pub(crate) fn class_of(files: &mut PlayerFiles, key: &ObjectKey) -> Option<ClassId> {
    files
        .open_path(&key.0)
        .ok()?
        .file
        .object(key.1)
        .map(|object| object.class_id)
}

/// The source of a scene: the player's files, and the shaders and materials its script fields
/// and renderers reference, which become the scene plan's assets in the order they are first
/// referenced. A material's shader is planned before it.
pub(crate) struct SceneSource {
    files: PlayerFiles,
    /// The player's script layouts, which decide whether a referenced script asset can be planned.
    pub(crate) layouts: ScriptLayouts,
    pub(crate) assets: Vec<PlanAsset>,
    pub(crate) planned: Vec<(ObjectKey, usize)>,
    /// What the planned materials could not hold.
    pub(crate) differences: Vec<String>,
    /// The vector properties of each shader a material of the scene names, by shader.
    colors: BTreeMap<ObjectKey, BTreeSet<String>>,
    /// Animation assets currently being planned, in the order planning started. A reference
    /// back to one of them is a cyclic reference, reported instead of planned again.
    planning: Vec<ObjectKey>,
}

impl SceneSource {
    pub(crate) fn new(files: PlayerFiles, layouts: &ScriptLayouts) -> Self {
        Self {
            files,
            layouts: layouts.clone(),
            assets: Vec::new(),
            planned: Vec::new(),
            differences: Vec::new(),
            colors: BTreeMap::new(),
            planning: Vec::new(),
        }
    }

    /// The properties the shader `pptr` of a material in `owner` declares as colors; none for no
    /// shader or one that does not decode, whose material plans every property as a vector.
    fn declared_colors(&mut self, owner: &Path, pptr: PPtr) -> BTreeSet<String> {
        let Ok(file) = self.files.referenced_file(owner, pptr) else {
            return BTreeSet::new();
        };
        let key = (file, pptr.path_id);
        if !self.colors.contains_key(&key) {
            let declared = decode_shader(&mut self.files, &key)
                .map_or_else(|_| BTreeSet::new(), |decl| decl.colors);
            self.colors.insert(key.clone(), declared);
        }
        self.colors[&key].clone()
    }

    pub(crate) fn files_mut(&mut self) -> &mut PlayerFiles {
        &mut self.files
    }

    /// Adds the asset planned for `key`, returning its index.
    pub(crate) fn push_asset(&mut self, key: ObjectKey, asset: PlanAsset) -> usize {
        self.assets.push(asset);
        self.planned.push((key, self.assets.len() - 1));
        self.assets.len() - 1
    }

    fn plan_asset(
        &mut self,
        key: &ObjectKey,
        class: ClassId,
        pptr: PPtr,
    ) -> Result<PlanAsset, String> {
        if class == ClassId::SHADER {
            let decl = decode_shader(&mut self.files, key)
                .map_err(|cause| unplanned_reference(pptr, &cause))?;
            return Ok(decl.into_asset());
        }
        if class == ClassId::COMPUTE_SHADER {
            let decl = decode_compute_shader(&mut self.files, key)
                .map_err(|cause| unplanned_compute_reference(pptr, &cause))?;
            return Ok(decl.into_asset());
        }
        if class == ClassId::RENDER_TEXTURE {
            let texture = decode_render_texture(&mut self.files, key)
                .map_err(|cause| unplanned_render_texture_reference(pptr, &cause))?;
            return Ok(PlanAsset::RenderTexture {
                texture: render_texture_asset(&self.files.data_dir, key, texture),
            });
        }
        let material = decode_material(&mut self.files, key)
            .map_err(|cause| unplanned_material_reference(pptr, &cause))?;
        let mut found = Vec::new();
        let mut planned = plan_material(
            &material,
            |reference, role| self.material_reference(&key.0, reference, role),
            &mut found,
        );
        planned.separate_colors(&self.declared_colors(&key.0, material.shader));
        self.differences.append(&mut found);
        Ok(PlanAsset::Material { material: planned })
    }

    /// The index of the animation asset `key` of `class`, planning its dependencies first so
    /// they precede it in `assets`, or why the scene does not hold it. A reference back to an
    /// asset already being planned is reported as a cyclic reference and binds null in the
    /// asset that names it, so a malformed controller graph still plans.
    fn animation_asset(
        &mut self,
        key: &ObjectKey,
        class: ClassId,
        pptr: PPtr,
    ) -> Result<usize, String> {
        if let Some((_, index)) = self.planned.iter().find(|(known, _)| known == key) {
            return Ok(*index);
        }
        if self.planning.contains(key) {
            return Err(format!(
                "references {class} object {} of file {}, which is already being planned",
                pptr.path_id, pptr.file_id
            ));
        }
        self.planning.push(key.clone());
        let result = self.plan_animation(key, class);
        self.planning.pop();
        result
    }

    fn plan_animation(&mut self, key: &ObjectKey, class: ClassId) -> Result<usize, String> {
        let decoded = decode_animation(&mut self.files, key, class)
            .map_err(|cause| format!("animation object {} did not plan: {cause}", key.1))?;
        let mut notes = Vec::new();
        let asset = plan_decoded(
            key,
            decoded,
            &mut |owner: &Path, pptr: PPtr, expected| {
                check_class(&mut self.files, owner, pptr, expected)?;
                self.asset(owner, pptr)
            },
            &mut notes,
        );
        self.differences.append(&mut notes);
        Ok(self.push_asset(key.clone(), asset))
    }

    /// The asset index for a reference of a material in `owner`: a cubemap it binds is planned with
    /// it, before the material, as the render settings' cubemaps are. The shader field holds only a
    /// shader, and a slot only a texture, so an object of another class is refused before it plans.
    fn material_reference(
        &mut self,
        owner: &Path,
        pptr: PPtr,
        role: MaterialReferenceRole,
    ) -> Result<usize, String> {
        let file = self
            .files
            .referenced_file(owner, pptr)
            .map_err(|_| not_held(pptr))?;
        let class = class_of(&mut self.files, &(file, pptr.path_id));
        match (role, class) {
            (MaterialReferenceRole::Texture, Some(ClassId::CUBEMAP)) => self
                .cubemap_asset(owner, pptr)?
                .ok_or_else(|| not_held(pptr)),
            (MaterialReferenceRole::Texture, Some(ClassId::TEXTURE_2D)) => {
                self.texture_asset(owner, pptr)
            }
            (MaterialReferenceRole::Shader, Some(ClassId::SHADER))
            | (MaterialReferenceRole::Texture, Some(ClassId::RENDER_TEXTURE)) => {
                self.asset(owner, pptr)
            }
            (_, None)
            | (
                MaterialReferenceRole::Texture,
                Some(ClassId::TEXTURE_2D_ARRAY | ClassId::TEXTURE_3D),
            ) => Err(not_held(pptr)),
            _ => Err(format!(
                "references object {} of file {}, which is not valid in this material field",
                pptr.path_id, pptr.file_id
            )),
        }
    }
}

impl PlanSource for SceneSource {
    fn files(&mut self) -> &mut PlayerFiles {
        &mut self.files
    }

    fn asset(&mut self, owner: &Path, pptr: PPtr) -> Result<usize, String> {
        let file = self
            .files
            .referenced_file(owner, pptr)
            .map_err(|_| not_held(pptr))?;
        let key = (file, pptr.path_id);
        if let Some(primitive) = crate::player_primitives::primitive_mesh(&key) {
            if let Some((_, index)) = self.planned.iter().find(|(known, _)| *known == key) {
                return Ok(*index);
            }
            let index = self.push_asset(
                key,
                PlanAsset::PrimitiveMesh {
                    shape: primitive.shape,
                },
            );
            return Ok(index);
        }
        let class = class_of(&mut self.files, &key);
        if class == Some(ClassId::SPRITE) {
            return self.sprite_asset(&key, pptr);
        }
        if class == Some(ClassId::MONO_BEHAVIOUR) {
            return self.script_asset(&key, pptr);
        }
        if class == Some(ClassId::FONT) {
            return self.font_asset(&key, pptr);
        }
        if class == Some(ClassId::TEXTURE_2D) {
            return self.texture_asset(owner, pptr);
        }
        if let Some(animation) = class.filter(|&class| {
            class == ClassId::ANIMATION_CLIP
                || class == ClassId::ANIMATOR_CONTROLLER
                || class == ClassId::ANIMATOR_OVERRIDE_CONTROLLER
        }) {
            return self.animation_asset(&key, animation, pptr);
        }
        if class == Some(ClassId::MESH) {
            return Err(format!(
                "references {} object {} of file {}, which scene plans do not hold",
                ClassId::MESH,
                pptr.path_id,
                pptr.file_id
            ));
        }
        let class = class
            .filter(|&class| {
                class == ClassId::SHADER
                    || class == ClassId::MATERIAL
                    || class == ClassId::COMPUTE_SHADER
                    || class == ClassId::RENDER_TEXTURE
            })
            .ok_or_else(|| not_held(pptr))?;
        if let Some((_, index)) = self.planned.iter().find(|(known, _)| *known == key) {
            return Ok(*index);
        }
        let asset = self.plan_asset(&key, class, pptr)?;
        Ok(self.push_asset(key, asset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_in_a_subdirectory_is_named_with_forward_slashes() {
        let name = file_name(
            Path::new("data"),
            &Path::new("data").join("Sub").join("a.assets"),
        );
        assert_eq!(name, "Sub/a.assets");
    }

    #[test]
    fn a_file_outside_the_data_directory_keeps_its_own_path() {
        let name = file_name(Path::new("data"), Path::new("other.assets"));
        assert_eq!(name, "other.assets");
    }
}
