//! A scene as the managed loader builds it.
//!
//! A [`ScenePlan`] lists every object of the scene and of the prefabs it references, parents
//! first, with its engine components and scripts in authored order. Assets, sprites, textures,
//! package fonts and input axes the objects use are listed once and referenced by index. Script
//! fields stay untyped, because only the compiled script says how to read them; references in
//! them name plan entries:
//!
//! | JSON | Target |
//! | --- | --- |
//! | `null` | no object |
//! | `{"$object": i}` | `objects[i]`, a `GameObject` |
//! | `{"$transform": i}` | the transform of `objects[i]` |
//! | `{"$component": [i, j]}` | `objects[i].components[j]` |
//! | `{"$asset": i}` | `assets[i]` |
//! | `{"$sprite": i}`, `{"$texture": i}` | `sprites[i]`, `textures[i]` |
//! | `{"$font": "Arial"}` | a package font |
//!
//! Planning fails with the object named for anything the engine cannot build as authored: an
//! unsupported component or setting, a missing reference, or a reference to an asset type the
//! engine has no script API for.

mod components;
mod objects;
mod tilemap;
mod values;

use std::path::Path;

use serde::Serialize;

use crate::{
    components::{
        Camera, CanvasGroupInput, CanvasScaler, ColliderShape, ComponentError, Light2D, Light3D,
        PhysicsMaterial, RectTransform, RendererMaterial, Text, UrpCamera,
    },
    input::{InputAxis, input_axes},
    package::PackageFont,
    project::{ImportError, Project},
    scene::{SceneError, import_scene},
    texture::{Filter, TextureError, Wrap},
};

#[derive(Debug, Serialize)]
pub struct ScenePlan {
    pub scene: String,
    pub objects: Vec<PlanObject>,
    pub assets: Vec<PlanAsset>,
    pub sprites: Vec<PlanSprite>,
    pub textures: Vec<PlanTexture>,
    pub fonts: Vec<PackageFont>,
    pub axes: Vec<InputAxis>,
    /// Layer names by layer index, 32 entries with an empty string for an unnamed layer. Only
    /// player plans carry them; a project plan leaves the list empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    /// Sorting layers in drawing order, first drawn first. Only player plans carry them, and
    /// only when the player's tag manager lists some; a project plan leaves the list empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sorting_layers: Vec<PlanSortingLayer>,
    /// Rendering-layer names by mask bit index. Only player scene plans carry them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rendering_layers: Vec<String>,
    /// The scene's ambient light and default reflection, from the render settings of a player
    /// scene that has them. Project plans and prefab plans carry none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<crate::player_environment::PlanEnvironment>,
    /// What the plan leaves out of the scene as authored, one line each. Only player plans
    /// leave anything out; a project plan fails instead.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub differences: Vec<String>,
}

/// A sorting layer of a player: the name scripts use and the id renderers store.
#[derive(Debug, Serialize)]
pub struct PlanSortingLayer {
    pub name: String,
    pub id: i32,
}

#[derive(Debug, Serialize)]
pub struct PlanObject {
    pub name: String,
    pub tag: String,
    pub layer: i64,
    pub active: bool,
    /// The parent's index; parents precede their children.
    pub parent: Option<usize>,
    /// Part of a prefab template, kept for `Instantiate` and never activated.
    pub template: bool,
    pub position: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
    /// Present when the object's transform is a `RectTransform`.
    pub rect: Option<RectTransform>,
    pub components: Vec<PlanComponent>,
}

/// Settings every 2D collider shares. `material` indexes [`ScenePlan::assets`].
#[derive(Debug, Serialize)]
pub struct PlanCollider {
    pub enabled: bool,
    pub trigger: bool,
    pub offset: [f64; 2],
    pub material: Option<usize>,
    pub shape: ColliderShape,
}

/// The sprite renderer's one material: a built-in name or a planned asset index.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum PlanSpriteMaterial {
    Builtin(RendererMaterial),
    Asset(usize),
}

#[derive(Debug, Serialize)]
#[serde(tag = "type")]
pub enum PlanComponent {
    Camera(Camera),
    AudioListener {
        enabled: bool,
    },
    #[serde(rename = "GUILayer")]
    GuiLayer {
        enabled: bool,
    },
    FlareLayer {
        enabled: bool,
    },
    SpriteRenderer {
        enabled: bool,
        sorting_order: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        sorting_layer_id: Option<i32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        rendering_layer_mask: Option<u32>,
        material: PlanSpriteMaterial,
        /// Project sprite index in `sprites`, mutually exclusive with `sprite_asset`.
        sprite: Option<usize>,
        /// Built-player sprite index in the scene or resource `assets`.
        #[serde(skip_serializing_if = "Option::is_none")]
        sprite_asset: Option<usize>,
        color: [f64; 4],
        flip_x: bool,
        flip_y: bool,
    },
    Rigidbody2D {
        body_type: crate::components::BodyType,
        simulated: bool,
        mass: f64,
        gravity_scale: f64,
        constraints: u8,
        interpolation: crate::components::Interpolation,
        material: Option<usize>,
    },
    Collider2D(PlanCollider),
    Tilemap(tilemap::PlanTilemap),
    Canvas {
        render_mode: crate::components::RenderMode,
        /// The camera component a screen-space-camera canvas renders through.
        camera: Option<[usize; 2]>,
        plane_distance: f64,
        pixel_perfect: bool,
        sorting_layer_id: i64,
        sorting_order: i64,
        override_sorting: bool,
        target_display: i64,
    },
    Text {
        enabled: bool,
        #[serde(flatten)]
        text: Text,
    },
    CanvasScaler {
        enabled: bool,
        #[serde(flatten)]
        scaler: CanvasScaler,
    },
    GraphicRaycaster {
        enabled: bool,
    },
    EventSystem {
        enabled: bool,
    },
    StandaloneInputModule {
        enabled: bool,
    },
    Light2D {
        enabled: bool,
        #[serde(flatten)]
        light: Light2D,
    },
    UniversalAdditionalCameraData {
        enabled: bool,
        #[serde(flatten)]
        camera: UrpCamera,
    },
    /// A sorting group of a player scene.
    SortingGroup {
        enabled: bool,
        sorting_layer_id: i32,
        sorting_order: i32,
        sort_at_root: bool,
    },
    /// A canvas group of a player scene.
    CanvasGroup {
        enabled: bool,
        alpha: f64,
        #[serde(flatten)]
        input: CanvasGroupInput,
    },
    /// A canvas renderer of a player scene.
    CanvasRenderer {
        cull_transparent_mesh: bool,
    },
    /// A mesh filter of a player scene or prefab: the asset index of its planned mesh, or `None`
    /// when it has none or the plan cannot hold it.
    MeshFilter {
        mesh: Option<usize>,
    },
    /// An animator of a player scene or prefab: the asset index of its controller (an
    /// animator controller or an override controller), or `None` when it has none or the plan
    /// cannot hold it. `culling_mode` and `update_mode` are the script enum values.
    Animator {
        enabled: bool,
        controller: Option<usize>,
        culling_mode: i32,
        update_mode: i32,
        apply_root_motion: bool,
        linear_velocity_blending: bool,
        stabilize_feet: bool,
        keep_state_on_disable: bool,
        write_defaults_on_disable: bool,
    },
    /// A mesh renderer of a player scene.
    MeshRenderer {
        #[serde(flatten)]
        renderer: crate::renderers::PlanRenderer,
    },
    /// A particle system's authored settings in a player scene or prefab.
    ParticleSystem(Box<crate::player_particles::PlanParticleSystem>),
    /// A particle renderer's shared and particle-specific settings.
    ParticleSystemRenderer {
        #[serde(flatten)]
        renderer: crate::renderers::PlanRenderer,
        render_mode: u8,
        min_particle_size: f32,
        max_particle_size: f32,
        camera_velocity_scale: f32,
        velocity_scale: f32,
        length_scale: f32,
        sorting_fudge: f32,
        alignment: i32,
        pivot: [f32; 3],
        meshes: Vec<Option<usize>>,
        /// Stream codes in authored order.
        vertex_streams: Vec<u8>,
        mesh_weights: [f32; 4],
    },
    /// A skinned mesh renderer of a player scene or prefab: the asset index of its mesh, and
    /// the object index of each bone and of the root bone. A mesh or a bone the plan does not
    /// hold, and a bone slot left empty, is `None`.
    SkinnedMeshRenderer {
        #[serde(flatten)]
        renderer: crate::renderers::PlanRenderer,
        quality: i32,
        update_when_offscreen: bool,
        mesh: Option<usize>,
        bones: Vec<Option<usize>>,
        root_bone: Option<usize>,
    },
    /// A 3D light of a player scene.
    Light {
        enabled: bool,
        #[serde(flatten)]
        light: Light3D,
    },
    /// A project script: `class` in the compiled game assembly, from `script`'s file. A
    /// player's script has no file; `class` is its full name in `assembly`.
    Script {
        script: String,
        class: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        assembly: Option<String>,
        /// The class's execution order. A player scene always carries the order the player
        /// stores with the class's script, 0 included, and it replaces the class's
        /// `DefaultExecutionOrder` attribute. A source-project scene carries none, and the
        /// attribute applies.
        #[serde(skip_serializing_if = "Option::is_none")]
        execution_order: Option<i32>,
        enabled: bool,
        fields: serde_json::Value,
    },
    /// An engine component of a player scene that the engine cannot build yet, by class.
    Unsupported {
        class: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type")]
pub enum PlanAsset {
    /// A `ScriptableObject` asset of project script `class`, or of a player's `class` in
    /// `assembly`.
    Script {
        script: String,
        class: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        assembly: Option<String>,
        name: String,
        fields: serde_json::Value,
    },
    PhysicsMaterial2D {
        name: String,
        #[serde(flatten)]
        material: PhysicsMaterial,
    },
    /// A font of a player, as [`crate::player_resources::ResourceAsset::Font`].
    Font {
        name: String,
        file: std::path::PathBuf,
        offset: u64,
        length: u64,
    },
    /// A shader of a player, as [`crate::player_resources::ResourceAsset::Shader`].
    Shader {
        name: String,
        render_queue: i32,
        pass_count: usize,
        pass_names: Vec<String>,
        keyword_names: Vec<String>,
        subshader_count: usize,
        tags: Vec<(String, String)>,
        fallback: String,
        file: String,
        path_id: i64,
        /// Color properties declared with the HDR flag; omitted when the shader declares none.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        hdr_colors: Vec<String>,
    },
    /// A compute shader of a player, as [`crate::player_resources::ResourceAsset::ComputeShader`].
    ComputeShader {
        name: String,
        file: String,
        path_id: i64,
        kernels: Vec<crate::player_compute::PlanKernel>,
    },
    /// A render texture a player scene's camera or component references, as
    /// [`crate::player_resources::ResourceAsset::RenderTexture`]: the engine builds one texture
    /// for every plan that names the same `file` and `path_id`.
    RenderTexture {
        #[serde(flatten)]
        texture: crate::player_render_textures::PlanRenderTexture,
    },
    /// A material of a player, as [`crate::player_resources::ResourceAsset::Material`]. The
    /// textures it binds are planned before it.
    Material {
        #[serde(flatten)]
        material: crate::player_materials::PlanMaterial,
    },
    /// A built-in mesh described by its shape; it has no imported resource bytes.
    PrimitiveMesh {
        shape: crate::player_primitives::PrimitiveShape,
    },
    /// A cube of six square faces a player scene's render settings or materials name, planned as
    /// a 2D texture is: `format` is the `TextureFormat` value, and the bytes are the six faces in
    /// the order +X, -X, +Y, -Y, +Z, -Z, each with its whole mip chain, named in place.
    Cubemap {
        #[serde(flatten)]
        texture: crate::player_sprites::Texture2DAsset,
    },
    /// A texture a sprite of a player scene draws, with its pixels named in place (see
    /// [`crate::player_sprites::plan_scene_texture`]).
    Texture2D {
        #[serde(flatten)]
        texture: crate::player_sprites::Texture2DAsset,
    },
    /// A sprite a player scene's script field references, after the texture it draws.
    Sprite {
        #[serde(flatten)]
        sprite: crate::player_sprites::SpriteAsset,
    },
    /// An imported animation clip, by name only.
    AnimationClip { name: String },
    /// An animator controller, its parameters and the clips it lists, as asset indexes
    /// (null where the plan cannot hold a clip). The clips plan before the controller.
    AnimatorController {
        name: String,
        clips: Vec<Option<usize>>,
        parameters: Vec<crate::player_animators::PlanAnimatorParameter>,
    },
    /// A controller that replaces some clips of its base controller (see
    /// [`crate::player_animators`]). The base controller and the clips plan before it.
    AnimatorOverrideController {
        name: String,
        base_controller: Option<usize>,
        overrides: Vec<crate::player_animators::PlanClipOverride>,
    },
}

/// A sprite of [`ScenePlan::textures`]`[texture]`. `physics_shape` is present for sprites that
/// tiles collide with: convex paths in world units around the pivot.
#[derive(Debug, Serialize)]
pub struct PlanSprite {
    pub texture: usize,
    pub name: String,
    pub rect: [f64; 4],
    pub pivot: [f64; 2],
    pub pixels_per_unit: f64,
    pub border: [f64; 4],
    pub physics_shape: Option<Vec<Vec<[f64; 2]>>>,
}

#[derive(Debug, Serialize)]
pub struct PlanTexture {
    pub guid: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub filter: Filter,
    pub wrap: [Wrap; 2],
    pub srgb: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error(transparent)]
    Scene(#[from] SceneError),
    #[error(transparent)]
    Import(#[from] ImportError),
    #[error(transparent)]
    Component(#[from] ComponentError),
    #[error(transparent)]
    Texture(#[from] TextureError),
}

/// Plans the scene at `path`, relative to the project root.
pub fn plan_scene(project: &Project, path: &Path) -> Result<ScenePlan, PlanError> {
    let scene = import_scene(project, path)?;
    let mut planner = objects::Planner::new(project, &scene)?;
    let objects = planner.objects()?;
    let assets = planner.assets()?;
    let (sprites, textures, fonts) = planner.finish();
    Ok(ScenePlan {
        scene: path.display().to_string(),
        objects,
        assets,
        sprites,
        textures,
        fonts,
        axes: input_axes(project)?,
        layers: Vec::new(),
        sorting_layers: Vec::new(),
        rendering_layers: Vec::new(),
        environment: None,
        differences: Vec::new(),
    })
}
