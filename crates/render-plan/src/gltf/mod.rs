//! CPU loading for self-contained glTF 2.0 assets.
//!
//! When generating tangents, the loader projects `dP/dU` onto the normal plane.
//! If the projected tangent cannot be normalized, the corner uses an
//! orthonormal fallback direction and still uses the computed `dP/dV` to
//! determine handedness.

mod accessors;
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
mod traversal;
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
    GltfClearcoat, GltfMaterialExtensions, GltfSheen, GltfSpecular, GltfTransmission, GltfVolume,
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
use traversal::SceneTraversal;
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
    /// Index into the loaded mesh table, including any static node pose.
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
    extensions::validate_required(&root)?;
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
    let limits = options.limits;
    let cameras = cameras::load(&document, options.space, limits)?;
    let mut node_tables = nodes::load(&document, options.space, limits, metadata.lights.len())?;
    let scenes = nodes::scenes(&document, &node_tables.nodes, limits)?;
    let instance_worlds = instancing::load(&document, blob, &node_tables.worlds, options)?;
    let mut textures = images::Textures::new(&document, blob, options);
    let (materials, default_material) =
        load_materials(&document, precision, &mut textures, limits.max_materials)?;
    let table = geometry::MaterialTable {
        materials: &materials,
        fallback: default_material.as_ref(),
        variant_count: metadata.variants.len(),
    };
    let meshes = geometry::load_meshes(&document, blob, &table, options, &mut node_tables.nodes)?;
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
        json_item_count: metadata.json_item_count,
        space: options.space,
        required_extensions: document.into_json().extensions_required,
        variants: metadata.variants,
        white_texture,
        nodes: node_tables.nodes,
        cameras,
        lights: metadata.lights,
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

fn load_materials(
    document: &gltf::Document,
    precision: &[material_factors::StockPrecision<Option<f64>>],
    textures: &mut images::Textures<'_>,
    limit: usize,
) -> Result<(Vec<GltfMaterial>, Option<GltfMaterial>), GltfError> {
    let materials = limits::Budget::new("materials", limit).try_collect(
        document.materials().len(),
        document.materials().enumerate().map(|(index, material)| {
            materials::load(document, &material, precision.get(index), textures)
        }),
    )?;
    let fallback = implicit_material(document)
        .map(|material| materials::load(document, &material, None, textures))
        .transpose()?;
    Ok((materials, fallback))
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
