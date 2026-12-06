use std::path::Path;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum GltfError {
    #[error("invalid glTF: {0}")]
    Parse(String),
    #[error("unsupported glTF feature: {0}")]
    Unsupported(&'static str),
    #[error("glTF accessor is missing required data: {0}")]
    Missing(&'static str),
    #[error("glTF data is invalid: {0}")]
    Invalid(String),
    #[error("could not read glTF file: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GltfSpace {
    Authored,
    EngineScene,
}

#[derive(Clone, Copy, Debug)]
pub struct GltfOptions {
    pub space: GltfSpace,
}

impl Default for GltfOptions {
    fn default() -> Self {
        Self { space: GltfSpace::Authored }
    }
}

#[derive(Clone, Debug)]
pub struct GltfAsset {
    pub nodes: Vec<GltfNode>,
    pub meshes: Vec<GltfMesh>,
    pub texture_count: usize,
}

#[derive(Clone, Debug)]
pub struct GltfNode {
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub local_transform: glam::Mat4,
    pub mesh: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct GltfMesh {
    pub name: Option<String>,
    pub primitives: Vec<GltfPrimitive>,
}

#[derive(Clone, Debug)]
pub struct GltfPrimitive {
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub material: Option<usize>,
}

pub fn load_glb(bytes: &[u8], options: GltfOptions) -> Result<GltfAsset, GltfError> {
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|error| GltfError::Parse(error.to_string()))?;
    for extension in gltf.document.extensions_used() {
        let name = extension;
        if matches!(name, "KHR_draco_mesh_compression" | "KHR_texture_basisu" | "EXT_meshopt_compression") {
            return Err(GltfError::Unsupported(match name {
                "KHR_draco_mesh_compression" => "Draco compression",
                "KHR_texture_basisu" => "KTX2 texture compression",
                _ => "meshopt compression",
            }));
        }
    }
    if gltf.document.skins().next().is_some() {
        return Err(GltfError::Unsupported("skins"));
    }
    if gltf.document.animations().next().is_some() {
        return Err(GltfError::Unsupported("animations"));
    }
    if gltf.document.accessors().any(|accessor| accessor.sparse().is_some()) {
        return Err(GltfError::Unsupported("sparse accessors"));
    }
    let blob = gltf.blob.as_deref();
    let mut parents = vec![None; gltf.document.nodes().len()];
    for node in gltf.document.nodes() {
        for child in node.children() {
            parents[child.index()] = Some(node.index());
        }
    }
    let nodes = gltf.document.nodes().map(|node| GltfNode {
        name: node.name().map(str::to_owned),
        parent: parents[node.index()],
        local_transform: node_transform(node.transform().matrix(), options.space),
        mesh: node.mesh().map(|mesh| mesh.index()),
    }).collect();
    let meshes = gltf.document.meshes().map(|mesh| {
        let primitives = mesh.primitives().map(|primitive| {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                return Err(GltfError::Unsupported("non-triangle primitive mode"));
            }
            let reader = primitive.reader(|buffer| match buffer.source() {
                gltf::buffer::Source::Bin => blob,
                gltf::buffer::Source::Uri(_) => None,
            });
            let mut positions: Vec<[f32; 3]> = reader.read_positions().ok_or(GltfError::Missing("POSITION"))?.collect();
            let indices = reader.read_indices().map(|values| values.into_u32().collect()).unwrap_or_else(|| (0..positions.len() as u32).collect());
            if options.space == GltfSpace::EngineScene {
                for position in &mut positions {

                    *position = [position[0] * 1000.0, -position[2] * 1000.0, position[1] * 1000.0];
                }
            }
            Ok(GltfPrimitive { positions, indices, material: primitive.material().index() })
        }).collect::<Result<Vec<_>, GltfError>>()?;
        Ok(GltfMesh { name: mesh.name().map(str::to_owned), primitives })
    }).collect::<Result<Vec<_>, GltfError>>()?;
    let texture_count = gltf.document.textures().count();
    Ok(GltfAsset { nodes, meshes, texture_count })
}

fn node_transform(columns: [[f32; 4]; 4], space: GltfSpace) -> glam::Mat4 {
    let matrix = glam::Mat4::from_cols_array_2d(&columns);
    match space {
        GltfSpace::Authored => matrix,
        GltfSpace::EngineScene => {
            let basis = glam::Mat4::from_cols_array(&[
                1.0, 0.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0,
                0.0, -1.0, 0.0, 0.0,
                0.0, 0.0, 0.0, 1.0,
            ]);
            let mut converted = basis * matrix * basis.inverse();
            converted.w_axis = basis.transform_vector3(matrix.w_axis.truncate()).extend(1.0);
            converted.w_axis.x *= 1000.0;
            converted.w_axis.y *= 1000.0;
            converted.w_axis.z *= 1000.0;
            converted
        }
    }
}

pub fn load_glb_path(path: impl AsRef<Path>, options: GltfOptions) -> Result<GltfAsset, GltfError> {
    load_glb(&std::fs::read(path)?, options)
}

impl GltfAsset {
    pub fn node_named(&self, name: &str) -> Option<(usize, &GltfNode)> {
        self.nodes.iter().enumerate().find(|(_, node)| node.name.as_deref() == Some(name))
    }

    pub fn mesh_named(&self, name: &str) -> Option<(usize, &GltfMesh)> {
        self.meshes.iter().enumerate().find(|(_, mesh)| mesh.name.as_deref() == Some(name))
    }

    pub fn world_transform(&self, node_index: usize) -> Option<glam::Mat4> {
        let node = self.nodes.get(node_index)?;
        let mut transform = node.local_transform;
        let mut parent = node.parent;
        while let Some(index) = parent {
            let ancestor = self.nodes.get(index)?;
            transform = ancestor.local_transform * transform;
            parent = ancestor.parent;
        }
        Some(transform)
    }

    pub fn instances(&self) -> impl Iterator<Item = (glam::Mat4, &GltfPrimitive, Option<usize>)> {
        self.nodes.iter().enumerate().flat_map(move |(index, node)| {
            let transform = self.world_transform(index).unwrap_or(glam::Mat4::IDENTITY);
            node.mesh.into_iter().flat_map(move |mesh_index| {
                self.meshes.get(mesh_index).into_iter().flat_map(move |mesh| {
                    mesh.primitives.iter().map(move |primitive| (transform, primitive, primitive.material))
                })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle_glb() -> Vec<u8> {
        let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let binary: Vec<u8> = positions.into_iter().flat_map(f32::to_le_bytes).collect();
        let json = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#;
        let json_len = (json.len() + 3) & !3;
        let bin_len = (binary.len() + 3) & !3;
        let total = 12 + 8 + json_len + 8 + bin_len;
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(&0x4654_6c67_u32.to_le_bytes());
        glb.extend_from_slice(&2_u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_len as u32).to_le_bytes());
        glb.extend_from_slice(&0x4e4f_534a_u32.to_le_bytes());
        glb.extend_from_slice(json);
        glb.resize(glb.len() + json_len - json.len(), b' ');
        glb.extend_from_slice(&(bin_len as u32).to_le_bytes());
        glb.extend_from_slice(&0x004e_4942_u32.to_le_bytes());
        glb.extend_from_slice(&binary);
        glb.resize(total, 0);
        glb
    }

    #[test]
    fn loads_triangle_from_embedded_glb() {
        let asset = load_glb(&triangle_glb(), GltfOptions::default()).expect("triangle GLB loads");
        assert_eq!(asset.meshes.len(), 1);
        assert_eq!(asset.meshes[0].primitives[0].positions.len(), 3);
        assert_eq!(asset.nodes[0].mesh, Some(0));
    }

    #[test]
    fn engine_space_maps_glb_up_to_engine_up_and_preserves_winding() {
        let asset = load_glb(&triangle_glb(), GltfOptions { space: GltfSpace::EngineScene }).expect("triangle loads");
        let primitive = &asset.meshes[0].primitives[0];
        assert_eq!(primitive.positions[2], [0.0, 0.0, 1000.0]);
        assert_eq!(primitive.indices, [0, 1, 2]);
    }
}
