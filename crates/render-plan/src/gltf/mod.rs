//! CPU loading for self-contained glTF 2.0 assets.

mod extensions;
mod geometry;
mod images;
mod materials;
mod nodes;
#[cfg(test)]
mod tests;

use std::path::Path;

use glam::{Mat4, Vec3};
use thiserror::Error;

use crate::{SceneMesh, SceneTexture, SceneValidationError};

pub use extensions::{
    GltfClearcoat, GltfMaterialExtensions, GltfSheen, GltfSpecular, GltfTransmission,
};
pub use materials::{
    GltfAlphaMode, GltfMaterial, GltfSampler, GltfTextureBinding, GltfTextureTransform,
};

#[derive(Debug, Error)]
pub enum GltfError {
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
}

#[derive(Clone, Debug)]
pub struct GltfAsset {
    nodes: Vec<GltfNode>,
    worlds: Vec<Mat4>,
    meshes: Vec<GltfMesh>,
    materials: Vec<GltfMaterial>,
    default_material: Option<GltfMaterial>,
    textures: Vec<SceneTexture>,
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
    pub uv1: Option<Box<[[f32; 2]]>>,
    pub colors: Option<Box<[[f32; 4]]>>,
    pub material: Option<usize>,
    /// Minimum and maximum positions in the selected coordinate space.
    pub bounds: ([f32; 3], [f32; 3]),
}

pub fn load_glb(bytes: &[u8], options: GltfOptions) -> Result<GltfAsset, GltfError> {
    let gltf = gltf::Gltf::from_slice_without_validation(bytes)?;
    let document = validate_document(gltf.document)?;
    let blob = gltf.blob.as_deref().unwrap_or_default();
    validate_buffers(&document, blob)?;
    let (nodes, worlds) = nodes::load(&document, options.space)?;
    let meshes = document
        .meshes()
        .map(|mesh| geometry::load(&mesh, blob, options.space))
        .collect::<Result<Vec<_>, _>>()?;
    let mut textures = images::Textures::new(blob);
    let materials = document
        .materials()
        .map(|material| materials::load(&document, &material, &mut textures))
        .collect::<Result<_, _>>()?;
    let default_material = document
        .meshes()
        .flat_map(|mesh| mesh.primitives())
        .map(|primitive| primitive.material())
        .find(|material| material.index().is_none())
        .map(|material| materials::load(&document, &material, &mut textures))
        .transpose()?;
    textures.finish_unused(&document)?;
    Ok(GltfAsset {
        nodes,
        worlds,
        meshes,
        materials,
        default_material,
        textures: textures.table,
    })
}

fn validate_document(document: gltf::Document) -> Result<gltf::Document, GltfError> {
    for name in document.extensions_used() {
        if matches!(
            name,
            "KHR_draco_mesh_compression" | "KHR_texture_basisu" | "EXT_meshopt_compression"
        ) {
            return Err(GltfError::unsupported(name));
        }
    }
    let mut root = document.into_json();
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
    root.extensions_required.clear();
    Ok(gltf::Document::from_json(root)?)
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
        let view = accessor
            .view()
            .ok_or(GltfError::unsupported("accessor without a buffer view"))?;
        let stride = view.stride().unwrap_or(accessor.size());
        let end = accessor
            .count()
            .checked_sub(1)
            .and_then(|n| n.checked_mul(stride))
            .and_then(|n| n.checked_add(accessor.offset()))
            .and_then(|n| n.checked_add(accessor.size()));
        if stride < accessor.size() || end.is_none_or(|end| end > view.length()) {
            return Err(GltfError::invalid(
                "accessor exceeds its buffer view or has an invalid stride",
            ));
        }
    }
    Ok(())
}

pub fn load_glb_path(path: impl AsRef<Path>, options: GltfOptions) -> Result<GltfAsset, GltfError> {
    load_glb(&std::fs::read(path)?, options)
}

impl GltfAsset {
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
