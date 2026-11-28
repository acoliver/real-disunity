//! The layout of `Avatar` assets: the skeleton of a rig.
//!
//! An avatar names the bones of a rig as a tree of nodes. Node 0 is the object that carries the
//! `Animator`; every other node is a descendant of it, stored after its parent. Each node has an
//! id, the hash of its path from node 0, and the table at the end of the object maps every id to
//! that path. A mesh names its bones by these ids, so no hash function is needed to find a bone.
//!
//! Old World's 115 avatars are generic rigs, and one layout reads each to its last byte: the
//! name, a size, the skeleton, the skeleton pose and the default pose, the node ids once more in
//! an order of their own, a human block that generic rigs leave empty, a root motion block, the
//! table and the human description, which is empty too. A humanoid skeleton lists axes that this
//! reader does not decode, so it is refused.

use std::collections::BTreeMap;

use crate::{
    ClassId, SerializedError,
    object::{Layout, ObjectReader},
};

/// A local transform: translation, rotation as x, y, z, w, and scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

/// A bone of the skeleton.
#[derive(Clone, Debug, PartialEq)]
pub struct AvatarNode {
    /// The index of the parent node, always lower than this node's own; `None` for node 0.
    pub parent: Option<usize>,
    /// The id a mesh's bone name hashes are compared with.
    pub id: u32,
    /// The path from node 0, with the names of the nodes in between joined by `/`; empty for
    /// node 0.
    pub path: String,
    /// The default local pose.
    pub pose: Pose,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Avatar {
    pub name: String,
    /// The skeleton, parents before their children, node 0 first.
    pub nodes: Vec<AvatarNode>,
}

/// Bytes of a node: its parent and its axes id.
const NODE_LEN: usize = 8;
/// Bytes of a pose: ten floats.
const POSE_LEN: usize = 40;

/// The parent of each node and the id of each node.
struct Skeleton {
    parents: Vec<i32>,
    ids: Vec<u32>,
}

fn invalid(r: &ObjectReader<'_>, reason: &'static str) -> SerializedError {
    SerializedError::InvalidAvatar {
        offset: r.position(),
        reason,
    }
}

fn read_skeleton(r: &mut ObjectReader<'_>) -> Result<Skeleton, SerializedError> {
    let parents = r.array("skeleton node", NODE_LEN, |r| {
        let parent = r.i32()?;
        r.i32()?;
        Ok(parent)
    })?;
    let ids = r.array("skeleton id", 4, ObjectReader::u32)?;
    if r.i32()? != 0 {
        return Err(invalid(
            r,
            "a skeleton with axes is a humanoid rig, which is not read",
        ));
    }
    Ok(Skeleton { parents, ids })
}

fn read_pose(r: &mut ObjectReader<'_>) -> Result<Pose, SerializedError> {
    Ok(Pose {
        translation: r.floats()?,
        rotation: r.floats()?,
        scale: r.floats()?,
    })
}

fn read_poses(r: &mut ObjectReader<'_>) -> Result<Vec<Pose>, SerializedError> {
    r.array("pose", POSE_LEN, read_pose)
}

/// The human block and the root motion block that follow the name ids. A generic rig has no
/// human, so nothing in them is kept.
fn skip_human_and_root_motion(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    r.floats::<10>()?;
    read_skeleton(r)?;
    read_poses(r)?;
    for what in ["left hand bone", "right hand bone", "human bone"] {
        r.array(what, 4, ObjectReader::i32)?;
    }
    r.array("human bone mass", 4, ObjectReader::f32)?;
    r.floats::<8>()?;
    r.bytes::<3>()?;
    r.align()?;
    for what in ["human skeleton index", "human skeleton reverse index"] {
        r.array(what, 4, ObjectReader::i32)?;
    }
    r.i32()?;
    r.floats::<10>()?;
    read_skeleton(r)?;
    read_poses(r)?;
    r.array("root motion skeleton index", 4, ObjectReader::i32)?;
    Ok(())
}

/// The human description at the end of the object: no human bones, no skeleton bones, eight
/// floats, the root motion bone's name and three flags.
fn skip_description(r: &mut ObjectReader<'_>) -> Result<(), SerializedError> {
    if r.i32()? != 0 || r.i32()? != 0 {
        return Err(invalid(
            r,
            "a human description that lists bones is not read",
        ));
    }
    r.floats::<8>()?;
    r.string()?;
    r.bytes::<3>()?;
    r.align()
}

impl Layout for Avatar {
    const CLASS: ClassId = ClassId::AVATAR;

    fn read(r: &mut ObjectReader<'_>) -> Result<Self, SerializedError> {
        let name = r.string()?;
        r.u32()?;
        let skeleton = read_skeleton(r)?;
        let skeleton_pose = read_poses(r)?;
        let default_pose = read_poses(r)?;
        r.array("skeleton name id", 4, ObjectReader::u32)?;
        skip_human_and_root_motion(r)?;
        let paths: Vec<(u32, String)> =
            r.array("avatar name", 8, |r| Ok((r.u32()?, r.string()?)))?;
        skip_description(r)?;
        let counts = [skeleton.ids.len(), skeleton_pose.len(), default_pose.len()];
        if counts.iter().any(|&count| count != skeleton.parents.len()) {
            return Err(invalid(r, "the ids or poses do not list every node"));
        }
        let nodes = assemble(r, &skeleton, &default_pose, paths)?;
        Ok(Self { name, nodes })
    }
}

/// The nodes with their paths and poses, checked: the first node is the only one with no
/// parent, every parent comes before its child, and the name table names every node once.
fn assemble(
    r: &ObjectReader<'_>,
    skeleton: &Skeleton,
    poses: &[Pose],
    paths: Vec<(u32, String)>,
) -> Result<Vec<AvatarNode>, SerializedError> {
    let mut names: BTreeMap<u32, String> = paths.into_iter().collect();
    if names.len() != skeleton.ids.len() {
        return Err(invalid(r, "the name table does not name every node once"));
    }
    let mut nodes = Vec::with_capacity(poses.len());
    for (index, ((&parent, &id), &pose)) in skeleton
        .parents
        .iter()
        .zip(&skeleton.ids)
        .zip(poses)
        .enumerate()
    {
        let parent = match usize::try_from(parent) {
            Ok(parent) if parent < index => Some(parent),
            Err(_) if index == 0 && parent == -1 => None,
            _ => {
                return Err(invalid(
                    r,
                    "a node's parent is missing or does not come before it",
                ));
            }
        };
        let path = names
            .remove(&id)
            .ok_or_else(|| invalid(r, "the name table does not name every node once"))?;
        nodes.push(AvatarNode {
            parent,
            id,
            path,
            pose,
        });
    }
    Ok(nodes)
}
