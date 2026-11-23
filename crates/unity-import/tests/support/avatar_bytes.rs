//! Serialized `Avatar` objects for tests, written the way a Unity 6 player stores a generic rig.
//!
//! The writer takes its own plain specs, not the reader's types, so a test that decodes what it
//! wrote checks the reader against this file's statement of the layout. A generic avatar is its
//! name, the skeleton (nodes, ids, no axes), two poses, the skeleton's name ids in an order of
//! their own, a human block that generic rigs leave empty, the root motion block, the table that
//! maps each id to its path, and the human description, which is empty too.

use worldrunner_unity_serialized::write::ObjectWriter;

/// One node of the skeleton: its path from the animator's object, the index of its parent (-1 for
/// the root) and its local pose as translation, rotation (x, y, z, w) and scale.
#[derive(Clone, Debug)]
pub struct NodeSpec {
    pub path: &'static str,
    pub parent: i32,
    pub pose: [f32; 10],
}

#[derive(Clone, Debug)]
pub struct AvatarSpec {
    pub name: &'static str,
    pub nodes: Vec<NodeSpec>,
    /// How many axes the skeleton claims; humanoid rigs have some, generic ones none.
    pub axes: i32,
    /// Entries of the name table left out, counted from the last node.
    pub unnamed: usize,
}

/// The identity pose with `translation`.
pub fn at(translation: [f32; 3]) -> [f32; 10] {
    let [x, y, z] = translation;
    [x, y, z, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]
}

/// The id a test gives a path. The reader never computes ids; a mesh names its bones by the
/// same numbers.
pub fn id(path: &str) -> u32 {
    path.bytes().fold(2_166_136_261, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
    })
}

/// The three-node rig of the tests: the animator's own object, `Hips` and `Hips/Spine`.
pub fn hips_and_spine() -> AvatarSpec {
    AvatarSpec {
        name: "RigAvatar",
        nodes: vec![
            NodeSpec {
                path: "",
                parent: -1,
                pose: at([0.0; 3]),
            },
            NodeSpec {
                path: "Hips",
                parent: 0,
                pose: at([0.0, 1.0, 0.0]),
            },
            NodeSpec {
                path: "Hips/Spine",
                parent: 1,
                pose: [0.0, 0.5, 0.0, 0.5, 0.5, 0.5, 0.5, 2.0, 2.0, 2.0],
            },
        ],
        axes: 0,
        unnamed: 0,
    }
}

fn count(len: usize) -> i32 {
    i32::try_from(len).unwrap()
}

fn write_skeleton(w: &mut ObjectWriter, parents: &[i32], ids: &[u32], axes: i32) {
    w.i32(count(parents.len()));
    for &parent in parents {
        w.i32(parent).i32(-1);
    }
    w.i32(count(ids.len()));
    for &id in ids {
        w.u32(id);
    }
    w.i32(axes);
    // A humanoid skeleton lists axes of 36 bytes each; the reader stops at the count.
    w.bytes(&vec![0; 36 * usize::try_from(axes).unwrap()]);
}

fn write_poses(w: &mut ObjectWriter, poses: &[[f32; 10]]) {
    w.i32(count(poses.len()));
    for pose in poses {
        w.floats(pose);
    }
}

fn write_ints(w: &mut ObjectWriter, values: &[i32]) {
    w.i32(count(values.len()));
    for &value in values {
        w.i32(value);
    }
}

/// The human block of a generic rig: an identity root, an empty skeleton and pose, the hand and
/// body index arrays all -1, masses, the default limits and three flags.
fn write_empty_human(w: &mut ObjectWriter) {
    w.floats(&at([0.0; 3]));
    write_skeleton(w, &[], &[], 0);
    write_poses(w, &[]);
    write_ints(w, &[-1; 15]);
    write_ints(w, &[-1; 15]);
    write_ints(w, &[-1; 25]);
    w.i32(25).floats(&[0.1; 25]);
    w.floats(&[1.0, 0.5, 0.5, 0.5, 0.5, 0.05, 0.05, 0.0]);
    w.bytes(&[0, 0, 0]).align();
}

fn write_root_motion(w: &mut ObjectWriter) {
    write_ints(w, &[]);
    write_ints(w, &[]);
    w.i32(-1).floats(&at([0.0; 3]));
    write_skeleton(w, &[], &[], 0);
    write_poses(w, &[]);
    write_ints(w, &[]);
}

pub fn avatar_bytes(spec: &AvatarSpec) -> Vec<u8> {
    let parents: Vec<i32> = spec.nodes.iter().map(|node| node.parent).collect();
    let ids: Vec<u32> = spec.nodes.iter().map(|node| id(node.path)).collect();
    let poses: Vec<[f32; 10]> = spec.nodes.iter().map(|node| node.pose).collect();
    let mut w = ObjectWriter::new(false);
    w.string(spec.name).unwrap().u32(0);
    write_skeleton(&mut w, &parents, &ids, spec.axes);
    write_poses(&mut w, &poses);
    write_poses(&mut w, &poses);
    // The name ids list the nodes in an order of their own, not the node order.
    w.i32(count(ids.len()));
    for &id in ids.iter().rev() {
        w.u32(id);
    }
    write_empty_human(&mut w);
    write_root_motion(&mut w);
    let named = spec.nodes.len() - spec.unnamed;
    let mut table: Vec<(u32, &str)> = spec.nodes[..named]
        .iter()
        .map(|node| (id(node.path), node.path))
        .collect();
    table.sort_unstable();
    w.i32(count(table.len()));
    for (id, path) in table {
        w.u32(id).string(path).unwrap();
    }
    // The human description: no human bones, no skeleton bones, the limits, the root motion
    // bone's name and the flags.
    w.i32(0).i32(0);
    w.floats(&[0.5, 0.5, 0.5, 0.5, 0.05, 0.05, 0.0, 1.0]);
    w.string("").unwrap();
    w.bytes(&[0, 0, 1]).align();
    w.finish()
}
