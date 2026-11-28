//! `Avatar` objects of generic rigs: the nodes of the skeleton with their parents, ids, paths and
//! default local poses, and the layouts that are refused.

#[path = "../../unity-import/tests/support/avatar_bytes.rs"]
mod avatar_bytes;
#[path = "support/decode.rs"]
mod decode;
mod support;

use avatar_bytes::{AvatarSpec, NodeSpec, at, avatar_bytes, hips_and_spine, id};
use decode::decode_one;
use worldrunner_unity_serialized::{
    ClassId, SerializedError,
    avatar::{Avatar, Pose},
};

fn decode(spec: &AvatarSpec) -> Result<Avatar, SerializedError> {
    decode_one(ClassId::AVATAR, avatar_bytes(spec), false)
}

#[test]
fn a_generic_avatar_decodes_to_its_nodes_with_parents_ids_paths_and_poses() {
    let avatar = decode(&hips_and_spine()).unwrap();
    assert_eq!(avatar.name, "RigAvatar");
    let nodes: Vec<_> = avatar
        .nodes
        .iter()
        .map(|node| (node.parent, node.id, node.path.as_str()))
        .collect();
    assert_eq!(
        nodes,
        [
            (None, id(""), ""),
            (Some(0), id("Hips"), "Hips"),
            (Some(1), id("Hips/Spine"), "Hips/Spine"),
        ]
    );
    assert_eq!(
        avatar.nodes[1].pose,
        Pose {
            translation: [0.0, 1.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }
    );
    assert_eq!(
        avatar.nodes[2].pose,
        Pose {
            translation: [0.0, 0.5, 0.0],
            rotation: [0.5, 0.5, 0.5, 0.5],
            scale: [2.0; 3],
        }
    );
}

#[test]
fn a_node_keeps_its_place_when_the_name_table_lists_ids_in_another_order() {
    let mut spec = hips_and_spine();
    spec.nodes.push(NodeSpec {
        path: "Hips/Spine/Head",
        parent: 2,
        pose: at([0.0, 0.25, 0.0]),
    });
    let avatar = decode(&spec).unwrap();
    let paths: Vec<_> = avatar.nodes.iter().map(|n| n.path.as_str()).collect();
    assert_eq!(paths, ["", "Hips", "Hips/Spine", "Hips/Spine/Head"]);
    assert_eq!(avatar.nodes[3].parent, Some(2));
    let pose = Pose {
        translation: [0.0, 0.25, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    };
    assert_eq!(avatar.nodes[3].pose, pose);
}

#[test]
fn a_humanoid_skeleton_with_axes_is_refused() {
    let mut spec = hips_and_spine();
    spec.axes = 2;
    let error = decode(&spec).unwrap_err();
    assert!(
        matches!(error, SerializedError::InvalidAvatar { reason, .. } if reason.contains("humanoid")),
        "{error}"
    );
}

#[test]
fn a_name_table_that_does_not_name_every_node_is_refused() {
    let mut spec = hips_and_spine();
    spec.unnamed = 1;
    let error = decode(&spec).unwrap_err();
    assert!(
        matches!(error, SerializedError::InvalidAvatar { reason, .. } if reason.contains("name table")),
        "{error}"
    );
}

#[test]
fn a_node_whose_parent_comes_after_it_is_refused() {
    let mut spec = hips_and_spine();
    spec.nodes[1].parent = 2;
    let error = decode(&spec).unwrap_err();
    assert!(
        matches!(error, SerializedError::InvalidAvatar { reason, .. } if reason.contains("parent")),
        "{error}"
    );
}

#[test]
fn bytes_after_the_human_description_are_refused() {
    let mut bytes = avatar_bytes(&hips_and_spine());
    bytes.extend([0; 4]);
    let error = decode_one::<Avatar>(ClassId::AVATAR, bytes, false).unwrap_err();
    assert!(
        matches!(error, SerializedError::TrailingBytes { .. }),
        "{error}"
    );
}
