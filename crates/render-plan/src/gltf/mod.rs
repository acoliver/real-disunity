//! CPU loading for self-contained glTF 2.0 assets.
//!
//! When generating tangents, the loader projects `dP/dU` onto the normal plane.
//! If the projected tangent cannot be normalized, the corner uses an
//! orthonormal fallback direction and still uses the computed `dP/dV` to
//! determine handedness.

mod buffers;
mod cameras;
mod container;
mod extensions;
mod geometry;
mod image_headers;
mod images;
mod instancing;
mod jpeg_header;
mod json_memory;
mod json_scan;
mod lights;
mod limits;
mod material_factors;
mod materials;
mod metadata;
mod nodes;
mod png_inflate;
mod png_stream;
mod shapes;
mod sparse;
mod stock;
mod stock_frames;
mod stock_losses;
mod tangents;
#[cfg(test)]
mod tests;
mod undecoded;
mod validation;
mod variants;

use std::collections::BTreeMap;

use glam::{Mat4, Vec3};
use thiserror::Error;

use crate::{SceneMesh, SceneTexture, SceneValidationError, TextureHandle};

pub use cameras::{GltfCamera, GltfProjection};
pub use container::load_glb_path;
pub use extensions::{
    GltfClearcoat, GltfMaterialExtensions, GltfSheen, GltfSpecular, GltfTransmission,
};
pub use lights::{GltfLight, GltfLightKind};
pub use limits::{
    DEFAULT_MAX_INDICES, DEFAULT_MAX_INPUT_BYTES, DEFAULT_MAX_TEXTURE_BYTES, DEFAULT_MAX_VERTICES,
    GltfLimits, MAX_JSON_BYTES, MAX_JSON_DEPTH, MAX_JSON_ITEMS,
};
pub use materials::{
    GltfAlphaMode, GltfMaterial, GltfSampler, GltfTextureBinding, GltfTextureTransform, MagFilter,
    MinFilter, WrappingMode,
};

use stock::Mapping;
pub use stock::StockConversionError;
pub use stock_losses::StockLoss;
pub use undecoded::{GltfImages, GltfUndecodedImage, GltfUndecodedTexture};

#[derive(Debug, Error)]
pub enum GltfError {
    #[error("configured glTF {resource} limit {requested} exceeds the hard ceiling {ceiling}")]
    InvalidLimits {
        resource: &'static str,
        requested: usize,
        ceiling: usize,
    },
    #[error("could not allocate glTF {resource}")]
    Allocation { resource: &'static str },
    #[error("glTF asset exceeds its {resource} limit of {limit}")]
    Limit {
        resource: &'static str,
        limit: usize,
    },
    #[error("invalid glTF: {0}")]
    Parse(#[from] gltf::Error),
    #[error("unsupported glTF feature: {0}")]
    Unsupported(String),
    #[error("glTF accessor is missing required data: {0}")]
    Missing(&'static str),
    #[error("glTF data is invalid: {0}")]
    Invalid(String),
    #[error(
        "glTF mesh {mesh} primitive {primitive} vertex {vertex} has an invalid {attribute} frame direction"
    )]
    InvalidVertexFrame {
        mesh: usize,
        primitive: usize,
        vertex: usize,
        attribute: &'static str,
    },
    #[error(
        "glTF mesh {mesh} primitive {primitive} triangle {triangle} cannot generate a normal for a zero-area face"
    )]
    DegenerateTriangle {
        mesh: usize,
        primitive: usize,
        triangle: usize,
    },
    #[error(
        "glTF mesh {mesh} primitive {primitive} generated an invalid quantized tangent frame at vertex {vertex} (triangle: {triangle:?})"
    )]
    InvalidTangentFrame {
        mesh: usize,
        primitive: usize,
        vertex: usize,
        triangle: Option<usize>,
    },
    #[error("glTF data cannot be represented in the scene: {0}")]
    Scene(#[from] SceneValidationError),
    #[error("could not decode glTF image {index}: {reason}")]
    Image { index: usize, reason: String },
    #[error("JPEG decoder panicked while decoding glTF image {index}")]
    JpegDecoderPanic { index: usize },
    #[error("could not read glTF file: {0}")]
    Io(#[from] std::io::Error),
}

impl GltfError {
    fn unsupported(feature: &str) -> Self {
        Self::Unsupported(feature.into())
    }

    fn invalid(reason: &str) -> Self {
        Self::Invalid(reason.into())
    }
}

/// Identifies the primitive whose frames a tangent generation pass is
/// building, so a bad frame names the mesh, primitive and triangle.
#[derive(Clone, Copy, Debug)]
pub(super) struct FrameScope {
    pub mesh: usize,
    pub primitive: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GltfSpace {
    #[default]
    Authored,
    EngineScene,
}

impl GltfSpace {
    fn direction(self, v: Vec3) -> Vec3 {
        match self {
            Self::Authored => v,
            Self::EngineScene => Vec3::new(v.x, -v.z, v.y),
        }
    }

    fn position(self, v: Vec3) -> Vec3 {
        match self {
            Self::Authored => v,
            Self::EngineScene => self.direction(v) * 1000.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GltfOptions {
    pub space: GltfSpace,
    pub limits: GltfLimits,
    pub images: GltfImages,
}

#[derive(Clone, Debug)]
pub struct GltfAsset {
    json_item_count: usize,
    space: GltfSpace,
    required_extensions: Vec<String>,
    variants: Vec<String>,
    white_texture: Option<TextureHandle>,
    nodes: Vec<GltfNode>,
    cameras: Vec<GltfCamera>,
    lights: Vec<GltfLight>,
    worlds: Vec<Mat4>,
    scenes: Vec<GltfScene>,
    default_scene: Option<usize>,
    traversal: SceneTraversal,
    meshes: Vec<GltfMesh>,
    materials: Vec<GltfMaterial>,
    default_material: Option<GltfMaterial>,
    textures: Vec<SceneTexture>,
    undecoded_textures: Vec<GltfUndecodedTexture>,
}

/// Owned asset tables. `worlds` is indexed by node. Texture handles index `textures`, or
/// `undecoded_textures` after a [`GltfImages::Undecoded`] load.
#[derive(Debug)]
pub struct GltfAssetParts {
    pub space: GltfSpace,
    nodes: Vec<GltfNode>,
    cameras: Vec<GltfCamera>,
    lights: Vec<GltfLight>,
    worlds: Vec<Mat4>,
    scenes: Vec<GltfScene>,
    default_scene: Option<usize>,
    traversal: SceneTraversal,
    required_extensions: Vec<String>,
    variants: Vec<String>,
    pub meshes: Vec<GltfMesh>,
    pub materials: Vec<GltfMaterial>,
    pub default_material: Option<GltfMaterial>,
    /// Opaque white albedo for stock materials without a base colour texture.
    pub white_texture: Option<TextureHandle>,
    pub textures: Vec<SceneTexture>,
    /// Empty unless the load asked for [`GltfImages::Undecoded`].
    pub undecoded_textures: Vec<GltfUndecodedTexture>,
}

#[derive(Clone, Debug)]
pub struct GltfNode {
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub local_transform: Mat4,
    pub mesh: Option<usize>,
    /// Index into the camera table. The node supplies the pose.
    pub camera: Option<usize>,
    /// Index into the punctual light table. The node supplies the pose.
    pub light: Option<usize>,
}

/// A glTF scene's authored root nodes, in file order.
#[derive(Clone, Debug)]
pub struct GltfScene {
    pub name: Option<String>,
    pub roots: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct GltfMesh {
    pub name: Option<String>,
    pub primitives: Vec<GltfPrimitive>,
}

#[derive(Clone, Debug)]
pub struct GltfPrimitive {
    /// Scene vertices always store whole millimetres, in the selected axis basis.
    mesh: SceneMesh,
    /// Full-precision positions in the selected coordinate space.
    positions: Box<[[f32; 3]]>,
    /// Engine-space primitives retain metre positions for frame regeneration.
    authored_positions: Option<Box<[Vec3]>>,
    uv0: Option<Box<[[f32; 2]]>>,
    uv1: Option<Box<[[f32; 2]]>>,
    extra_uvs: BTreeMap<u32, Box<[[f32; 2]]>>,
    colors: Option<Box<[[f32; 4]]>>,
    pub material: Option<usize>,
    variant_mappings: Vec<(usize, usize)>,
    /// Minimum and maximum positions in the selected coordinate space.
    pub bounds: ([f32; 3], [f32; 3]),
    authored_tangents: bool,
    generated_mapping: Option<Mapping>,
    vertex_limit: usize,
    index_limit: usize,
    tangent_uv: u32,
    rounding: geometry::RoundingLosses,
    scope: FrameScope,
}

/// Loads self-contained binary glTF. The JPEG preflight returns typed errors
/// before decoding. `catch_unwind` returns [`GltfError::JpegDecoderPanic`] if
/// the decoder panics in a build with `panic = "unwind"`. The panic hook still runs.
pub fn load_glb(bytes: &[u8], options: GltfOptions) -> Result<GltfAsset, GltfError> {
    limits::check_json_ceilings(options.limits)?;
    container::check_input_size(bytes.len() as u64, options.limits)?;
    let (json, blob) = container::parse(bytes)?;
    limits::check_limit("JSON bytes", json.len(), options.limits.max_json_bytes)?;
    let json_item_count = json_scan::scan(json, options.limits)?.finish(json)?;
    let mut json = serde_json::from_slice(json).map_err(gltf::Error::Deserialize)?;
    // Report an unsupported version before validating glTF 2.0 shapes.
    validation::preflight(&json)?;
    shapes::validate(&json, options.limits)?;
    // Capture authored precision before rewriting cutoff boundaries and parsing factors as f32.
    let precision = material_factors::capture_precision(&json);
    metadata::preflight(&json)?;
    let lights = lights::load(&json, options.space, options.limits)?;
    let variants = variants::names(&json, options.limits.max_variants)?;
    metadata::strip_custom_attributes(&mut json);
    material_factors::preserve_cutoff_boundaries(&mut json);
    metadata::strip_extras(&mut json);
    let root =
        serde_json::from_value::<gltf::json::Root>(json).map_err(gltf::Error::Deserialize)?;
    extensions::validate_required(&root.extensions_required)?;
    let document = validate_document(root, options.limits)?;
    buffers::validate(&document, blob, options.limits.max_sparse_entries)?;
    load_asset(
        document,
        blob,
        options,
        &precision,
        Metadata {
            json_item_count,
            variants,
            lights,
        },
    )
}

struct Metadata {
    json_item_count: usize,
    variants: Vec<String>,
    lights: Vec<GltfLight>,
}

fn load_asset(
    document: gltf::Document,
    blob: &[u8],
    options: GltfOptions,
    precision: &[material_factors::StockPrecision<Option<f64>>],
    metadata: Metadata,
) -> Result<GltfAsset, GltfError> {
    let Metadata {
        json_item_count,
        variants,
        lights,
    } = metadata;
    let cameras = cameras::load(&document, options.space, options.limits)?;
    let node_tables = nodes::load(&document, options.space, options.limits, lights.len())?;
    let scenes = nodes::scenes(&document, &node_tables.nodes, options.limits)?;
    let instance_worlds = instancing::load(&document, blob, &node_tables.worlds, options)?;
    let mut textures = images::Textures::new(&document, blob, options);
    let materials = limits::Budget::new("materials", options.limits.max_materials).try_collect(
        document.materials().len(),
        document.materials().enumerate().map(|(index, material)| {
            materials::load(&document, &material, precision.get(index), &mut textures)
        }),
    )?;
    let default_material = implicit_material(&document)
        .map(|material| materials::load(&document, &material, None, &mut textures))
        .transpose()?;
    let table = geometry::MaterialTable {
        materials: &materials,
        fallback: default_material.as_ref(),
        variant_count: variants.len(),
    };
    let meshes = geometry::load_meshes(&document, blob, &table, options)?;
    textures.finish_unused()?;
    let white_texture = materials
        .iter()
        .chain(&default_material)
        .any(|material| material.base_color.is_none())
        .then(|| textures.white())
        .transpose()?;
    let (textures, undecoded_textures) = textures.into_tables();
    let default_scene = document
        .as_json()
        .scene
        .as_ref()
        .map(gltf::json::Index::value);
    Ok(GltfAsset {
        json_item_count,
        space: options.space,
        required_extensions: document.into_json().extensions_required,
        variants,
        white_texture,
        nodes: node_tables.nodes,
        cameras,
        lights,
        worlds: node_tables.worlds,
        traversal: SceneTraversal {
            instance_worlds,
            order: node_tables.order,
            root_ranges: node_tables.root_ranges,
        },
        scenes,
        default_scene,
        meshes,
        materials,
        default_material,
        textures,
        undecoded_textures,
    })
}

fn implicit_material(document: &gltf::Document) -> Option<gltf::Material<'_>> {
    document
        .meshes()
        .flat_map(|mesh| mesh.primitives())
        .map(|primitive| primitive.material())
        .find(|material| material.index().is_none())
}

fn validate_document(
    root: gltf::json::Root,
    limits: GltfLimits,
) -> Result<gltf::Document, GltfError> {
    for name in root.extensions_used.iter().map(String::as_str) {
        if matches!(
            name,
            "KHR_draco_mesh_compression" | "KHR_texture_basisu" | "EXT_meshopt_compression"
        ) {
            return Err(GltfError::unsupported(name));
        }
    }
    if !root.skins.is_empty() {
        return Err(GltfError::unsupported("skins"));
    }
    if !root.animations.is_empty() {
        return Err(GltfError::unsupported("animations"));
    }
    validation::validate(&root, limits)?;
    Ok(gltf::Document::from_json_without_validation(root))
}

fn select_uv<'a, T: AsRef<[[f32; 2]]>>(
    set: u32,
    uv0: Option<&'a T>,
    uv1: Option<&'a T>,
    extra_uvs: &'a BTreeMap<u32, T>,
) -> Option<&'a [[f32; 2]]> {
    match set {
        0 => uv0,
        1 => uv1,
        n => extra_uvs.get(&n),
    }
    .map(AsRef::as_ref)
}

impl GltfPrimitive {
    /// Sparse `(variant, material)` indices sorted by variant.
    pub fn variant_mappings(&self) -> &[(usize, usize)] {
        &self.variant_mappings
    }

    /// Resolve a selection without changing the primitive. An absent or unmapped
    /// index keeps the base material, including `None` for the implicit default.
    pub fn material_for_variant(&self, variant: Option<usize>) -> Option<usize> {
        let mappings = self.variant_mappings();
        variant
            .and_then(|v| mappings.binary_search_by_key(&v, |pair| pair.0).ok())
            .map(|i| mappings[i].1)
            .or(self.material)
    }

    /// Scene mesh with whole-millimetre positions in the selected axis basis.
    pub const fn mesh(&self) -> &SceneMesh {
        &self.mesh
    }

    /// Moves out the scene mesh without applying stock material conversion.
    pub fn into_mesh(self) -> SceneMesh {
        self.mesh
    }

    /// Full-precision positions in the selected coordinate space.
    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }

    /// Full-precision `TEXCOORD_0` values, if present.
    pub fn uv0(&self) -> Option<&[[f32; 2]]> {
        self.uv_set(0)
    }

    /// Full-precision `TEXCOORD_1` values, if present.
    pub fn uv1(&self) -> Option<&[[f32; 2]]> {
        self.uv_set(1)
    }

    /// Full-precision `COLOR_0` values, if present.
    pub fn colors(&self) -> Option<&[[f32; 4]]> {
        self.colors.as_deref()
    }

    /// Full-precision source UVs. Sets above one are retained if a material references them.
    pub fn uv_set(&self, set: u32) -> Option<&[[f32; 2]]> {
        select_uv(set, self.uv0.as_ref(), self.uv1.as_ref(), &self.extra_uvs)
    }

    pub(super) const fn frame_scope(&self) -> FrameScope {
        self.scope
    }

    /// Whether the loader generated a tangent basis instead of using authored tangents.
    #[must_use]
    pub const fn tangents_generated(&self) -> bool {
        self.generated_mapping.is_some()
    }

    /// Triangles that are non-degenerate before the positions are rounded to
    /// whole millimetres and degenerate after rounding. The count never makes
    /// a load fail and triangles are never dropped for it.
    #[must_use]
    pub const fn collapsed_after_rounding(&self) -> usize {
        self.rounding.collapsed
    }

    /// Triangles that are non-degenerate before the positions are rounded to
    /// whole millimetres and wind reversed after rounding. The count never
    /// makes a load fail and triangles are never dropped for it.
    #[must_use]
    pub const fn reversed_after_rounding(&self) -> usize {
        self.rounding.reversed
    }
}

impl GltfAsset {
    /// JSON values, array entries and object members charged by the loader's scanner.
    pub const fn json_item_count(&self) -> usize {
        self.json_item_count
    }

    pub fn space(&self) -> GltfSpace {
        self.space
    }

    pub fn into_parts(self) -> GltfAssetParts {
        GltfAssetParts {
            space: self.space,
            nodes: self.nodes,
            cameras: self.cameras,
            lights: self.lights,
            worlds: self.worlds,
            scenes: self.scenes,
            default_scene: self.default_scene,
            traversal: self.traversal,
            required_extensions: self.required_extensions,
            variants: self.variants,
            meshes: self.meshes,
            materials: self.materials,
            default_material: self.default_material,
            white_texture: self.white_texture,
            textures: self.textures,
            undecoded_textures: self.undecoded_textures,
        }
    }

    /// Extension names declared in the GLB `extensionsRequired` list.
    pub fn required_extensions(&self) -> &[String] {
        &self.required_extensions
    }

    /// Authored material variant names in file order. Select by index, not name.
    pub fn variants(&self) -> &[String] {
        &self.variants
    }

    pub fn nodes(&self) -> &[GltfNode] {
        &self.nodes
    }

    /// All camera definitions in file order, including unreferenced ones.
    pub fn cameras(&self) -> &[GltfCamera] {
        &self.cameras
    }

    /// Punctual lights in file order, including unreferenced definitions.
    pub fn lights(&self) -> &[GltfLight] {
        &self.lights
    }

    pub fn meshes(&self) -> &[GltfMesh] {
        &self.meshes
    }

    pub fn materials(&self) -> &[GltfMaterial] {
        &self.materials
    }

    pub fn textures(&self) -> &[SceneTexture] {
        &self.textures
    }

    /// The images as stored in the file. Empty unless the load asked for
    /// [`GltfImages::Undecoded`], when texture handles index this table.
    pub fn undecoded_textures(&self) -> &[GltfUndecodedTexture] {
        &self.undecoded_textures
    }

    pub fn material(&self, index: Option<usize>) -> Option<&GltfMaterial> {
        match index {
            Some(index) => self.materials.get(index),
            None => self.default_material.as_ref(),
        }
    }

    pub fn node_named(&self, name: &str) -> Option<(usize, &GltfNode)> {
        self.nodes
            .iter()
            .enumerate()
            .find(|(_, node)| node.name.as_deref() == Some(name))
    }

    pub fn mesh_named(&self, name: &str) -> Option<(usize, &GltfMesh)> {
        self.meshes
            .iter()
            .enumerate()
            .find(|(_, mesh)| mesh.name.as_deref() == Some(name))
    }

    pub fn world_transform(&self, node_index: usize) -> Option<Mat4> {
        self.worlds.get(node_index).copied()
    }

    pub fn scenes(&self) -> &[GltfScene] {
        &self.scenes
    }

    /// The authored default scene index, or `None` when it was omitted.
    pub fn default_scene(&self) -> Option<usize> {
        self.default_scene
    }

    /// Node indices in scene-root and depth-first child order, including nodes without a mesh.
    pub fn scene_nodes(&self, scene: usize) -> Option<impl Iterator<Item = usize> + '_> {
        Some(self.traversal.nodes(self.scenes.get(scene)?))
    }

    /// Mesh instances reachable from the given scene, or `None` for an unknown scene.
    pub fn scene_instances(
        &self,
        scene: usize,
    ) -> Option<impl Iterator<Item = (Mat4, &GltfPrimitive, &GltfMaterial)> + '_> {
        Some(self.instances_at(self.scene_nodes(scene)?))
    }

    /// Primitives from all nodes in file order, including nodes outside every scene.
    /// Each mesh placement yields its primitives in mesh order before the next placement.
    pub fn instances(&self) -> impl Iterator<Item = (Mat4, &GltfPrimitive, &GltfMaterial)> {
        self.instances_at(0..self.nodes.len())
    }

    fn instances_at(
        &self,
        nodes: impl Iterator<Item = usize>,
    ) -> impl Iterator<Item = (Mat4, &GltfPrimitive, &GltfMaterial)> {
        self.traversal
            .placements(&self.nodes, &self.worlds, nodes)
            .flat_map(move |(mesh, world)| {
                self.meshes[mesh].primitives.iter().map(move |primitive| {
                    let material = self
                        .material(primitive.material)
                        .expect("validated material reference");
                    (world, primitive, material)
                })
            })
    }
}

#[derive(Clone, Debug)]
struct SceneTraversal {
    // Only mesh placements expand. Children always inherit the original node world.
    instance_worlds: Vec<Vec<Mat4>>,
    order: Vec<usize>,
    root_ranges: Vec<std::ops::Range<usize>>,
}

impl SceneTraversal {
    fn placements<'a>(
        &'a self,
        nodes: &'a [GltfNode],
        worlds: &'a [Mat4],
        indices: impl Iterator<Item = usize>,
    ) -> impl Iterator<Item = (usize, Mat4)> {
        indices
            .filter_map(move |index| {
                let mesh = nodes[index].mesh?;
                let transforms = match self.instance_worlds[index].as_slice() {
                    [] => std::slice::from_ref(&worlds[index]),
                    instances => instances,
                };
                Some((mesh, transforms))
            })
            .flat_map(|(mesh, transforms)| transforms.iter().map(move |&world| (mesh, world)))
    }

    fn nodes<'a>(&'a self, scene: &'a GltfScene) -> impl Iterator<Item = usize> + 'a {
        scene.roots.iter().flat_map(|&root| {
            let range = &self.root_ranges[root];
            self.order[range.clone()].iter().copied()
        })
    }
}

impl GltfAssetParts {
    /// The GLB `extensionsRequired` list, as on [`GltfAsset`].
    pub fn required_extensions(&self) -> &[String] {
        &self.required_extensions
    }

    /// Authored material variant names in file order. Select by index, not name.
    pub fn variants(&self) -> &[String] {
        &self.variants
    }

    /// The node table in file order.
    pub fn nodes(&self) -> &[GltfNode] {
        &self.nodes
    }

    /// All camera definitions in file order, including unreferenced ones.
    pub fn cameras(&self) -> &[GltfCamera] {
        &self.cameras
    }

    /// Punctual lights in file order, including unreferenced definitions.
    pub fn lights(&self) -> &[GltfLight] {
        &self.lights
    }

    /// World transforms indexed by node.
    pub fn worlds(&self) -> &[Mat4] {
        &self.worlds
    }

    /// Authored scenes in file order.
    pub fn scenes(&self) -> &[GltfScene] {
        &self.scenes
    }

    /// The authored default scene index, or `None` when it was omitted.
    pub fn default_scene(&self) -> Option<usize> {
        self.default_scene
    }

    /// Mesh index and placement world for every mesh-bearing node in file order.
    /// An instanced node yields one placement per accessor element, sharing the mesh.
    pub fn mesh_placements(&self) -> impl Iterator<Item = (usize, Mat4)> + '_ {
        self.traversal
            .placements(&self.nodes, &self.worlds, 0..self.nodes.len())
    }

    /// Like [`Self::mesh_placements`] in scene traversal order, or `None` for an unknown scene.
    pub fn scene_mesh_placements(
        &self,
        scene: usize,
    ) -> Option<impl Iterator<Item = (usize, Mat4)> + '_> {
        Some(
            self.traversal
                .placements(&self.nodes, &self.worlds, self.scene_nodes(scene)?),
        )
    }

    /// Node indices in the authored scene's root and depth-first child order, including nodes without a mesh.
    pub fn scene_nodes(&self, scene: usize) -> Option<impl Iterator<Item = usize> + '_> {
        Some(self.traversal.nodes(self.scenes.get(scene)?))
    }
}
