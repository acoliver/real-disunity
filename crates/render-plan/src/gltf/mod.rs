//! CPU loading for self-contained glTF 2.0 assets.

mod container;
mod extensions;
mod geometry;
mod image_headers;
mod images;
mod jpeg_header;
mod json_scan;
mod limits;
mod material_factors;
mod materials;
mod metadata;
mod nodes;
mod png_inflate;
mod png_stream;
mod shapes;
mod stock;
mod stock_frames;
mod stock_losses;
mod tangents;
#[cfg(test)]
mod tests;
mod validation;

use std::{collections::BTreeMap, fs::File, io::Read, path::Path};

use glam::{Mat4, Vec3};
use thiserror::Error;

use crate::{SceneMesh, SceneTexture, SceneValidationError, TextureHandle};

pub use extensions::{
    GltfClearcoat, GltfMaterialExtensions, GltfSheen, GltfSpecular, GltfTransmission,
};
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
}

#[derive(Clone, Debug)]
pub struct GltfAsset {
    json_item_count: usize,
    space: GltfSpace,
    required_extensions: Vec<String>,
    white_texture: Option<TextureHandle>,
    nodes: Vec<GltfNode>,
    worlds: Vec<Mat4>,
    scenes: Vec<GltfScene>,
    default_scene: Option<usize>,
    traversal: SceneTraversal,
    meshes: Vec<GltfMesh>,
    materials: Vec<GltfMaterial>,
    default_material: Option<GltfMaterial>,
    textures: Vec<SceneTexture>,
}

/// Owned asset tables. `worlds` is indexed by node, and texture handles index `textures`.
#[derive(Debug)]
pub struct GltfAssetParts {
    pub space: GltfSpace,
    nodes: Vec<GltfNode>,
    worlds: Vec<Mat4>,
    scenes: Vec<GltfScene>,
    default_scene: Option<usize>,
    traversal: SceneTraversal,
    required_extensions: Vec<String>,
    pub meshes: Vec<GltfMesh>,
    pub materials: Vec<GltfMaterial>,
    pub default_material: Option<GltfMaterial>,
    /// Opaque white albedo for stock materials without a base colour texture.
    pub white_texture: Option<TextureHandle>,
    pub textures: Vec<SceneTexture>,
}

#[derive(Clone, Debug)]
pub struct GltfNode {
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub local_transform: Mat4,
    pub mesh: Option<usize>,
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
    check_input_size(bytes.len() as u64, options.limits)?;
    let (json, blob) = container::parse(bytes)?;
    limits::check_limit("JSON bytes", json.len(), options.limits.max_json_bytes)?;
    let json_item_count = json_scan::scan(json, options.limits)?.finish(json)?;
    let mut json = serde_json::from_slice(json).map_err(gltf::Error::Deserialize)?;
    // Report an unsupported version before validating glTF 2.0 shapes.
    validation::preflight(&json)?;
    shapes::validate(&json, options.limits)?;
    // Capture the mask and normal-scale factors after the cutoff-boundary
    // rewrite (which keeps the meaning of a boundary value) and before the
    // typed parse narrows them to f32: the stock checks compare the exact f64
    // the parser produced.
    let precision = material_factors::capture_precision(&json);
    metadata::preflight(&json)?;
    metadata::strip_custom_attributes(&mut json);
    material_factors::preserve_cutoff_boundaries(&mut json);
    let root =
        serde_json::from_value::<gltf::json::Root>(json).map_err(gltf::Error::Deserialize)?;
    extensions::validate_required(&root.extensions_required)?;
    let document = validate_document(root, options.limits)?;
    validate_buffers(&document, blob)?;
    let node_tables = nodes::load(&document, options.space, options.limits)?;
    let scenes = nodes::scenes(&document, &node_tables.nodes, options.limits)?;
    let default_scene = document
        .as_json()
        .scene
        .as_ref()
        .map(gltf::json::Index::value);
    let mut textures = images::Textures::new(&document, blob, options.limits);
    let materials = limits::Budget::new("materials", options.limits.max_materials).try_collect(
        document.materials().len(),
        document.materials().enumerate().map(|(index, material)| {
            materials::load(
                &document,
                &material,
                precision.get(index).copied(),
                &mut textures,
            )
        }),
    )?;
    let default_material = document
        .meshes()
        .flat_map(|mesh| mesh.primitives())
        .map(|primitive| primitive.material())
        .find(|material| material.index().is_none())
        .map(|material| materials::load(&document, &material, None, &mut textures))
        .transpose()?;
    let mut budget = limits::GeometryBudget::new(options.limits);
    let meshes = limits::Budget::new("meshes", options.limits.max_meshes).try_collect(
        document.meshes().len(),
        document.meshes().map(|mesh| {
            geometry::load(
                &mesh,
                blob,
                &mut budget,
                &materials,
                default_material.as_ref(),
                options,
            )
        }),
    )?;
    textures.finish_unused()?;
    let white_texture = materials
        .iter()
        .chain(&default_material)
        .any(|material| material.base_color.is_none())
        .then(|| textures.white())
        .transpose()?;
    let textures = textures.table;
    Ok(GltfAsset {
        json_item_count,
        space: options.space,
        required_extensions: document.into_json().extensions_required,
        white_texture,
        nodes: node_tables.nodes,
        worlds: node_tables.worlds,
        traversal: SceneTraversal {
            order: node_tables.order,
            root_ranges: node_tables.root_ranges,
        },
        scenes,
        default_scene,
        meshes,
        materials,
        default_material,
        textures,
    })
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
    if root
        .accessors
        .iter()
        .any(|accessor| accessor.sparse.is_some())
    {
        return Err(GltfError::unsupported("sparse accessors"));
    }
    validation::validate(&root, limits)?;
    Ok(gltf::Document::from_json_without_validation(root))
}

fn validate_buffers(document: &gltf::Document, blob: &[u8]) -> Result<(), GltfError> {
    for buffer in document.buffers() {
        if let gltf::buffer::Source::Uri(_) = buffer.source() {
            return Err(GltfError::unsupported("URI buffers"));
        }
        if buffer.length() > blob.len() || blob.len() - buffer.length() > 3 {
            return Err(GltfError::invalid(
                "BIN chunk does not match its buffer declaration",
            ));
        }
    }
    for view in document.views() {
        if view
            .offset()
            .checked_add(view.length())
            .is_none_or(|end| end > view.buffer().length())
        {
            return Err(GltfError::invalid("buffer view exceeds its buffer"));
        }
    }
    for accessor in document.accessors() {
        validate_accessor(&accessor)?;
    }
    Ok(())
}

fn validate_accessor(accessor: &gltf::Accessor<'_>) -> Result<(), GltfError> {
    use gltf::accessor::Dimensions;
    let view = accessor
        .view()
        .ok_or(GltfError::unsupported("accessor without a buffer view"))?;
    let component = accessor.data_type().size();
    let matrix_order: usize = match accessor.dimensions() {
        Dimensions::Mat2 => 2,
        Dimensions::Mat3 => 3,
        Dimensions::Mat4 => 4,
        _ => 0,
    };
    let element_size = if matrix_order == 0 {
        accessor.size()
    } else {
        matrix_order * (matrix_order * component).next_multiple_of(4)
    };
    let absolute_offset = view.offset().checked_add(accessor.offset());
    let alignment = if matrix_order == 0 { component } else { 4 };
    if !accessor.offset().is_multiple_of(component)
        || absolute_offset.is_none_or(|offset| !offset.is_multiple_of(alignment))
    {
        return Err(GltfError::invalid("invalid accessor alignment"));
    }
    let stride = view.stride().unwrap_or(element_size);
    if stride < element_size || !stride.is_multiple_of(alignment) {
        return Err(GltfError::invalid("invalid accessor stride"));
    }
    let end = accessor
        .count()
        .checked_sub(1)
        .and_then(|n| n.checked_mul(stride))
        .and_then(|n| n.checked_add(accessor.offset()))
        .and_then(|n| n.checked_add(element_size));
    if end.is_none_or(|end| end > view.length()) {
        return Err(GltfError::invalid(
            "accessor exceeds its buffer view or is empty",
        ));
    }
    Ok(())
}

fn check_input_size(length: u64, limits: GltfLimits) -> Result<(), GltfError> {
    if length > limits.max_input_bytes as u64 {
        return Err(GltfError::Limit {
            resource: limits::INPUT_BYTES,
            limit: limits.max_input_bytes,
        });
    }
    Ok(())
}

pub fn load_glb_path(path: impl AsRef<Path>, options: GltfOptions) -> Result<GltfAsset, GltfError> {
    limits::check_json_ceilings(options.limits)?;
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    check_input_size(length, options.limits)?;
    let budget = limits::Budget::new(limits::INPUT_BYTES, options.limits.max_input_bytes);
    let mut bytes = budget.capacity(usize::try_from(length).map_err(|_| budget.error())?)?;
    let mut chunk = [0; 8192];
    loop {
        let read = match file.read(&mut chunk) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if read == 0 {
            break;
        }
        let total = bytes
            .len()
            .checked_add(read)
            .ok_or_else(|| budget.error())?;
        check_input_size(total as u64, options.limits)?;
        budget.reserve(&mut bytes, read)?;
        bytes.extend_from_slice(
            chunk
                .get(..read)
                .ok_or_else(|| GltfError::invalid("invalid file read count"))?,
        );
    }
    load_glb(&bytes, options)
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
            worlds: self.worlds,
            scenes: self.scenes,
            default_scene: self.default_scene,
            traversal: self.traversal,
            required_extensions: self.required_extensions,
            meshes: self.meshes,
            materials: self.materials,
            default_material: self.default_material,
            white_texture: self.white_texture,
            textures: self.textures,
        }
    }

    /// Extension names declared in the GLB `extensionsRequired` list.
    pub fn required_extensions(&self) -> &[String] {
        &self.required_extensions
    }

    pub fn nodes(&self) -> &[GltfNode] {
        &self.nodes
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

    /// Mesh instances from all nodes, including nodes outside every scene.
    pub fn instances(&self) -> impl Iterator<Item = (Mat4, &GltfPrimitive, &GltfMaterial)> {
        self.instances_at(0..self.nodes.len())
    }

    fn instances_at(
        &self,
        nodes: impl Iterator<Item = usize>,
    ) -> impl Iterator<Item = (Mat4, &GltfPrimitive, &GltfMaterial)> {
        nodes.flat_map(move |index| {
            let node = self.nodes.get(index).expect("validated node table");
            let world = self
                .worlds
                .get(index)
                .copied()
                .expect("validated world table");
            node.mesh.into_iter().flat_map(move |index| {
                self.meshes
                    .get(index)
                    .expect("validated mesh reference")
                    .primitives
                    .iter()
                    .map(move |primitive| {
                        (
                            world,
                            primitive,
                            self.material(primitive.material)
                                .expect("validated material reference"),
                        )
                    })
            })
        })
    }
}

#[derive(Clone, Debug)]
struct SceneTraversal {
    order: Vec<usize>,
    root_ranges: Vec<std::ops::Range<usize>>,
}

impl SceneTraversal {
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

    /// The node table in file order.
    pub fn nodes(&self) -> &[GltfNode] {
        &self.nodes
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

    /// Node indices in the authored scene's root and depth-first child order, including nodes without a mesh.
    pub fn scene_nodes(&self, scene: usize) -> Option<impl Iterator<Item = usize> + '_> {
        Some(self.traversal.nodes(self.scenes.get(scene)?))
    }
}
