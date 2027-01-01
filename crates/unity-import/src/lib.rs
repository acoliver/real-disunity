//! Offline import of Unity projects into engine content.
//!
//! The importer reads a Unity project's text-serialized scenes, prefabs, assets and `.meta`
//! files without modifying them. This crate is a content tool: it has no runtime, simulation or
//! renderer dependency.

pub mod components;
pub mod guid;
pub mod input;
pub mod package;
pub mod plan;
pub mod plan_io;
pub mod player;
pub mod player_animators;
pub mod player_builtins;
pub mod player_channels;
mod player_compute;
pub mod player_compute_report;
pub mod player_environment;
pub mod player_files;
mod player_font_files;
mod player_graphics;
mod player_hierarchy;
pub mod player_identity;
mod player_input;
pub mod player_layered_textures;
pub mod player_layouts;
mod player_materials;
pub use player_materials::HDR_COLOR_FLAG;
mod player_meshes;
pub mod player_module_resources;
pub mod player_module_types;
pub mod player_objects;
pub mod player_parameters;
mod player_particles;
pub mod player_pipeline;
pub mod player_plan;
mod player_prefabs;
mod player_primitives;
pub use player_primitives::PrimitiveShape;
mod player_render_textures;
pub mod player_resource_assets;
pub mod player_resources;
pub mod player_scene;
mod player_scene_scripts;
mod player_scene_sprites;
pub mod player_scripts;
pub mod player_shader_refs;
pub mod player_shaders;
mod player_sorting;
pub mod player_sprites;
pub mod player_structs;
pub mod player_texture_arrays;
mod player_textures;
mod player_values;
pub mod player_variants;
pub mod project;
mod renderers;
pub mod scene;
pub mod script_layouts;
pub mod shader_prep;
pub mod texture;
pub mod yaml;

pub use components::{
    Antialiasing, BodyType, Camera, CameraOutput, CameraOverride, CameraParticipant,
    CameraRenderType, Canvas, CanvasGroupInput, CanvasScale, CanvasScaler, ClearFlags, Collider,
    Collider2D, ColliderShape, Combine, ComponentError, FontData, FontStyle, Grid,
    HorizontalOverflow, Interpolation, Light2D, Light3D, PhysicsMaterial, RectTransform,
    RenderMode, RendererMaterial, RendererSettings, Rigidbody2D, ScreenMatch, SpriteRenderer, Text,
    TextAnchor, Tile, Tilemap, TilemapRenderer, UrpCamera, UrpPostProcessing, VerticalOverflow,
};
pub use guid::{Guid, ObjectRef, ReferenceError};
pub use input::{AxisKind, InputAxis, input_axes};
pub use package::{PackageAsset, PackageFont, PackageMaterial, PackageScript, PackageSprite};
pub use plan::{
    PlanAsset, PlanCollider, PlanComponent, PlanError, PlanObject, PlanSortingLayer, PlanSprite,
    PlanTexture, ScenePlan, plan_scene,
};
pub use player::{PlayerError, PlayerFile, is_serialized_name, read_metadata, read_player};
pub use player_render_textures::PlanRenderTexture;
pub use project::{Asset, ImportError, Project};
pub use scene::{
    GameObject, Object, ObjectId, Origin, Reference, Scene, SceneError, Source, Transform, Value,
    import_scene,
};
pub use texture::{
    Filter, Image, Sprite, SpriteMode, Texture, TextureError, TextureSettings, Textures, Wrap,
    import_texture,
};
pub use yaml::{Document, Limits, Mapping, Node, Scalar, ScalarStyle, YamlError};
