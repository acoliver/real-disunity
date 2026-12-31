use glam::Mat4;

use crate::{SceneMesh, SceneTexture};

use super::{
    FrameScope, GltfAsset, GltfAssetParts, GltfCamera, GltfLight, GltfMaterial, GltfMesh, GltfNode,
    GltfPrimitive, GltfScene, GltfSpace, GltfUndecodedTexture, select_uv,
};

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
    /// [`GltfImages::Undecoded`](super::GltfImages::Undecoded), when texture handles index this table.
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
