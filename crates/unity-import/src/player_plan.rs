//! A built scene of a player as the managed loader builds it: the same [`ScenePlan`] a
//! project scene gives, from the player's serialized files and script layouts.
//!
//! A project plan fails on anything the engine cannot build. A player scene is planned in
//! full instead: an engine component without a plan entry becomes
//! [`PlanComponent::Unsupported`], and a script field that references something the plan
//! does not hold is planned as `null`, each listed in [`ScenePlan::differences`]. Running the
//! scene then shows which of them the game uses first.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde_json::{Value as Json, json};
use worldrunner_unity_serialized::graphics::{
    MeshFilter, MeshRenderer, Renderer, SkinnedMeshRenderer,
};
use worldrunner_unity_serialized::{
    ClassId,
    animator::Animator,
    camera::Camera,
    classes::{GameObject, MonoBehaviour, Transform},
    light::Light,
    managers::TagManager,
    object::PPtr,
    script_data::ScriptLayouts,
    sorting_group::SortingGroup,
    ui::{Canvas, CanvasRenderer},
};

mod skeletons;
mod sprites;

use skeletons::Skeletons;

use crate::{
    PlayerError,
    components::RectTransform,
    plan::{PlanComponent, PlanObject, PlanSortingLayer, ScenePlan},
    player_animators::plan_animator,
    player_environment::plan_environment,
    player_files::PlayerFiles,
    player_graphics::{plan_camera, plan_canvas, plan_canvas_group, plan_light},
    player_particles::{particle_materials, plan_particle_renderer, plan_particle_system},
    player_scripts::script_fields,
    player_shader_refs::SceneSource,
    player_sorting::plan_sorting_group,
    player_values::FieldWriter,
    renderers::{
        PlannedSkin, plan_material_slots, plan_mesh_filter, plan_mesh_renderer,
        plan_skinned_mesh_renderer,
    },
};

/// Unity's built-in tags by index; user tags start at [`FIRST_USER_TAG`].
const BUILTIN_TAGS: [(u16, &str); 7] = [
    (0, "Untagged"),
    (1, "Respawn"),
    (2, "Finish"),
    (3, "EditorOnly"),
    (5, "MainCamera"),
    (6, "Player"),
    (7, "GameController"),
];
const FIRST_USER_TAG: u16 = 20_000;

/// Plans scene file `scene` (such as `level0`) of the player in `data_dir`, decoding script
/// fields with `layouts`.
///
/// # Errors
/// Fails when a file cannot be read, an object of the hierarchy does not decode, or a script
/// component's fields do not decode with its layout.
pub fn plan_player_scene(
    data_dir: &Path,
    scene: &str,
    layouts: &ScriptLayouts,
) -> Result<ScenePlan, PlayerError> {
    plan_scene(data_dir, scene, layouts, None)
}

/// Plans a scene and accumulates its serialized read and decode spans in `io`.
pub fn plan_player_scene_with_io(
    data_dir: &Path,
    scene: &str,
    layouts: &ScriptLayouts,
    io: &crate::plan_io::PlanIo,
) -> Result<ScenePlan, PlayerError> {
    plan_scene(data_dir, scene, layouts, Some(io))
}

fn plan_scene(
    data_dir: &Path,
    scene: &str,
    layouts: &ScriptLayouts,
    io: Option<&crate::plan_io::PlanIo>,
) -> Result<ScenePlan, PlayerError> {
    let names = tag_manager_names(data_dir, io)?;
    let tags = names.tags;
    let mut source = SceneSource::new(PlayerFiles::with_io(data_dir, io), layouts);
    let path = data_dir.join(scene);
    let mut planner = PlayerPlanner::new(path.clone(), &tags, false);
    source.files_mut().open_path(&path)?;
    for root in source.files_mut().roots(&path)? {
        planner.add_object(&mut source, root, None)?;
    }
    let objects = planner.plan_objects(&mut source, layouts)?;
    let environment = plan_environment(&mut source, &planner, &path, &objects)?;
    planner.differences.append(&mut source.differences);
    Ok(ScenePlan {
        scene: scene.to_owned(),
        objects,
        assets: source.assets,
        sprites: Vec::new(),
        textures: Vec::new(),
        fonts: Vec::new(),
        axes: Vec::new(),
        layers: names.layers,
        sorting_layers: names.sorting_layers,
        rendering_layers: names.rendering_layers,
        environment,
        differences: planner.differences,
    })
}

/// Layers a plan names: Unity has 32, the first eight built in.
const LAYER_COUNT: usize = 32;

/// What the player's tag manager names.
pub(crate) struct ManagerNames {
    /// Tag names by tag index: Unity's built-in tags and the user tags.
    pub(crate) tags: BTreeMap<u16, String>,
    /// Layer names by layer index.
    pub(crate) layers: Vec<String>,
    /// Sorting layers in drawing order.
    pub(crate) sorting_layers: Vec<PlanSortingLayer>,
    /// Rendering layer names by mask bit index.
    pub(crate) rendering_layers: Vec<String>,
}

/// The names of the player's tag manager, from one decode of `globalgamemanagers`; without that
/// file, or a tag manager in it, the layers and sorting layers are empty.
pub(crate) fn tag_manager_names(
    data_dir: &Path,
    io: Option<&crate::plan_io::PlanIo>,
) -> Result<ManagerNames, PlayerError> {
    let mut names = ManagerNames {
        tags: BUILTIN_TAGS
            .iter()
            .map(|&(index, name)| (index, name.to_owned()))
            .collect(),
        layers: Vec::new(),
        sorting_layers: Vec::new(),
        rendering_layers: Vec::new(),
    };
    let path = data_dir.join("globalgamemanagers");
    if !path.exists() {
        return Ok(names);
    }
    let mut managers = crate::player_objects::OpenFile::open_with_io(&path, io.cloned())?;
    let tag_manager = managers
        .file
        .objects()
        .iter()
        .find(|object| object.class_id == ClassId::TAG_MANAGER)
        .map(|object| object.path_id);
    let Some(path_id) = tag_manager else {
        return Ok(names);
    };
    let manager: TagManager = managers.decode(path_id)?;
    for (offset, tag) in (FIRST_USER_TAG..).zip(manager.tags) {
        names.tags.insert(offset, tag);
    }
    names.layers = manager.layers;
    names.layers.resize(LAYER_COUNT, String::new());
    names.sorting_layers = manager
        .sorting_layers
        .into_iter()
        .map(|layer| PlanSortingLayer {
            name: layer.name,
            // Ids are stored as unsigned words; the engine reads them as signed.
            id: i32::from_le_bytes(layer.unique_id.to_le_bytes()),
        })
        .collect();
    names.rendering_layers = manager.rendering_layers;
    Ok(names)
}

/// A scene object found while walking the hierarchy.
struct Found {
    game_object: GameObject,
    transform: Transform,
    transform_id: i64,
    parent: Option<usize>,
}

/// What a same-file reference to an object of the scene resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Object(usize),
    Transform(usize),
    Component(usize, usize),
    /// A component of this class the engine does not build: an engine class without a plan
    /// entry, or a `MonoBehaviour` whose script the build stripped.
    Unbuilt(ClassId),
}

/// Where a planner reads serialized files from, and how it refers to objects its own set of
/// objects does not hold.
pub(crate) trait PlanSource {
    fn files(&mut self) -> &mut PlayerFiles;

    /// The index of the asset a reference from `owner` to an object outside the planned
    /// hierarchy names, or why there is none.
    fn asset(&mut self, owner: &Path, pptr: PPtr) -> Result<usize, String>;

    /// The plan reference for a reference from `owner` to an object outside the planned
    /// hierarchy, or why there is none.
    fn outside(&mut self, owner: &Path, pptr: PPtr) -> Result<Json, String> {
        self.asset(owner, pptr)
            .map(|index| json!({ "$asset": index }))
    }
}

/// Plans the object hierarchies that start at the transforms it is given, in one player file.
pub(crate) struct PlayerPlanner<'t> {
    path: PathBuf,
    tags: &'t BTreeMap<u16, String>,
    /// Whether every object is a prefab template.
    template: bool,
    objects: Vec<Found>,
    /// The plan entry each planned object's path ID resolves to.
    index: BTreeMap<i64, Target>,
    /// The bones added for skinned renderers that name none.
    skeletons: Skeletons,
    pub(crate) differences: Vec<String>,
}

impl<'t> PlayerPlanner<'t> {
    pub(crate) fn new(path: PathBuf, tags: &'t BTreeMap<u16, String>, template: bool) -> Self {
        Self {
            path,
            tags,
            template,
            objects: Vec::new(),
            index: BTreeMap::new(),
            skeletons: Skeletons::default(),
            differences: Vec::new(),
        }
    }

    /// Plans every object added so far, in the order they were added, then the bones planned for
    /// skinned renderers that name none.
    pub(crate) fn plan_objects(
        &mut self,
        src: &mut impl PlanSource,
        layouts: &ScriptLayouts,
    ) -> Result<Vec<PlanObject>, PlayerError> {
        let mut planned = (0..self.objects.len())
            .map(|i| self.plan_object(src, i, layouts))
            .collect::<Result<Vec<_>, _>>()?;
        planned.append(&mut self.skeletons.objects);
        Ok(planned)
    }

    /// Adds an object and its children, depth first, parents before children.
    pub(crate) fn add_object(
        &mut self,
        src: &mut impl PlanSource,
        transform_id: i64,
        parent: Option<usize>,
    ) -> Result<(), PlayerError> {
        let transform = src.files().transform(&self.path, transform_id)?;
        let game_object: GameObject = src
            .files()
            .local(&self.path, transform.game_object)?
            .decode(transform.game_object.path_id)?;
        let at = self.objects.len();
        self.index
            .insert(transform.game_object.path_id, Target::Object(at));
        self.index.insert(transform_id, Target::Transform(at));
        let mut planned = 0;
        for component in &game_object.components {
            if component.path_id != transform_id {
                let target = match self.unbuilt_class(src, *component)? {
                    Some(class) => Target::Unbuilt(class),
                    None => Target::Component(at, planned),
                };
                self.index.insert(component.path_id, target);
                planned += 1;
            }
        }
        let children: Vec<i64> = transform.children.iter().map(|c| c.path_id).collect();
        self.objects.push(Found {
            game_object,
            transform,
            transform_id,
            parent,
        });
        for child in children {
            self.add_object(src, child, Some(at))?;
        }
        Ok(())
    }

    /// The class of a component the engine does not build, or `None` for a script component
    /// with a script.
    fn unbuilt_class(
        &mut self,
        src: &mut impl PlanSource,
        component: PPtr,
    ) -> Result<Option<ClassId>, PlayerError> {
        let path = self.path.clone();
        let file = src.files().local(&path, component)?;
        let class = file
            .file
            .object(component.path_id)
            .map(|object| object.class_id)
            .ok_or_else(|| PlayerError::MissingObject {
                path: path.clone(),
                path_id: component.path_id,
            })?;
        if [
            ClassId::CAMERA,
            ClassId::LIGHT,
            ClassId::CANVAS,
            ClassId::CANVAS_GROUP,
            ClassId::CANVAS_RENDERER,
            ClassId::SORTING_GROUP,
            ClassId::MESH_FILTER,
            ClassId::MESH_RENDERER,
            ClassId::SKINNED_MESH_RENDERER,
            ClassId::PARTICLE_SYSTEM,
            ClassId::PARTICLE_SYSTEM_RENDERER,
            ClassId::ANIMATOR,
            ClassId::SPRITE_RENDERER,
        ]
        .contains(&class)
        {
            return Ok(None);
        }
        if class != ClassId::MONO_BEHAVIOUR {
            return Ok(Some(class));
        }
        let behaviour: MonoBehaviour = file.decode(component.path_id)?;
        Ok(behaviour.script.is_null().then_some(class))
    }

    fn plan_object(
        &mut self,
        src: &mut impl PlanSource,
        i: usize,
        layouts: &ScriptLayouts,
    ) -> Result<PlanObject, PlayerError> {
        let found = &self.objects[i];
        let game_object = found.game_object.clone();
        let transform = found.transform.clone();
        let transform_id = found.transform_id;
        let parent = found.parent;
        let tag = self.tags.get(&game_object.tag).cloned().unwrap_or_else(|| {
            self.differences.push(format!(
                "{}: tag {} is not defined",
                game_object.name, game_object.tag
            ));
            "Untagged".to_owned()
        });
        let mut components = Vec::new();
        for component in &game_object.components {
            if component.path_id != transform_id {
                components.push(self.component(src, &game_object.name, *component, layouts)?);
            }
        }
        Ok(PlanObject {
            name: game_object.name,
            tag,
            layer: game_object.layer.into(),
            active: game_object.active,
            parent,
            template: self.template,
            position: transform.local_position.map(f64::from),
            rotation: transform.local_rotation.map(f64::from),
            scale: transform.local_scale.map(f64::from),
            rect: transform.rect.map(|rect| RectTransform {
                anchor_min: rect.anchor_min.map(f64::from),
                anchor_max: rect.anchor_max.map(f64::from),
                anchored_position: rect.anchored_position.map(f64::from),
                size_delta: rect.size_delta.map(f64::from),
                pivot: rect.pivot.map(f64::from),
            }),
            components,
        })
    }

    /// A supported engine class as its plan component, or an unsupported component slot.
    fn engine_component(
        &mut self,
        src: &mut impl PlanSource,
        owner: &str,
        class: ClassId,
        component: PPtr,
    ) -> Result<PlanComponent, PlayerError> {
        let path = self.path.clone();
        let invalid = |reason: String| PlayerError::InvalidHierarchy {
            path: path.clone(),
            reason,
        };
        if class == ClassId::CAMERA {
            let camera: Camera = src
                .files()
                .local(&path, component)?
                .decode(component.path_id)?;
            let path = &self.path;
            return plan_camera(
                owner,
                &camera,
                |pptr| src.asset(path, pptr),
                &mut self.differences,
            )
            .map_err(invalid);
        }
        if class == ClassId::LIGHT {
            let light: Light = src
                .files()
                .local(&path, component)?
                .decode(component.path_id)?;
            return plan_light(owner, &light, &mut self.differences).map_err(invalid);
        }
        if class == ClassId::SORTING_GROUP {
            let group = src
                .files()
                .local(&path, component)?
                .decode::<SortingGroup>(component.path_id);
            return plan_sorting_group(owner, group, &mut self.differences);
        }
        if let Some(planned) = self.ui_component(src, owner, class, component)? {
            return Ok(planned);
        }
        if class == ClassId::ANIMATOR {
            let animator: Animator = src
                .files()
                .local(&path, component)?
                .decode(component.path_id)?;
            let path = &self.path;
            return Ok(plan_animator(
                owner,
                &animator,
                |pptr| src.asset(path, pptr),
                &mut self.differences,
            ));
        }
        if class == ClassId::SPRITE_RENDERER {
            return Ok(sprites::plan_sprite_renderer(
                src,
                &path,
                owner,
                component,
                &mut self.differences,
            ));
        }
        self.mesh_component(src, owner, class, component)
    }

    /// A canvas, canvas group or canvas renderer as its plan component, or `None` for any other
    /// class.
    fn ui_component(
        &mut self,
        src: &mut impl PlanSource,
        owner: &str,
        class: ClassId,
        component: PPtr,
    ) -> Result<Option<PlanComponent>, PlayerError> {
        let path = self.path.clone();
        let id = component.path_id;
        Ok(Some(match class {
            ClassId::CANVAS_GROUP => {
                plan_canvas_group(&src.files().local(&path, component)?.decode(id)?)
            }
            ClassId::CANVAS_RENDERER => {
                let renderer: CanvasRenderer = src.files().local(&path, component)?.decode(id)?;
                PlanComponent::CanvasRenderer {
                    cull_transparent_mesh: renderer.cull_transparent_mesh,
                }
            }
            ClassId::CANVAS => {
                let canvas: Canvas = src.files().local(&path, component)?.decode(id)?;
                let camera = self.canvas_camera(owner, canvas.camera);
                plan_canvas(owner, &canvas, camera).map_err(|reason| {
                    PlayerError::InvalidHierarchy {
                        path: path.clone(),
                        reason,
                    }
                })?
            }
            _ => return Ok(None),
        }))
    }

    /// The planned component a canvas renders through. A camera the plan does not hold is
    /// listed in the differences, and the canvas then draws as an overlay.
    fn canvas_camera(&mut self, owner: &str, camera: PPtr) -> Option<[usize; 2]> {
        if camera.is_null() {
            return None;
        }
        let planned = self.planned_component(camera);
        if planned.is_none() {
            self.differences.push(format!(
                "{owner}: the canvas renders through a camera the plan does not hold"
            ));
        }
        planned
    }

    /// The `[object, component]` of the planned component a same-file reference names, or
    /// `None` for any other reference.
    pub(crate) fn planned_component(&self, pptr: PPtr) -> Option<[usize; 2]> {
        let planned = (pptr.file_id == 0)
            .then(|| self.index.get(&pptr.path_id))
            .flatten();
        match planned {
            Some(&Target::Component(object, component)) => Some([object, component]),
            _ => None,
        }
    }

    /// The object index of a same-file transform reference.
    fn planned_transform(&self, pptr: PPtr) -> Option<usize> {
        match (pptr.file_id == 0)
            .then(|| self.index.get(&pptr.path_id))
            .flatten()
        {
            Some(Target::Transform(object)) => Some(*object),
            _ => None,
        }
    }

    /// A mesh filter or a renderer of meshes as its plan component, and any other engine class
    /// as unsupported.
    fn mesh_component(
        &mut self,
        src: &mut impl PlanSource,
        owner: &str,
        class: ClassId,
        component: PPtr,
    ) -> Result<PlanComponent, PlayerError> {
        let id = component.path_id;
        Ok(match class {
            ClassId::MESH_FILTER => {
                let filter: MeshFilter = src.files().local(&self.path, component)?.decode(id)?;
                let path = &self.path;
                plan_mesh_filter(
                    owner,
                    &filter,
                    |pptr| src.asset(path, pptr),
                    &mut self.differences,
                )
            }
            ClassId::MESH_RENDERER => {
                let renderer: MeshRenderer =
                    src.files().local(&self.path, component)?.decode(id)?;
                let slots = self.material_slots(src, owner, "MeshRenderer", &renderer.renderer);
                plan_mesh_renderer(owner, &renderer, slots, &mut self.differences)
            }
            ClassId::PARTICLE_SYSTEM => {
                let system: worldrunner_unity_serialized::particles::ParticleSystem =
                    src.files().local(&self.path, component)?.decode(id)?;
                let custom = self.planned_transform(system.custom_space_reference);
                Ok(plan_particle_system(
                    owner,
                    &system,
                    custom,
                    &mut self.differences,
                ))?
            }
            ClassId::PARTICLE_SYSTEM_RENDERER => {
                let renderer: worldrunner_unity_serialized::particles::ParticleSystemRenderer =
                    src.files().local(&self.path, component)?.decode(id)?;
                let slots = particle_materials(
                    owner,
                    &renderer.renderer,
                    |pptr| src.asset(&self.path, pptr),
                    &mut self.differences,
                );
                Ok(plan_particle_renderer(
                    owner,
                    &renderer,
                    slots,
                    |pptr| src.asset(&self.path, pptr),
                    &mut self.differences,
                ))?
            }
            ClassId::SKINNED_MESH_RENDERER => {
                let skinned: SkinnedMeshRenderer =
                    src.files().local(&self.path, component)?.decode(id)?;
                let slots =
                    self.material_slots(src, owner, "SkinnedMeshRenderer", &skinned.renderer);
                let object = self.planned_component(component).map(|[object, _]| object);
                let skin = self.planned_skin(src, owner, &skinned, object)?;
                plan_skinned_mesh_renderer(owner, &skinned, skin, slots, &mut self.differences)
            }
            other => PlanComponent::Unsupported {
                class: other.to_string(),
            },
        })
    }

    /// The mesh, bones and root bone of the skinned renderer on object `object` in the plan. A
    /// mesh the plan cannot hold and a bone outside the planned hierarchy are `None` and listed.
    /// A renderer that names no bones takes its mesh's bones from the avatar of its animator.
    ///
    /// # Errors
    /// Fails when a file cannot be read or an animator does not decode.
    fn planned_skin(
        &mut self,
        src: &mut impl PlanSource,
        owner: &str,
        skinned: &SkinnedMeshRenderer,
        object: Option<usize>,
    ) -> Result<PlannedSkin, PlayerError> {
        let mesh = (!skinned.mesh.is_null())
            .then(|| src.asset(&self.path, skinned.mesh))
            .and_then(|found| {
                found
                    .map_err(|cause| {
                        let place = format!("{owner}: SkinnedMeshRenderer mesh {cause}");
                        self.differences.push(place);
                    })
                    .ok()
            });
        let mut bones: Vec<_> = skinned
            .bones
            .iter()
            .enumerate()
            .map(|(slot, bone)| self.bone(owner, &format!("bone {slot}"), *bone))
            .collect();
        let mut root_bone = self.bone(owner, "root bone", skinned.root_bone);
        if bones.is_empty()
            && let Some(object) = object
            && let Some(found) = self.skeleton_bones(src, owner, skinned.mesh, object)?
        {
            bones = found.bones;
            root_bone = root_bone.or(found.root_bone);
        }
        Ok(PlannedSkin {
            mesh,
            bones,
            root_bone,
        })
    }

    /// The object index of the planned transform a bone reference names; `None` for an empty
    /// reference, and for one to anything else, which is listed.
    fn bone(&mut self, owner: &str, what: &str, bone: PPtr) -> Option<usize> {
        if bone.is_null() {
            return None;
        }
        let planned = (bone.file_id == 0)
            .then(|| self.index.get(&bone.path_id))
            .flatten();
        if let Some(&Target::Transform(object)) = planned {
            return Some(object);
        }
        self.differences.push(format!(
            "{owner}: SkinnedMeshRenderer {what} references an object outside the planned hierarchy"
        ));
        None
    }

    /// The asset index of each material slot of a renderer; a slot that holds no material, or
    /// one the plan cannot hold (listed in the differences), is `None`.
    fn material_slots(
        &mut self,
        src: &mut impl PlanSource,
        owner: &str,
        class: &str,
        renderer: &Renderer,
    ) -> Vec<Option<usize>> {
        plan_material_slots(
            owner,
            class,
            &renderer.materials,
            |pptr| src.asset(&self.path, pptr),
            &mut self.differences,
        )
    }

    fn component(
        &mut self,
        src: &mut impl PlanSource,
        owner: &str,
        component: PPtr,
        layouts: &ScriptLayouts,
    ) -> Result<PlanComponent, PlayerError> {
        let path = self.path.clone();
        let class = src
            .files()
            .local(&path, component)?
            .file
            .object(component.path_id)
            .map(|object| object.class_id)
            .ok_or_else(|| PlayerError::MissingObject {
                path: path.clone(),
                path_id: component.path_id,
            })?;
        if class != ClassId::MONO_BEHAVIOUR {
            return self.engine_component(src, owner, class, component);
        }
        let data = script_fields(src.files(), &path, component.path_id, layouts)?.map_err(
            |(script, reason)| PlayerError::InvalidHierarchy {
                path: path.clone(),
                reason: format!("{owner}: script {script}: {reason}"),
            },
        )?;
        let Some(script) = data.class else {
            self.differences.push(format!(
                "{owner}: a script component without a script is not built"
            ));
            return Ok(PlanComponent::Unsupported {
                class: "MonoBehaviour".to_owned(),
            });
        };
        let place = format!("{owner}.{}", script.full_name);
        let index = &self.index;
        let fields = FieldWriter::new(
            |pptr| planned_reference(index, pptr).unwrap_or_else(|| src.outside(&path, pptr)),
            &mut self.differences,
        )
        .fields(&place, &data.fields);
        Ok(PlanComponent::Script {
            script: String::new(),
            class: script.full_name,
            assembly: Some(script.assembly),
            execution_order: Some(script.execution_order),
            enabled: data.enabled,
            fields,
        })
    }
}

/// The plan reference for a same-file reference to an object the planner holds, or why there
/// is none; `None` for a reference to anything else.
fn planned_reference(index: &BTreeMap<i64, Target>, pptr: PPtr) -> Option<Result<Json, String>> {
    let target = (pptr.file_id == 0)
        .then(|| index.get(&pptr.path_id))
        .flatten()?;
    Some(match target {
        Target::Object(i) => Ok(json!({ "$object": i })),
        Target::Transform(i) => Ok(json!({ "$transform": i })),
        Target::Component(i, j) => Ok(json!({ "$component": [i, j] })),
        Target::Unbuilt(class) => Err(format!(
            "references a {class} component, which the engine does not build"
        )),
    })
}
