//! CPU loading for self-contained glTF 2.0 assets.

mod container;
mod extensions;
mod geometry;
mod image_headers;
mod images;
mod json_scan;
mod limits;
mod materials;
mod metadata;
mod nodes;
mod png_stream;
mod shapes;
mod stock;
mod tangents;
#[cfg(test)]
mod tests;
mod validation;

use std::{collections::BTreeMap, fs::File, io::Read, path::Path, sync::Arc};

use glam::{Mat4, Vec3};
use thiserror::Error;

use crate::{SceneMesh, SceneTexture, SceneValidationError, TextureHandle};

pub use extensions::{
    GltfClearcoat, GltfMaterialExtensions, GltfSheen, GltfSpecular, GltfTransmission,
};
pub use limits::{
    DEFAULT_MAX_INDICES, DEFAULT_MAX_INPUT_BYTES, DEFAULT_MAX_TEXTURE_BYTES, DEFAULT_MAX_VERTICES,
    GltfLimits,
};
pub use materials::{
    GltfAlphaMode, GltfMaterial, GltfSampler, GltfTextureBinding, GltfTextureTransform,
};

pub use stock::StockConversionError;

#[derive(Debug, Error)]
pub enum GltfError {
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
    #[error("glTF data cannot be represented in the scene: {0}")]
    Scene(#[from] SceneValidationError),
    #[error("could not decode glTF image {index}: {reason}")]
    Image { index: usize, reason: String },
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
    space: GltfSpace,
    required_extensions: Arc<[String]>,
    white_texture: Option<TextureHandle>,
    nodes: Vec<GltfNode>,
    worlds: Vec<Mat4>,
    meshes: Vec<GltfMesh>,
    materials: Vec<GltfMaterial>,
    default_material: Option<GltfMaterial>,
    textures: Vec<SceneTexture>,
}

/// Owned asset tables. `worlds` is indexed by node, and texture handles index `textures`.
#[derive(Debug)]
pub struct GltfAssetParts {
    pub space: GltfSpace,
    pub nodes: Vec<GltfNode>,
    pub worlds: Vec<Mat4>,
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

#[derive(Clone, Debug)]
pub struct GltfMesh {
    pub name: Option<String>,
    pub primitives: Vec<GltfPrimitive>,
}

#[derive(Clone, Debug)]
pub struct GltfPrimitive {
    /// Scene vertices always store whole millimetres, in the selected axis basis.
    pub mesh: SceneMesh,
    /// Full-precision positions in the selected coordinate space.
    pub positions: Box<[[f32; 3]]>,
    pub uv0: Option<Box<[[f32; 2]]>>,
    pub uv1: Option<Box<[[f32; 2]]>>,
    extra_uvs: BTreeMap<u32, Box<[[f32; 2]]>>,
    pub colors: Option<Box<[[f32; 4]]>>,
    pub material: Option<usize>,
    /// Minimum and maximum positions in the selected coordinate space.
    pub bounds: ([f32; 3], [f32; 3]),
    authored_tangents: bool,
    required_extensions: Arc<[String]>,
}

pub fn load_glb(bytes: &[u8], options: GltfOptions) -> Result<GltfAsset, GltfError> {
    check_input_size(bytes.len() as u64, options.limits)?;
    let (json, blob) = container::parse(bytes)?;
    limits::check_limit("JSON bytes", json.len(), options.limits.max_json_bytes)?;
    json_scan::scan(json, options.limits)?;
    let json = serde_json::from_slice(json).map_err(gltf::Error::Deserialize)?;
    shapes::validate(&json, options.limits)?;
    metadata::preflight(&json)?;
    let root = serde_json::from_value(json).map_err(gltf::Error::Deserialize)?;
    let document = validate_document(root, options.limits)?;
    validate_buffers(&document, blob)?;
    let (nodes, worlds) = nodes::load(&document, options.space)?;
    let mut textures = images::Textures::new(&document, blob, options.limits);
    let materials = limits::Budget::new("materials", options.limits.max_materials).try_collect(
        document.materials().len(),
        document
            .materials()
            .map(|material| materials::load(&document, &material, &mut textures)),
    )?;
    let default_material = document
        .meshes()
        .flat_map(|mesh| mesh.primitives())
        .map(|primitive| primitive.material())
        .find(|material| material.index().is_none())
        .map(|material| materials::load(&document, &material, &mut textures))
        .transpose()?;
    let required_extensions = Arc::from(document.as_json().extensions_required.as_slice());
    let mut budget = limits::GeometryBudget::new(options.limits);
    let meshes = limits::Budget::new("meshes", options.limits.max_meshes).try_collect(
        document.meshes().len(),
        document.meshes().map(|mesh| {
            geometry::load(
                &mesh,
                blob,
                options.space,
                &mut budget,
                &materials,
                default_material.as_ref(),
                &required_extensions,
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
    Ok(GltfAsset {
        space: options.space,
        required_extensions,
        white_texture,
        nodes,
        worlds,
        meshes,
        materials,
        default_material,
        textures: textures.table,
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
    if root.asset.version != "2.0"
        || root
            .asset
            .min_version
            .as_deref()
            .is_some_and(|v| v != "2.0")
    {
        return Err(GltfError::unsupported("glTF version other than 2.0"));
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
    // Validate the document with the upstream types after checking our extension set.
    for name in &root.extensions_required {
        if !matches!(
            name.as_str(),
            "KHR_texture_transform"
                | "KHR_materials_clearcoat"
                | "KHR_materials_sheen"
                | "KHR_materials_emissive_strength"
                | "KHR_materials_specular"
                | "KHR_materials_ior"
                | "KHR_materials_transmission"
        ) {
            return Err(GltfError::unsupported(name));
        }
    }
    validation::validate(&root, limits)?;
    Ok(gltf::Document::from_json_without_validation(root))
}

fn validate_buffers(document: &gltf::Document, blob: &[u8]) -> Result<(), GltfError> {
    for buffer in document.buffers() {
        if let gltf::buffer::Source::Uri(_) = buffer.source() {
            return Err(GltfError::unsupported("URI buffers"));
        }
        if buffer.index() != 0 || buffer.length() > blob.len() || blob.len() - buffer.length() > 3 {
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
    /// Full-precision source UVs. Sets above one are retained if a material references them.
    pub fn uv_set(&self, set: u32) -> Option<&[[f32; 2]]> {
        select_uv(set, self.uv0.as_ref(), self.uv1.as_ref(), &self.extra_uvs)
    }
}

impl GltfAsset {
    pub fn space(&self) -> GltfSpace {
        self.space
    }

    pub fn into_parts(self) -> GltfAssetParts {
        GltfAssetParts {
            space: self.space,
            nodes: self.nodes,
            worlds: self.worlds,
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

    pub fn instances(&self) -> impl Iterator<Item = (Mat4, &GltfPrimitive, &GltfMaterial)> {
        self.nodes
            .iter()
            .zip(self.worlds.iter().copied())
            .flat_map(move |(node, world)| {
                node.mesh.into_iter().flat_map(move |index| {
                    self.meshes[index].primitives.iter().map(move |primitive| {
                        (
                            world,
                            primitive,
                            self.material(primitive.material)
                                .expect("primitive has a validated material"),
                        )
                    })
                })
            })
    }
}
