//! The skeleton of a skinned renderer that names no bones.
//!
//! Old World stores many skinned units as a prefab whose renderer has an empty `bones` array. The
//! mesh lists the name hash of each of its bones, and the `Avatar` of the unit's `Animator` maps
//! those hashes to the bones' paths, parents and default poses. The planner adds that skeleton as
//! plan objects under the animator's object, reusing a child that already has a bone's name,
//! and the renderer names them as its bones like any other bones. Once planned, the loader, the
//! world and the draw treat these bones as they treat the bones of a prefab that stores them.
//!
//! The objects follow the planner's own, in the avatar's node order, so every parent precedes
//! its children. An animator's skeleton is added once, however many renderers draw on it.

use std::collections::BTreeMap;

use worldrunner_unity_serialized::{
    ClassId,
    animator::Animator,
    avatar::{Avatar, AvatarNode},
    mesh::Mesh,
    object::PPtr,
};

use super::{PlanSource, PlayerPlanner};
use crate::{PlayerError, plan::PlanObject};

/// The skeletons the planner has added, one per animator object.
#[derive(Default)]
pub(super) struct Skeletons {
    /// By the index of an animator's object: the object index of each avatar node by id, or why
    /// the avatar gave none.
    built: BTreeMap<usize, Result<BTreeMap<u32, usize>, String>>,
    /// The objects added, which come after the planner's own.
    pub(super) objects: Vec<PlanObject>,
}

/// The objects a skinned renderer names as its bones and root bone.
pub(super) struct SkeletonBones {
    pub(super) bones: Vec<Option<usize>>,
    pub(super) root_bone: Option<usize>,
}

/// The name hash of each bone of a mesh's skin and of its root bone.
struct SkinHashes {
    bones: Vec<u32>,
    root: u32,
}

impl PlayerPlanner<'_> {
    /// The bones of the renderer on object `object` that name its mesh's bone hashes, taken from
    /// the avatar of the nearest animator that names one. `None` when there is nothing to take
    /// them from, which is listed unless the mesh has no bones.
    ///
    /// # Errors
    /// Fails when a file cannot be read or an animator does not decode.
    pub(super) fn skeleton_bones(
        &mut self,
        src: &mut impl PlanSource,
        owner: &str,
        mesh: PPtr,
        object: usize,
    ) -> Result<Option<SkeletonBones>, PlayerError> {
        let Some(hashes) = self.skin_hashes(src, owner, mesh)? else {
            return Ok(None);
        };
        let Some((animator, avatar)) = self.nearest_avatar(src, object)? else {
            self.differences.push(format!(
                "{owner}: SkinnedMeshRenderer has no bones and no animator avatar to take them from"
            ));
            return Ok(None);
        };
        if !self.skeletons.built.contains_key(&animator) {
            let built = self.build_skeleton(src, animator, avatar);
            self.skeletons.built.insert(animator, built);
        }
        let nodes = match &self.skeletons.built[&animator] {
            Ok(nodes) => nodes.clone(),
            Err(why) => {
                let name = &self.objects[animator].game_object.name;
                self.differences.push(format!(
                    "{owner}: SkinnedMeshRenderer avatar of {name} does not decode: {why}"
                ));
                return Ok(None);
            }
        };
        let mut missing = |what: String, hash: u32| {
            let found = nodes.get(&hash).copied();
            if found.is_none() {
                self.differences.push(format!(
                    "{owner}: SkinnedMeshRenderer {what} is not a node of the animator's avatar"
                ));
            }
            found
        };
        let bones = (hashes.bones.iter().enumerate())
            .map(|(slot, &hash)| missing(format!("bone {slot}"), hash))
            .collect();
        let root_bone = missing("root bone".to_owned(), hashes.root);
        Ok(Some(SkeletonBones { bones, root_bone }))
    }

    /// The bone name hashes of the skin of `mesh`; `None` for no mesh, a mesh with no skin, and
    /// a mesh that does not decode, which is listed.
    fn skin_hashes(
        &mut self,
        src: &mut impl PlanSource,
        owner: &str,
        mesh: PPtr,
    ) -> Result<Option<SkinHashes>, PlayerError> {
        if mesh.is_null() {
            return Ok(None);
        }
        let file = src.files().referenced_file(&self.path, mesh)?;
        if crate::player_primitives::primitive_mesh(&(file.clone(), mesh.path_id)).is_some() {
            return Ok(None);
        }
        match src.files().open_path(&file)?.decode::<Mesh>(mesh.path_id) {
            Ok(mesh) if mesh.skin.bone_name_hashes.is_empty() => Ok(None),
            Ok(mesh) => Ok(Some(SkinHashes {
                bones: mesh.skin.bone_name_hashes,
                root: mesh.skin.root_bone_name_hash,
            })),
            Err(why) => {
                self.differences.push(format!(
                    "{owner}: SkinnedMeshRenderer mesh does not decode: {why}"
                ));
                Ok(None)
            }
        }
    }

    /// The index of the nearest object at or above `object` that holds an animator naming an
    /// avatar, and that avatar.
    fn nearest_avatar(
        &mut self,
        src: &mut impl PlanSource,
        object: usize,
    ) -> Result<Option<(usize, PPtr)>, PlayerError> {
        let mut at = Some(object);
        while let Some(index) = at {
            for component in self.objects[index].game_object.components.clone() {
                let file = src.files().local(&self.path, component)?;
                let class = file.file.object(component.path_id).map(|o| o.class_id);
                if class != Some(ClassId::ANIMATOR) {
                    continue;
                }
                let animator: Animator = file.decode(component.path_id)?;
                if !animator.avatar.is_null() {
                    return Ok(Some((index, animator.avatar)));
                }
            }
            at = self.objects[index].parent;
        }
        Ok(None)
    }

    /// Adds the skeleton of `avatar` under the object `animator`, and gives the object index of
    /// each node by id; or says why the avatar gave none.
    fn build_skeleton(
        &mut self,
        src: &mut impl PlanSource,
        animator: usize,
        avatar: PPtr,
    ) -> Result<BTreeMap<u32, usize>, String> {
        let file = src
            .files()
            .referenced_file(&self.path, avatar)
            .map_err(|why| why.to_string())?;
        let avatar: Avatar = (src.files().open_path(&file))
            .and_then(|open| open.decode(avatar.path_id))
            .map_err(|why| why.to_string())?;
        let mut object_of = Vec::with_capacity(avatar.nodes.len());
        let mut by_id = BTreeMap::new();
        for node in &avatar.nodes {
            let object = match node.parent {
                Some(parent) => self.skeleton_object(animator, object_of[parent], node),
                None => animator,
            };
            object_of.push(object);
            by_id.insert(node.id, object);
        }
        Ok(by_id)
    }

    /// The object of `node` under the object `parent`: a child of `parent` with the node's name
    /// when the prefab has one, and otherwise a new object with the node's default pose.
    fn skeleton_object(&mut self, animator: usize, parent: usize, node: &AvatarNode) -> usize {
        let name = node.path.rsplit('/').next().unwrap_or_default();
        let existing = (self.objects.iter())
            .position(|o| o.parent == Some(parent) && o.game_object.name == name);
        if let Some(existing) = existing {
            return existing;
        }
        let index = self.objects.len() + self.skeletons.objects.len();
        self.skeletons.objects.push(PlanObject {
            name: name.to_owned(),
            tag: "Untagged".to_owned(),
            layer: self.objects[animator].game_object.layer.into(),
            active: true,
            parent: Some(parent),
            template: self.template,
            position: node.pose.translation.map(f64::from),
            rotation: node.pose.rotation.map(f64::from),
            scale: node.pose.scale.map(f64::from),
            rect: None,
            components: Vec::new(),
        });
        index
    }
}
